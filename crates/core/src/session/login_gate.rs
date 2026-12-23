//! One host tries a stored password first (#488).
//!
//! A job logs in to many hosts with the password of one credential profile.
//! When that password is wrong, every host sends it, and a shared account
//! (TACACS+, RADIUS, Active Directory) is locked for everybody within a
//! second. So a login that nobody sits at asks here before its password
//! goes: those of a job, of a schedule, of many tabs opened at once, and of
//! a tab that reconnects by itself.
//!
//! - **One first.** Until a device has accepted the password in this run
//!   (or [`ACCEPTED_FOR`] before it), one host sends it and the others
//!   wait. Once it is accepted, the rest log in side by side.
//! - **A refusal holds the rest.** The hosts that were waiting are not
//!   tried ([`NotTried`]), and say which host refused it. Each device may
//!   have an account of its own, so the user can go on anyway
//!   ([`LoginGate::job`]). Once a device has accepted it, one that refuses
//!   it fails alone.
//! - **Two at most.** A device that hangs up or says nothing after the
//!   password leaves open whether it counted it, so the next host tries;
//!   but a run sends a password that nobody has accepted
//!   [`MOST_SENT`] times in all.
//! - **One way.** Over SSH the password goes the way the device took it
//!   before ([`super::login_methods`]), and the other way only once another
//!   host of the run accepted it. A device nothing is known of may be sent
//!   it both ways, if it is the first (#123).
//! - **The likeliest first.** While hosts that took a login before are
//!   connecting, the others wait for them, so that one device with an
//!   account of its own does not hold a whole run.
//!
//! Passwords are told apart by a keyed hash made with a secret of this
//! process, with the username: a changed password is another one, never yet
//! tried. No password is kept here. A login by hand is never held, and
//! neither is a password that is typed, a key or the SSH agent.

use std::collections::{BTreeMap, HashMap};
use std::fmt;
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::time::{Duration, Instant};

use tokio::sync::watch;

use super::login_methods::{self, LoginMethod, LoginMethods};
use super::{LockGate, OpenError, Prompter, SessionEvent};

/// How long before a run began an accepted password still counts for it.
const ACCEPTED_FOR: Duration = Duration::from_secs(60);

/// For a tab that reconnects by itself, which belongs to no run: how long a
/// refusal holds it. Directory services count failures over 10 to 30
/// minutes.
const REFUSED_FOR: Duration = Duration::from_secs(10 * 60);

/// The same, for a password no device said anything of.
const UNANSWERED_FOR: Duration = Duration::from_secs(60);

/// How often a run sends a password nobody has accepted, at most.
const MOST_SENT: usize = 2;

/// Why a host was not tried: another host of the run did not take the same
/// password.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct NotTried {
    /// The hosts it was sent to, as the user knows them.
    pub hosts: Vec<String>,
    /// The device said no; otherwise it hung up or did not answer.
    pub refused: bool,
    /// For a schedule: the refusal was an earlier run's.
    pub earlier: Option<HeldLogin>,
}

/// A credential profile that a schedule does not log in with, as a host
/// refused its password in an earlier run.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct HeldLogin {
    pub profile: String,
    /// The host that refused it.
    pub host: String,
    /// When, RFC 3339.
    pub at: String,
}

impl fmt::Display for HeldLogin {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let at = chrono::DateTime::parse_from_rfc3339(&self.at).map_or_else(
            |_| "in an earlier run".to_owned(),
            |at| {
                at.with_timezone(&chrono::Local)
                    .format("on %Y-%m-%d at %H:%M")
                    .to_string()
            },
        );
        write!(
            f,
            "{} refused the password {at}, and the profile {} was not changed since: change it, or start the job by hand to try it again",
            self.host, self.profile
        )
    }
}

impl fmt::Display for NotTried {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        if let Some(earlier) = &self.earlier {
            return earlier.fmt(f);
        }
        let hosts = match self.hosts.as_slice() {
            [] => "another host".to_owned(),
            [one] => one.clone(),
            [first @ .., last] => format!("{} and {last}", first.join(", ")),
        };
        if self.refused {
            write!(f, "{hosts} refused the password")
        } else {
            write!(f, "{hosts} did not say whether the password is right")
        }
    }
}

/// What the logins of a run with one credential profile came to.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum ProfileOutcome {
    /// A device accepted its password.
    Accepted,
    /// No device did, and this one refused it, at `at` (RFC 3339).
    Refused { host: String, at: String },
}

