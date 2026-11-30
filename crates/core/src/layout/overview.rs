//! The multi-send group as a list (#117): who is in it, whichever window
//! shows them, each member's state, and how many are production devices.
//! The windows' status lines say it ("Multi-send: n sessions, m
//! production") and open the list; the frame of the terminal being typed in
//! says when the group holds a production device.

use serde::Serialize;

use super::{TabId, WindowId, Windows};
use crate::session::{SessionId, SessionState};

/// Where a member's session is, as far as the app has heard.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "kebab-case")]
pub enum Link {
    /// Not connected yet (or its session is not known yet): typed keys do
    /// not reach it.
    Connecting,
    Connected,
    /// Disconnected: typed keys do not reach it.
    Closed,
}

/// What the app knows of a member's session; the caller (the shell, which
/// holds the session records) supplies it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct MemberState {
    name: String,
    production: bool,
    link: Link,
}

impl MemberState {
    /// `production`: whether its host is a production device now (the
    /// rule is [`crate::paste::PasteSafety::always_confirms`]).
    pub fn new(name: impl Into<String>, production: bool, link: Link) -> Self {
        Self {
            name: name.into(),
            production,
            link,
        }
    }
}

/// One member of the group as the list shows it.
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct OverviewMember {
    pub window: WindowId,
    pub tab: TabId,
    /// Its session, once known.
    pub session: Option<u64>,
    /// The tab's own name if it has one, else the session's.
    pub name: String,
    pub production: bool,
    pub link: Link,
}

/// The group at one moment: `sessions` members, `production` of them
/// production devices, in the order they joined, with the group's revision
/// they were read at.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct GroupOverview {
    pub revision: u64,
    pub sessions: usize,
    pub production: usize,
    pub members: Vec<OverviewMember>,
}

impl Windows {
    /// The group as a list (#117). `state` tells what the app knows of a
    /// member's session; a member whose session is not known yet is listed
    /// as connecting, by its tab's name, and not as production.
    pub fn group_overview(&self, state: impl Fn(SessionId) -> MemberState) -> GroupOverview {
        let members: Vec<OverviewMember> = self
            .group()
            .iter()
            .map(|member| {
                let own = self
                    .layout(member.window)
                    .and_then(|layout| layout.label_of(member.tab))
                    .map(str::to_string);
                match self.session_of(member.window, member.tab) {
                    Some(session) => {
                        let known = state(session);
                        OverviewMember {
                            window: member.window,
                            tab: member.tab,
                            session: Some(session.0),
                            name: own.unwrap_or(known.name),
                            production: known.production,
                            link: known.link,
                        }
                    }
                    None => OverviewMember {
                        window: member.window,
                        tab: member.tab,
                        session: None,
                        name: own.unwrap_or_default(),
                        production: false,
                        link: Link::Connecting,
                    },
                }
            })
            .collect();
        GroupOverview {
            revision: self.group_revision(),
            sessions: members.len(),
            production: members.iter().filter(|m| m.production).count(),
            members,
        }
    }
}

impl From<Option<&SessionState>> for Link {
    /// What the app last heard of a session: nothing yet is connecting.
    fn from(state: Option<&SessionState>) -> Self {
        match state {
            Some(SessionState::Connected) => Link::Connected,
            Some(SessionState::Closed(_)) => Link::Closed,
            Some(SessionState::Connecting) | None => Link::Connecting,
        }
    }
}