/// A username and password, as a keyed hash.
#[derive(Clone, Copy, PartialEq, Eq, Hash)]
struct CredentialKey([u8; 32]);

/// What a login goes to. A jump host may ask another directory than the
/// devices behind it, so that one accepted a password says nothing of the
/// other.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Place {
    Device,
    JumpHost,
}

/// What is known of one password.
#[derive(Default)]
struct Credential {
    /// When a device, and when a jump host, last accepted it.
    accepted: [Option<Instant>; 2],
    /// The last refusal, and whose.
    refused: Option<(Instant, String)>,
    /// When it was sent, and to whom, since it was last accepted.
    sent: Vec<(Instant, String)>,
    /// The login that tries it now, and its host.
    trying: Option<(u64, String)>,
    /// How many hosts that took their login before are connecting.
    known: usize,
}

#[derive(Default)]
struct State {
    credentials: HashMap<CredentialKey, Credential>,
    turns: u64,
}

struct Inner {
    secret: [u8; 32],
    state: Mutex<State>,
    /// Counts what changed, for those who wait.
    changed: watch::Sender<u64>,
    methods: LoginMethods,
}

/// The gate every login goes through that sends a stored password with
/// nobody at the pane. Cloning gives another handle to the same.
#[derive(Clone)]
pub(crate) struct LoginGate(Arc<Inner>);

fn locked<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(PoisonError::into_inner)
}

impl LoginGate {
    pub(super) fn new(methods: LoginMethods) -> Self {
        let mut secret = [0u8; 32];
        getrandom::fill(&mut secret).expect("the system gives random bytes");
        Self(Arc::new(Inner {
            secret,
            state: Mutex::default(),
            changed: watch::channel(0).0,
            methods,
        }))
    }

    fn key(&self, username: &str, password: &str) -> CredentialKey {
        use hmac::{KeyInit, Mac};
        let mut mac =
            hmac::Hmac::<sha2::Sha256>::new_from_slice(&self.0.secret).expect("any key length");
        // An account is one whatever its case: directories fold it.
        let username = username.trim().to_lowercase();
        for field in [username.as_bytes(), password.as_bytes()] {
            mac.update(&(field.len() as u64).to_le_bytes());
            mac.update(field);
        }
        CredentialKey(mac.finalize().into_bytes().into())
    }

    /// Something changed: those who wait look again.
    fn tell(&self) {
        self.0
            .changed
            .send_modify(|changes| *changes = changes.wrapping_add(1));
    }

    fn run(&self, kind: Kind) -> LoginRun {
        LoginRun {
            gate: self.clone(),
            kind,
            host: None,
            profile: None,
            outcomes: Arc::default(),
            held: Arc::default(),
            lock: None,
        }
    }

    /// For a login a person asked for by itself: never held. What it finds
    /// out holds nobody either, but a password it saw accepted counts.
    pub(super) fn by_hand(&self) -> LoginRun {
        self.run(Kind::ByHand)
    }

    /// For the tabs opened together at `since`.
    pub(super) fn together(&self, since: Instant) -> LoginRun {
        self.run(Kind::Run {
            since,
            anyway: false,
        })
    }

    /// For a tab that reconnects by itself.
    pub(super) fn by_itself(&self) -> LoginRun {
        self.run(Kind::ByItself)
    }

    /// For the hosts of a job that starts now. `anyway`: the user knows that
    /// a host may refuse the password and wants every host tried. `lock`
    /// ends a wait once the vault is locked.
    pub(crate) fn job(&self, anyway: bool, lock: LockGate) -> LoginRun {
        LoginRun {
            lock: Some(lock),
            ..self.run(Kind::Run {
                since: Instant::now(),
                anyway,
            })
        }
    }
}

/// What kind of login asks.
#[derive(Clone, Copy)]
enum Kind {
    ByHand,
    /// One of many that began together.
    Run {
        since: Instant,
        /// Never held, and waits for nobody.
        anyway: bool,
    },
    /// One of no run, with nobody who asked for it.
    ByItself,
}

/// The logins that began together: a job's, or those of many tabs. Each
/// host has its own copy, with its name.
#[derive(Clone)]
pub(crate) struct LoginRun {
    gate: LoginGate,
    kind: Kind,
    /// The host's name, for those that are not tried because of it.
    host: Option<Arc<str>>,
    /// The credential profile the host logs in with.
    profile: Option<Arc<str>>,
    /// What each profile's logins came to.
    outcomes: Arc<Mutex<BTreeMap<String, ProfileOutcome>>>,
    /// The profiles that are not logged in with at all, by name.
    held: Arc<BTreeMap<String, HeldLogin>>,
    lock: Option<LockGate>,
}

/// The login of one server, as the gate sees it.
pub(super) struct StoredLogin<'a> {
    /// It answers the questions of a telnet or serial console.
    pub(super) console: bool,
    pub(super) host: &'a str,
    pub(super) port: u16,
    pub(super) username: &'a str,
    pub(super) password: &'a str,
    /// The jump host's name and credential profile, if it is one.
    pub(super) jump_host: Option<(&'a str, Option<&'a str>)>,
}

impl LoginRun {
    /// The same run, for the login of the host called `name`, with its
    /// credential profile.
    pub(crate) fn for_host(mut self, name: &str, profile: Option<&str>) -> Self {
        self.host = Some(name.into());
        self.profile = profile.map(Into::into);
        self
    }

    /// The same run, which does not log in with the profiles in `held`: it
    /// passes on what an earlier one found out.
    pub(crate) fn holding(mut self, held: Vec<HeldLogin>) -> Self {
        for login in &held {
            locked(&self.outcomes).insert(
                login.profile.clone(),
                ProfileOutcome::Refused {
                    host: login.host.clone(),
                    at: login.at.clone(),
                },
            );
        }
        let held = held.into_iter().map(|login| (login.profile.clone(), login));
        self.held = Arc::new(held.collect());
        self
    }

    /// Whether the login of `username` at `host` was accepted before.
    pub(crate) fn knows(&self, console: bool, host: &str, port: u16, username: &str) -> bool {
        let login = login_methods::key(console, host, port, username);
        self.gate.0.methods.get(&login).is_some()
    }

    /// Why `login` is not to go now, if it is known yet: asked before
    /// anything is connected to.
    pub(super) fn holds(&self, login: &StoredLogin<'_>) -> Option<NotTried> {
        match self.pass(login).look(false) {
            Look::Held(why) => Some(why),
            Look::Go | Look::Wait(_) => None,
        }
    }

    /// Whether a person asked for this one login: nothing holds it.
    pub(super) fn is_by_hand(&self) -> bool {
        matches!(self.kind, Kind::ByHand)
    }

    /// What the logins of the run came to so far, by profile.
    pub(crate) fn outcomes(&self) -> BTreeMap<String, ProfileOutcome> {
        locked(&self.outcomes).clone()
    }

    /// `login`, on its way through the gate.
    pub(super) fn pass(&self, login: &StoredLogin<'_>) -> LoginPass {
        let key = self.gate.key(login.username, login.password);
        let name = login_methods::key(login.console, login.host, login.port, login.username);
        let method = self.gate.0.methods.get(&name);
        let known = method.is_some() && !matches!(self.kind, Kind::ByHand);
        if known {
            let mut state = locked(&self.gate.0.state);
            state.credentials.entry(key).or_default().known += 1;
        }
        let (host, profile, place) = match login.jump_host {
            Some((name, profile)) => (
                format!("the jump host {name}"),
                profile.map(str::to_owned),
                Place::JumpHost,
            ),
            None => (
                self.host.as_deref().unwrap_or(login.host).to_owned(),
                self.profile.as_deref().map(str::to_owned),
                Place::Device,
            ),
        };
        LoginPass {
            run: self.clone(),
            key,
            place,
            host,
            profile,
            login: name,
            method,
            known,
            turn: None,
            sent: false,
            refused: false,
            accepted: false,
        }
    }
}

/// What a login that asks is to do.
#[derive(Debug, PartialEq, Eq)]
pub(super) enum Look {
    /// Send the password.
    Go,
    /// Another login finds out first: which host's, once one tries.
    Wait(Option<String>),
    /// Do not.
    Held(NotTried),
}

/// One server's login on its way through the gate: dropped once it is over,
/// however it ended.
pub(super) struct LoginPass {
    run: LoginRun,
    key: CredentialKey,
    place: Place,
    /// Whose it is, for the others.
    host: String,
    profile: Option<String>,
    /// The login's name in [`LoginMethods`], and what it says.
    login: String,
    method: Option<LoginMethod>,
    /// Counted in [`Credential::known`].
    known: bool,
    /// It tries the password for the others.
    turn: Option<u64>,
    sent: bool,
    refused: bool,
    accepted: bool,
}

impl Credential {
    /// A login is through: the `turn` it had, and whether it was counted as
    /// one of the `known`.
    fn let_go(&mut self, turn: Option<u64>, known: bool) {
        if known {
            self.known = self.known.saturating_sub(1);
        }
        if self
            .trying
            .as_ref()
            .is_some_and(|(trying, _)| Some(*trying) == turn)
        {
            self.trying = None;
        }
    }

    /// Whether a login of `kind` at `place` may take it that the password is
    /// right.
    fn stands(&self, kind: Kind, place: Place) -> bool {
        let Some(accepted) = self.accepted[place as usize] else {
            return false;
        };
        let began = match kind {
            Kind::Run { since, .. } => since,
            Kind::ByHand | Kind::ByItself => Instant::now(),
        };
        // One that refused it since the run began fails alone; before that,
        // the last word counts.
        accepted >= began
            || (began.duration_since(accepted) < ACCEPTED_FOR
                && self.refused.as_ref().is_none_or(|(at, _)| *at < accepted))
    }

    /// Why the password is not to be sent, if it is not.
    fn held(&self, kind: Kind, place: Place) -> Option<NotTried> {
        let now = Instant::now();
        let within = |at: Instant, time: Duration| match kind {
            Kind::Run { since, .. } => at >= since,
            Kind::ByHand | Kind::ByItself => now.duration_since(at) < time,
        };
        let accepted = self.accepted[place as usize];
        if let Some((at, host)) = &self.refused {
            if within(*at, REFUSED_FOR) && accepted.is_none_or(|accepted| accepted < *at) {
                return Some(NotTried {
                    hosts: vec![host.clone()],
                    refused: true,
                    earlier: None,
                });
            }
        }
        let mut hosts: Vec<String> = Vec::new();
        let mut sent = 0;
        for (at, host) in &self.sent {
            if within(*at, UNANSWERED_FOR) {
                sent += 1;
                if !hosts.contains(host) {
                    hosts.push(host.clone());
                }
            }
        }
        (sent >= MOST_SENT).then_some(NotTried {
            hosts,
            refused: false,
            earlier: None,
        })
    }
}

impl LoginPass {
    /// Nothing holds it: a person asked for this one login, or for every
    /// host to be tried.
    fn free(&self) -> bool {
        matches!(self.run.kind, Kind::ByHand | Kind::Run { anyway: true, .. })
    }

    /// What the login is to do now; with `take`, it is the one to try if
    /// nobody else does.
    pub(super) fn look(&mut self, take: bool) -> Look {
        if self.free() || self.turn.is_some() {
            return Look::Go;
        }
        let held = self
            .profile
            .as_ref()
            .and_then(|name| self.run.held.get(name));
        if let Some(earlier) = held {
            return Look::Held(NotTried {
                hosts: vec![earlier.host.clone()],
                refused: true,
                earlier: Some(earlier.clone()),
            });
        }
        let mut state = locked(&self.run.gate.0.state);
        let state = &mut *state;
        let credential = state.credentials.entry(self.key).or_default();
        if credential.stands(self.run.kind, self.place) {
            return Look::Go;
        }
        // Someone is still finding out: the device may yet take the other
        // way of sending it.
        if let Some((_, host)) = &credential.trying {
            return Look::Wait(Some(host.clone()));
        }
        if let Some(why) = credential.held(self.run.kind, self.place) {
            return Look::Held(why);
        }
        if !self.known && credential.known > 0 {
            return Look::Wait(None);
        }
        if take {
            state.turns += 1;
            self.turn = Some(state.turns);
            credential.trying = Some((state.turns, self.host.clone()));
        }
        Look::Go
    }

    /// The password goes to the server now.
    pub(super) fn sending(&mut self) {
        self.sent = true;
        if matches!(self.run.kind, Kind::ByHand) {
            return;
        }
        let mut state = locked(&self.run.gate.0.state);
        let credential = state.credentials.entry(self.key).or_default();
        if !credential.stands(self.run.kind, self.place) {
            let now = Instant::now();
            // Only what may still hold somebody is kept.
            credential
                .sent
                .retain(|(at, _)| now.duration_since(*at) < REFUSED_FOR);
            credential.sent.push((now, self.host.clone()));
        }
    }

    /// The server refused it, by one way of sending it at least. The others
    /// learn so once this login is over, unless it is accepted yet.
    pub(super) fn refused(&mut self) {
        self.refused = true;
    }

    /// The server accepted it, sent by `method`.
    pub(super) fn accepted(&mut self, method: LoginMethod) {
        self.accepted = true;
        {
            let mut state = locked(&self.run.gate.0.state);
            let credential = state.credentials.entry(self.key).or_default();
            credential.accepted[self.place as usize] = Some(Instant::now());
            credential.sent.clear();
            // Those behind it need not wait until this login is over.
            credential.let_go(self.turn.take(), std::mem::take(&mut self.known));
        }
        if let Some(profile) = &self.profile {
            locked(&self.run.outcomes).insert(profile.clone(), ProfileOutcome::Accepted);
        }
        self.run.gate.0.methods.remember(&self.login, method);
        self.run.gate.tell();
    }

    /// Whether the device is known to take the password at its own question
    /// alone: the password method is not tried first. A person's own login
    /// goes as it always did.
    pub(super) fn asks_itself(&self) -> bool {
        !matches!(self.run.kind, Kind::ByHand)
            && self.method == Some(LoginMethod::KeyboardInteractive)
    }

    /// Whether the password may go to the same server by the other method,
    /// refused by the first.
    pub(super) fn may_try_the_other_way(&self) -> bool {
        if matches!(self.run.kind, Kind::ByHand) {
            return true;
        }
        let state = locked(&self.run.gate.0.state);
        let credential = state.credentials.get(&self.key);
        if credential.is_some_and(|known| known.stands(self.run.kind, self.place)) {
            return true;
        }
        self.method.is_none()
            && (self.free()
                || credential.is_none_or(|known| known.held(self.run.kind, self.place).is_none()))
    }
}

impl Drop for LoginPass {
    /// The login is over: what it found out holds the others, or lets the
    /// next one try.
    fn drop(&mut self) {
        let refused = self.refused && !self.accepted;
        if refused {
            self.run.gate.0.methods.forget(&self.login);
        }
        if matches!(self.run.kind, Kind::ByHand) {
            return;
        }
        {
            let mut state = locked(&self.run.gate.0.state);
            let credential = state.credentials.entry(self.key).or_default();
            credential.let_go(self.turn, self.known);
            if refused {
                credential.refused = Some((Instant::now(), self.host.clone()));
            } else if !self.accepted && self.sent {
                // Sent, and no word: it goes last next time.
                self.run.gate.0.methods.forget(&self.login);
            }
        }
        if let Some(profile) = self.profile.as_ref().filter(|_| refused) {
            locked(&self.run.outcomes)
                .entry(profile.clone())
                .or_insert_with(|| ProfileOutcome::Refused {
                    host: self.host.clone(),
                    at: chrono::Local::now().to_rfc3339_opts(chrono::SecondsFormat::Millis, false),
                });
        }
        self.run.gate.tell();
    }
}

/// A device that hung up on a login that was waiting for its turn, as many
/// do after a minute or two without one: nothing went to it, so it is
/// connected to again.
pub(super) struct ConnectAgain {
    times: u8,
    now: bool,
}

impl ConnectAgain {
    /// How often one login is connected again at most.
    const MOST: u8 = 3;
}

impl Prompter {
    /// The device hung up while the login waited: the error if it does so
    /// each time.
    pub(super) fn hung_up_waiting(&mut self) -> OpenError {
        let times = self.again.as_ref().map_or(0, |again| again.times) + 1;
        self.again = Some(ConnectAgain { times, now: true });
        OpenError::Connect(
            "the device closed the connection while the login waited for another host's".into(),
        )
    }

    /// Whether what failed is worth connecting to again, as
    /// [`Self::hung_up_waiting`] was called since this was last asked.
    pub(super) fn connect_again(&mut self) -> bool {
        self.again.as_mut().is_some_and(|again| {
            std::mem::take(&mut again.now) && again.times <= ConnectAgain::MOST
        })
    }

    /// Whether the password that was refused may go to the same server by
    /// the other method (#488).
    pub(super) fn may_try_the_other_way(&self) -> bool {
        self.pass
            .as_ref()
            .is_none_or(LoginPass::may_try_the_other_way)
    }

    /// The stored password was accepted, sent by `method`.
    pub(super) fn password_accepted(&mut self, method: LoginMethod) {
        if let Some(pass) = &mut self.pass {
            pass.accepted(method);
        }
    }

    /// Waits until the login's stored password may go to the server, if it
    /// has one ([`Prompter::pass`]); with `take`, this login may be the one
    /// that finds out for the others. Whether it had to wait, or why it is
    /// not to go. The connect timeout stops meanwhile, and a lock of the
    /// vault ends the wait.
    pub(super) async fn password_turn(&mut self, take: bool) -> Result<bool, OpenError> {
        let Some(mut pass) = self.pass.take() else {
            return Ok(false);
        };
        let waited = self.wait_for_turn(&mut pass, take).await;
        self.pass = Some(pass);
        waited
    }

    async fn wait_for_turn(&self, pass: &mut LoginPass, take: bool) -> Result<bool, OpenError> {
        let mut changes = pass.run.gate.0.changed.subscribe();
        let mut look = pass.look(take);
        match look {
            Look::Go => return Ok(false),
            Look::Held(why) => return Err(OpenError::NotTried(why)),
            Look::Wait(_) => {}
        }
        let lock = pass.run.lock.clone();
        let turn = async {
            let mut said = None;
            loop {
                match look {
                    Look::Go => return Some(Ok(true)),
                    Look::Held(why) => return Some(Err(OpenError::NotTried(why))),
                    Look::Wait(host) => {
                        if said.as_ref() != Some(&host) {
                            self.waits_for_password(Some(host.as_deref()));
                            said = Some(host);
                        }
                    }
                }
                changes.changed().await.ok()?;
                look = pass.look(take);
            }
        };
        let turn = self.user.during(async {
            match &lock {
                Some(lock) => lock.until_lock(turn).await,
                None => turn.await,
            }
        });
        let waited = turn.await.unwrap_or(Err(OpenError::VaultLocked));
        self.waits_for_password(None);
        waited
    }

    /// Says what the login waits for: that `host` (once one tries) has
    /// accepted the same password; `None` once it is over.
    fn waits_for_password(&self, host: Option<Option<&str>>) {
        if self.notices.is_some() {
            return;
        }
        let text = host.map(|host| match host {
            Some(host) => format!("{host} to accept the same password"),
            None => "another host to accept the same password".to_owned(),
        });
        let _ = self.events.send(SessionEvent::Waiting(text));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const RIGHT: &str = "right";

    fn gate() -> LoginGate {
        LoginGate::new(LoginMethods::in_memory())
    }

    fn login<'a>(host: &'a str, password: &'a str) -> StoredLogin<'a> {
        StoredLogin {
            console: false,
            host,
            port: 22,
            username: "admin",
            password,
            jump_host: None,
        }
    }

    fn refused_by(host: &str) -> Look {
        Look::Held(NotTried {
            hosts: vec![host.into()],
            refused: true,
            earlier: None,
        })
    }

    #[test]
    fn one_host_tries_and_the_others_go_once_it_is_in() {
        let run = gate().together(Instant::now());
        let mut r1 = run.pass(&login("r1", RIGHT));
        let mut r2 = run.pass(&login("r2", RIGHT));
        assert_eq!(r1.look(true), Look::Go);
        assert_eq!(r2.look(true), Look::Wait(Some("r1".into())));
        r1.sending();
        r1.accepted(LoginMethod::Password);
        let mut r3 = run.pass(&login("r3", RIGHT));
        assert_eq!(r2.look(true), Look::Go);
        assert_eq!(r3.look(true), Look::Go);
        // One that refuses it now fails alone.
        r2.sending();
        r2.refused();
        drop(r2);
        assert_eq!(r3.look(true), Look::Go);
    }

    #[test]
    fn a_refusal_holds_the_rest_of_its_run_only() {
        let gate = gate();
        let run = gate.together(Instant::now());
        let mut r1 = run.pass(&login("r1", "wrong"));
        let mut r2 = run.pass(&login("r2", "wrong"));
        assert_eq!(r1.look(true), Look::Go);
        r1.sending();
        r1.refused();
        // It may still take the password the other way.
        assert_eq!(r2.look(true), Look::Wait(Some("r1".into())));
        assert!(r1.may_try_the_other_way());
        r1.sending();
        assert!(!r1.may_try_the_other_way());
        drop(r1);
        assert_eq!(r2.look(true), refused_by("r1"));
        // The changed password is another one.
        assert_eq!(run.pass(&login("r2", RIGHT)).look(true), Look::Go);
        // Someone sees to it: by hand, anyway, or a run begun since.
        assert_eq!(
            gate.by_hand().pass(&login("r2", "wrong")).look(true),
            Look::Go
        );
        let next = gate.together(Instant::now());
        assert_eq!(next.pass(&login("r2", "wrong")).look(true), Look::Go);
        // A tab that reconnects by itself is held for longer.
        let tab = gate.by_itself();
        assert_eq!(tab.pass(&login("r2", "wrong")).look(true), refused_by("r1"));
    }

    #[test]
    fn a_password_nobody_answers_for_is_sent_twice_at_most() {
        let run = gate().together(Instant::now());
        for host in ["r1", "r2"] {
            let mut pass = run.pass(&login(host, "wrong"));
            assert_eq!(pass.look(true), Look::Go);
            pass.sending();
        }
        let held = run.pass(&login("r3", "wrong")).look(true);
        let Look::Held(why) = held else {
            panic!("{held:?}");
        };
        assert_eq!(
            why.to_string(),
            "r1 and r2 did not say whether the password is right"
        );
    }

    #[test]
    fn a_login_given_up_before_the_password_went_counts_for_nothing() {
        let run = gate().together(Instant::now());
        for host in ["r1", "r2", "r3"] {
            let mut pass = run.pass(&login(host, RIGHT));
            assert_eq!(pass.look(true), Look::Go);
        }
        assert_eq!(run.pass(&login("r4", RIGHT)).look(true), Look::Go);
    }

    #[test]
    fn hosts_that_took_the_login_before_go_first_and_one_way() {
        let gate = gate();
        let first = gate.together(Instant::now());
        let mut r1 = first.pass(&login("r1", RIGHT));
        assert_eq!(r1.look(true), Look::Go);
        r1.sending();
        r1.accepted(LoginMethod::KeyboardInteractive);
        drop(r1);

        // The password was changed on the devices alone, or here alone.
        let run = gate.together(Instant::now());
        let mut stranger = run.pass(&login("r2", "new"));
        let mut r1 = run.pass(&login("r1", "new"));
        assert_eq!(stranger.look(true), Look::Wait(None));
        assert_eq!(r1.look(true), Look::Go);
        assert!(r1.asks_itself());
        r1.sending();
        r1.refused();
        assert!(!r1.may_try_the_other_way());
        drop(r1);
        assert_eq!(stranger.look(true), refused_by("r1"));
        // It said no: nothing is known of it any more.
        assert!(!run.pass(&login("r1", "new")).asks_itself());
    }

    #[test]
    fn a_jump_host_vouches_for_no_device_and_a_refusal_counts_everywhere() {
        let run = gate().together(Instant::now());
        let bastion = StoredLogin {
            jump_host: Some(("bastion", None)),
            ..login("bastion", RIGHT)
        };
        let mut jump = run.pass(&bastion);
        assert_eq!(jump.look(true), Look::Go);
        jump.sending();
        jump.accepted(LoginMethod::Password);
        let mut r1 = run.pass(&login("r1", RIGHT));
        let mut r2 = run.pass(&login("r2", RIGHT));
        assert_eq!(r1.look(true), Look::Go);
        assert_eq!(r2.look(true), Look::Wait(Some("r1".into())));

        let run = gate().together(Instant::now());
        let mut jump = run.pass(&bastion);
        assert_eq!(jump.look(true), Look::Go);
        jump.sending();
        jump.refused();
        drop(jump);
        assert_eq!(
            run.pass(&login("r1", RIGHT)).look(true),
            refused_by("the jump host bastion")
        );
    }

    #[test]
    fn a_run_says_what_each_profile_came_to() {
        let run = gate().together(Instant::now());
        let r1 = run.clone().for_host("r1", Some("core"));
        let r2 = run.clone().for_host("r2", Some("edge"));
        let mut wrong = r1.pass(&login("10.0.0.1", "wrong"));
        assert_eq!(wrong.look(true), Look::Go);
        wrong.sending();
        wrong.refused();
        drop(wrong);
        let mut right = r2.pass(&login("10.0.0.2", RIGHT));
        assert_eq!(right.look(true), Look::Go);
        right.sending();
        right.accepted(LoginMethod::Password);
        let outcomes = run.outcomes();
        assert!(
            matches!(outcomes.get("core"), Some(ProfileOutcome::Refused { host, .. }) if host == "r1")
        );
        assert_eq!(outcomes.get("edge"), Some(&ProfileOutcome::Accepted));
    }
}
