//! The app's former identifiers (#185), and the one-time move of what was
//! kept under them.
//!
//! Up to 0.8.1 the app's identifier was `dev.enodix.app`, and builds of
//! the change that first renamed it (never released) used `dev.enodix`:
//! [`FORMER_IDENTIFIERS`]. The data folders were named after it (on
//! Windows `%APPDATA%\<identifier>` and `%LOCALAPPDATA%\<identifier>`,
//! elsewhere one folder) and so were its Windows Credential Manager entries
//! (`<identifier>:...` and `<identifier>.secret:...`). The identifier is
//! now the shell's (`tauri.conf.json`, given to the core as a
//! [`KeychainStore`] prefix and as the folders it names); [`take_over`],
//! run at start before [`settle`](super::settle) and before anything reads
//! the data, moves what is under a former name to the current one. The
//! former names are looked at oldest first: once one has moved, the
//! current name holds data, and a later one that holds data too is left
//! as it is and reported (the released name's data wins).
//!
//! The move of one former name is a small state machine. Its state is kept
//! in the marker, [`MARKER`] in the current local folder (written to a
//! file beside it, synced, then renamed over it), whose first line is the
//! phase and second the former local folder:
//!
//! | State | Marker |
//! | --- | --- |
//! | idle | none |
//! | moving | `moving` |
//! | stuck | `stuck` |
//! | committed | `committed` |
//! | unknown | anything else |
//!
//! | From | To | When |
//! | --- | --- | --- |
//! | any | as it is, the data used where found | the current local folder's moving lock cannot be taken: nothing moves ([`NoticeKind::NotMoved`] when that is a former name) |
//! | idle | idle | the former name holds nothing (no folder data, no saved logins), or it is the current one |
//! | idle | idle, both hold | the current folders hold data: nothing touched, the current name used ([`NoticeKind::BothHold`]) |
//! | idle | idle, former used | a former folder is a link (a junction or a symlink: data kept elsewhere), an older copy runs on it, or its logins cannot be read: nothing touched ([`NoticeKind::NotMoved`], [`NoticeKind::OtherCopyRunning`]) |
//! | idle | idle, former used | the `moving` marker cannot be written: nothing touched ([`NoticeKind::NotMoved`]) |
//! | idle | moving | the marker is written ([`NameStep::Started`]) |
//! | moving | committed | every login copied and read back ([`NameStep::CopiedEntries`]), every entry of the former folders renamed into the current ones ([`NameStep::Moved`]), the marker rewritten ([`NameStep::Committed`]) |
//! | moving | moving, current used | everything moved, but the `committed` marker cannot be written ([`NoticeKind::LeftBehind`]); the next start, finding the former folders empty, commits |
//! | moving | idle, former used | a step failed and everything was put back: the copies of the logins removed, every moved entry renamed back ([`NoticeKind::NotMoved`]) |
//! | moving | stuck, former used | a step failed and not everything could be put back: what could not stays where it is, both kept when a name is in both folders ([`NoticeKind::NotMoved`]) |
//! | moving | moving, former used | not everything could be put back, and the `stuck` marker cannot be written either: as stuck, but [`name_in_use`] (which takes `moving` for a move about to finish) names the current name until a start records it, and the notice says so |
//! | stuck | as moving | the next start tries the move again (forward, then put back) |
//! | committed | idle | what an older copy left under the former name since moved too where its name is free (a WebView2 cache under both names: the former one deleted), the logins copied again, the former logins whose copy reads the same removed ([`NameStep::RemovedEntries`]), the Python choice pointed at the moved environment, each former folder replaced by its note ([`NameStep::LeftNote`]), the marker removed |
//! | committed | committed | an older copy runs on the former folders: nothing more happens, the current name used ([`NoticeKind::OtherCopyRunning`]) |
//! | committed | committed | a step of that failed, or a name is in both folders (both kept): the current name used ([`NoticeKind::LeftBehind`]); the next start goes on |
//! | unknown | unknown | nothing moves; the data used where [`name_in_use`] finds it, and the notice names every folder that holds data ([`NoticeKind::NotMoved`]). On Windows a marker naming its folder in other letters is that folder's |
//!
//! A start that finds a marker goes on with that former name's move before
//! it looks at any other, from the state the marker gives, whatever cut the
//! last one short. After the commit a start only goes forward: it never
//! puts anything back and never uses the former name again.
//!
//! No step replaces a file or folder that is there: every rename is one
//! that fails when its target exists (`MoveFileExW` without
//! `MOVEFILE_REPLACE_EXISTING`, `renameat2` with `RENAME_NOREPLACE`), and a
//! name found in both folders is kept in both and reported. The one thing
//! replaced is the marker, the move's own file.
//!
//! The note ([`stub_text`]) stands where each former folder was, a file of
//! the same name that says where the data went: an older version started
//! afterwards cannot make a folder there, so it never begins again with no
//! settings, logins and host keys.
//!
//! The move waits for any other copy of this version deciding (the
//! [`MOVING_LOCK`] of the current local folder). It does not start, nor go
//! on, while a copy of an older version runs on the former folders: it
//! holds the [`RUNNING_LOCK`] of the former local folder (every version
//! since 0.5.0 on Windows), or its credential agent answers on its socket
//! (elsewhere). The former folders' two locks are held from before the
//! first rename until the notes are in place (opened so that they can be
//! deleted while held), so an older copy starting meanwhile waits and then
//! meets the note.

use std::fs::{self, File};
use std::io;
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use crate::credentials::{CopiedEntries, KeychainStore, AGENT_SOCKET};
use crate::python::{PythonChoice, ENVIRONMENT_FOLDER};

use super::{Notice, NoticeKind, MOVING_LOCK, RUNNING_LOCK};

/// The app's identifiers before the current one, oldest first: the names of
/// its data folders and the prefixes of its keychain entries.
/// `dev.enodix.app` up to 0.8.1; `dev.enodix` in builds of the change that
/// first renamed it (#185, never released: CI's and developers' machines),
/// whose data moves the same way.
pub const FORMER_IDENTIFIERS: &[&str] = &["dev.enodix.app", "dev.enodix"];

/// In the current local folder while a move from a former name is under
/// way: its state (module documentation).
pub const MARKER: &str = ".identifier-moving";

/// The marker as it is written, before it is renamed into place.
const MARKER_WRITTEN: &str = ".identifier-moving.new";

/// WebView2's own folder in the local folder: a cache of the interface
/// (which keeps nothing in it), not the user's data.
pub const WEBVIEW_FOLDER: &str = "EBWebView";

/// What [`Notice::what`] says for the move of the name.
pub const FOLDERS: &str = "data folders";
pub const KEYCHAIN: &str = "keychain";

/// One name's two data folders: the settings folder and the local one (the
/// same folder outside Windows).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct NameFolders {
    pub settings: PathBuf,
    pub local: PathBuf,
}

impl NameFolders {
    /// The folders `identifier` names under the system's folders for
    /// settings and local data.
    pub fn named(settings_parent: &Path, local_parent: &Path, identifier: &str) -> Self {
        Self {
            settings: settings_parent.join(identifier),
            local: local_parent.join(identifier),
        }
    }

    /// Every folder that is the installed app's own, named `identifier` or
    /// one of [`FORMER_IDENTIFIERS`]: its logins are under those names
    /// alone (#519).
    pub fn installed(
        settings_parent: &Path,
        local_parent: &Path,
        identifier: &str,
    ) -> Vec<PathBuf> {
        std::iter::once(identifier)
            .chain(FORMER_IDENTIFIERS.iter().copied())
            .flat_map(|name| {
                let folders = Self::named(settings_parent, local_parent, name);
                [folders.settings, folders.local]
            })
            .collect()
    }

    /// The pairs of folders, the local one left out when it is the
    /// settings folder.
    fn each(&self) -> Vec<(&'static str, &Path)> {
        if self.settings == self.local {
            vec![("settings", &self.settings)]
        } else {
            vec![("settings", &self.settings), ("local", &self.local)]
        }
    }

    fn holds_data(&self) -> bool {
        self.each()
            .iter()
            .any(|(label, folder)| holds_data(label, folder))
    }

    /// A folder of the two that is a link (a junction or a symlink).
    fn linked(&self) -> Option<&Path> {
        self.each()
            .into_iter()
            .map(|(_, folder)| folder)
            .find(|folder| is_link(folder))
    }
}

/// Which name the data is under for this start: the current one, or the
/// former one at this index of [`Takeover::formers`] (of the list given to
/// [`name_in_use`]).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum NameInUse {
    Current,
    Former(usize),
}

/// Where a move from a former name stands (for a watcher; the tests stop
/// the process at each of them).
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum NameStep {
    /// The marker is written: the move is under way.
    Started,
    /// The keychain entries are copied and read back.
    CopiedEntries,
    /// One entry of a former folder is renamed into the current one.
    Moved { folder: &'static str, entry: String },
    /// The former folders hold nothing: the current name is the data.
    Committed,
    /// The former keychain entries are removed.
    RemovedEntries,
    /// The former folders are replaced with the file that says where the
    /// data went.
    LeftNote,
    /// One entry renamed back into a former folder by a move given up
    /// before the commit.
    PutBack { folder: &'static str, entry: String },
    /// One former folder replaced with its note (the settings one, then the
    /// local one).
    Noted { folder: &'static str },
}

/// One former name: its folders and, where the system has one (and
/// [`Takeover::keychain`] is given), its keychain entries.
pub struct Former {
    pub folders: NameFolders,
    pub keychain: Option<KeychainStore>,
}

/// What [`take_over`] needs.
pub struct Takeover<'a> {
    /// The former names, oldest first ([`FORMER_IDENTIFIERS`]).
    pub formers: Vec<Former>,
    pub current: NameFolders,
    /// The keychain under the current name, where the system has one.
    pub keychain: Option<KeychainStore>,
    /// The app's name and version, for the file left in place of a former
    /// folder.
    pub product: &'a str,
    pub version: &'a str,
    pub watch: &'a mut dyn FnMut(&NameStep),
}

/// What a start found. Keep it until [`settle`](super::settle) has run on
/// the folders in use: when they are a former name's, it holds the current
/// folder's moving lock so that no other copy moves them in between.
#[derive(Debug)]
pub struct TakenOver {
    pub in_use: NameInUse,
    /// Whether this start moved the data (or finished a move).
    pub moved: bool,
    pub notices: Vec<Notice>,
    _holding: Option<File>,
}

impl TakenOver {
    fn with(in_use: NameInUse, moved: bool, notices: Vec<Notice>) -> Self {
        Self {
            in_use,
            moved,
            notices,
            _holding: None,
        }
    }
}

/// The marker's phase (module documentation).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Phase {
    Moving,
    Stuck,
    Committed,
}

impl Phase {
    fn word(self) -> &'static str {
        match self {
            Phase::Moving => "moving",
            Phase::Stuck => "stuck",
            Phase::Committed => "committed",
        }
    }
}

/// What the marker in the current local folder says.
enum Marked {
    None,
    /// A move from the former name at this index, in this phase.
    At(Phase, usize),
    /// Not a marker this version wrote (its text).
    Unknown(String),
}

/// What became of one former name.
enum Outcome {
    /// It holds nothing.
    Nothing,
    /// Its data is under the current name now (all of it, or what is left
    /// is reported).
    Moved,
    /// The current name holds data already: it was left, and reported.
    BothHold,
    /// It stays in use for this start (reported).
    InUse,
}

/// Moves what is under the former names to the current one (module
/// documentation) and says which name this start uses.
pub fn take_over(options: Takeover<'_>) -> TakenOver {
    let Takeover {
        formers,
        current,
        keychain,
        product,
        version,
        watch,
    } = options;
    let mut notices = Vec::new();
    let former_folders: Vec<NameFolders> = formers.iter().map(|f| f.folders.clone()).collect();
    let moving = match fs::create_dir_all(&current.local)
        .and_then(|()| open_lock(&current.local.join(MOVING_LOCK)))
        .and_then(|lock| lock.lock().map(|()| lock))
    {
        Ok(lock) => lock,
        Err(error) => {
            // Without the lock nothing is moved; the data is used where
            // it is found.
            let in_use = name_in_use(&former_folders, &current);
            if let NameInUse::Former(index) = in_use {
                notices.push(not_moved(
                    &former_folders[index],
                    &current,
                    &format!("{} cannot be used ({error})", current.local.display()),
                ));
            }
            return TakenOver::with(in_use, false, notices);
        }
    };
    let marker = current.local.join(MARKER);
    let resumed = match marked(&marker, &former_folders) {
        Marked::None => None,
        Marked::At(phase, index) => Some((phase, index)),
        Marked::Unknown(named) => {
            let in_use = name_in_use(&former_folders, &current);
            notices.push(Notice {
                what: FOLDERS,
                kind: NoticeKind::NotMoved,
                message: format!(
                    "{} says a move of the data is under way ({named:?}), but not in words this \
                     version of the app wrote; nothing was moved or deleted, and the app uses \
                     {}. If a move was cut short, part of the data may be in the other places \
                     it is kept: {}. Close the app and look in each before you remove anything",
                    marker.display(),
                    match in_use {
                        NameInUse::Current => shown(&current),
                        NameInUse::Former(index) => shown(&former_folders[index]),
                    },
                    std::iter::once(&current)
                        .chain(&former_folders)
                        .filter(|folders| folders.holds_data())
                        .map(shown)
                        .collect::<Vec<_>>()
                        .join("; ")
                ),
            });
            return held_if_former(in_use, false, notices, moving);
        }
    };
    let mut run = Run {
        current: &current,
        keychain: keychain.as_ref(),
        marker: &marker,
        product,
        version,
        watch,
        notices: &mut notices,
    };
    let order = resumed
        .map(|(phase, index)| (Some(phase), index))
        .into_iter()
        .chain(
            (0..formers.len())
                .filter(|&index| resumed.map(|(_, at)| at) != Some(index))
                .map(|index| (None, index)),
        );
    let mut moved = false;
    for (phase, index) in order {
        match run.one(&formers[index], phase) {
            Outcome::Nothing | Outcome::BothHold => {}
            Outcome::Moved => moved = true,
            Outcome::InUse => {
                return held_if_former(NameInUse::Former(index), moved, notices, moving);
            }
        }
    }
    drop(moving);
    TakenOver::with(NameInUse::Current, moved, notices)
}

fn held_if_former(in_use: NameInUse, moved: bool, notices: Vec<Notice>, moving: File) -> TakenOver {
    TakenOver {
        in_use,
        moved,
        notices,
        _holding: matches!(in_use, NameInUse::Former(_)).then_some(moving),
    }
}

/// One start's move, under the current folder's moving lock.
struct Run<'a, 'w> {
    current: &'a NameFolders,
    keychain: Option<&'a KeychainStore>,
    marker: &'a Path,
    product: &'a str,
    version: &'a str,
    watch: &'a mut (dyn FnMut(&NameStep) + 'w),
    notices: &'a mut Vec<Notice>,
}

impl Run<'_, '_> {
    /// One former name, from the state the marker gives (`None`: idle).
    fn one(&mut self, former_name: &Former, phase: Option<Phase>) -> Outcome {
        let former = &former_name.folders;
        let current = self.current;
        if former == current {
            // The current name in the list (a build made before it was
            // taken out): there is nothing to move.
            return Outcome::Nothing;
        }
        let keychains = former_name.keychain.as_ref().zip(self.keychain);
        if phase.is_none() {
            let former_has_data = former.holds_data();
            let former_logins = match keychains.map(|(former, _)| entries_of(former)) {
                None => 0,
                Some(Ok(count)) => count,
                Some(Err(error)) => {
                    if !former_has_data {
                        return Outcome::Nothing;
                    }
                    self.notices.push(not_moved(
                        former,
                        current,
                        &format!("the saved logins cannot be read ({error})"),
                    ));
                    return Outcome::InUse;
                }
            };
            if !former_has_data && former_logins == 0 {
                return Outcome::Nothing;
            }
            if current.holds_data() {
                self.notices
                    .push(both_hold(former, current, former_has_data));
                return Outcome::BothHold;
            }
            if let Some(link) = former.linked() {
                self.notices.push(not_moved(
                    former,
                    current,
                    &format!(
                        "{} is a link to a folder elsewhere (a junction or a symbolic link), and \
                         the app does not move what a link points to. To move it: close the \
                         app, make the link (or the folder) under the new name, {}, and remove \
                         the old link; or leave it, and the app goes on using it",
                        link.display(),
                        beside_named(link, current)
                    ),
                ));
                return Outcome::InUse;
            }
        }
        // Older copies starting meanwhile wait for these until the notes
        // are in place.
        let held = match alone(former) {
            Ok(held) => held,
            Err(reason) => {
                self.notices.push(Notice {
                    what: FOLDERS,
                    kind: NoticeKind::OtherCopyRunning,
                    message: match phase {
                        Some(Phase::Committed) => format!(
                            "the data is in {}; what is left in {} is moved at a start while no \
                             older copy runs ({reason})",
                            shown(current),
                            shown(former)
                        ),
                        _ => format!(
                            "the data stays in {} for now: {reason}; it moves to {} at a start \
                             while none runs",
                            shown(former),
                            shown(current)
                        ),
                    },
                });
                return match phase {
                    Some(Phase::Committed) => Outcome::Moved,
                    _ => Outcome::InUse,
                };
            }
        };
        let outcome = match phase {
            Some(Phase::Committed) => self.forward(former_name, keychains),
            None | Some(Phase::Moving) | Some(Phase::Stuck) => {
                if phase.is_none() {
                    if let Err(error) = write_marker(self.marker, Phase::Moving, former) {
                        self.notices.push(not_moved(
                            former,
                            current,
                            &format!("{} could not be written ({error})", self.marker.display()),
                        ));
                        return Outcome::InUse;
                    }
                    (self.watch)(&NameStep::Started);
                }
                self.moving(former_name, keychains)
            }
        };
        drop(held);
        outcome
    }

    /// Moving: every login copied, every entry renamed; then committed and
    /// forward. A failure puts everything back that it can.
    fn moving(
        &mut self,
        former_name: &Former,
        keychains: Option<(&KeychainStore, &KeychainStore)>,
    ) -> Outcome {
        let former = &former_name.folders;
        let current = self.current;
        // Strict: a name under both names stops it, so nothing is kept.
        let result = copy_logins(keychains, self.watch)
            .and_then(|()| move_entries(former, current, self.watch, Strict::Yes).map(|_| ()));
        match result {
            Ok(()) => {
                if let Err(error) = write_marker(self.marker, Phase::Committed, former) {
                    // Everything is under the current name; the marker still
                    // says moving, so the next start renames nothing more,
                    // writes it and goes forward.
                    self.notices.push(left_behind(
                        FOLDERS,
                        &format!(
                            "the data moved to {}, but {} could not be written ({error}); the \
                             move is finished at the next start",
                            shown(current),
                            self.marker.display()
                        ),
                    ));
                    return Outcome::Moved;
                }
                (self.watch)(&NameStep::Committed);
                self.forward(former_name, keychains)
            }
            Err(reason) => match put_back(former, current, keychains, self.watch) {
                Ok(()) => {
                    let _ = fs::remove_file(self.marker);
                    self.notices.push(not_moved(former, current, &reason));
                    Outcome::InUse
                }
                Err(stays) => {
                    // Not recorded as stuck (the marker cannot be written
                    // either): it still says moving, so `enodix-cli`, which
                    // takes that for a move about to finish, looks under the
                    // current name until a start records it.
                    let unrecorded = match write_marker(self.marker, Phase::Stuck, former) {
                        Ok(()) => String::new(),
                        Err(error) => format!(
                            " This could not be recorded in {} ({error}): until it can, \
                             enodix-cli and scripts look for the data in {}, not where the app \
                             uses it.",
                            self.marker.display(),
                            shown(current)
                        ),
                    };
                    self.notices.push(Notice {
                        what: FOLDERS,
                        kind: NoticeKind::NotMoved,
                        message: format!(
                            "the move of the data from {} to {} stopped ({reason}), and not \
                             everything could be put back ({stays}); nothing was deleted or \
                             written over. The app uses {} and tries again at its next start; \
                             if something you expect is missing, it is in {}.{unrecorded}",
                            shown(former),
                            shown(current),
                            shown(former),
                            shown(current)
                        ),
                    });
                    Outcome::InUse
                }
            },
        }
    }

    /// Committed: only forward. What is still under the former name moves
    /// where its name is free, the logins are copied again and the former
    /// ones removed, the Python choice pointed, the notes left.
    fn forward(
        &mut self,
        former_name: &Former,
        keychains: Option<(&KeychainStore, &KeychainStore)>,
    ) -> Outcome {
        let former = &former_name.folders;
        let current = self.current;
        let mut finished = true;
        match move_entries(former, current, &mut |_| {}, Strict::No) {
            Ok(kept) => {
                for name in kept {
                    finished = false;
                    self.notices.push(left_behind(
                        FOLDERS,
                        &format!(
                            "{name} is under both names: it was written under the former one \
                             after the data moved (by an older version of the app?). Both are \
                             kept and the app uses the one in {}; look at the other and copy \
                             what you need from it, before you remove it",
                            shown(current)
                        ),
                    ));
                }
            }
            Err(error) => {
                finished = false;
                self.notices.push(left_behind(
                    FOLDERS,
                    &format!(
                        "the data is in {}, but what is left in {} could not be moved \
                         ({error}); it is tried again at the next start",
                        shown(current),
                        shown(former)
                    ),
                ));
            }
        }
        point_choice_at_moved_environment(former, current);
        if let Some((former_keychain, current_keychain)) = keychains {
            let copied = current_keychain
                .copy_entries_from(former_keychain)
                .and_then(|copied| {
                    current_keychain
                        .remove_copied_from(former_keychain)
                        .map(|_| copied)
                });
            match copied {
                Ok(copied) => {
                    (self.watch)(&NameStep::RemovedEntries);
                    self.report_kept(&copied);
                }
                Err(error) => {
                    finished = false;
                    self.notices.push(left_behind(
                        KEYCHAIN,
                        &format!(
                            "the saved logins are under the name {}, but those under {} could \
                             not all be removed ({error}); it is tried again at the next start",
                            current_keychain.prefix(),
                            former_keychain.prefix()
                        ),
                    ));
                }
            }
        }
        let note = stub_text(self.product, self.version, current);
        for (label, from) in former.each() {
            if holds_data(label, from) {
                // What is under both names, reported above.
                continue;
            }
            if let Err(error) = leave_note(from, &note).inspect(|()| {
                (self.watch)(&NameStep::Noted { folder: label });
            }) {
                finished = false;
                self.notices.push(left_behind(
                    FOLDERS,
                    &format!(
                        "the data moved to {}, but {} could not be replaced with a note \
                             ({error}); it is tried again at the next start",
                        shown(current),
                        from.display()
                    ),
                ));
            }
        }
        if finished {
            (self.watch)(&NameStep::LeftNote);
            let _ = fs::remove_file(self.marker);
        }
        Outcome::Moved
    }

    fn report_kept(&mut self, copied: &CopiedEntries) {
        for name in copied.kept.iter().chain(&copied.unreadable) {
            self.notices.push(left_behind(
                KEYCHAIN,
                &format!(
                    "the Windows credential {name} was left as it is: it is not one the app can \
                     move, or one under the new name holds another value; look at it in \
                     Credential Manager"
                ),
            ));
        }
    }
}

/// Which name holds the data, looking only (`enodix-cli`, which never
/// moves it), as [`take_over`] would decide: the current one once a move
/// is under way or committed, the former one of a move that is stuck, else
/// the current one when it holds data, else the oldest former one that
/// does.
pub fn name_in_use(formers: &[NameFolders], current: &NameFolders) -> NameInUse {
    match marked(&current.local.join(MARKER), formers) {
        Marked::At(Phase::Stuck, index) => return NameInUse::Former(index),
        Marked::At(_, _) => return NameInUse::Current,
        Marked::None | Marked::Unknown(_) => {}
    }
    if current.holds_data() {
        return NameInUse::Current;
    }
    formers
        .iter()
        .position(|former| former != current && former.holds_data())
        .map_or(NameInUse::Current, NameInUse::Former)
}

/// The words of the file left where a former folder was.
pub fn stub_text(product: &str, version: &str, current: &NameFolders) -> String {
    let folders = current
        .each()
        .iter()
        .map(|(_, folder)| folder.display().to_string())
        .collect::<Vec<_>>()
        .join(" and ");
    format!(
        "{product} {version} moved the data that was in the folder of this name to {folders} \
         (and its saved logins to the new name in the system's keychain).\n\n\
         This file stands in the folder's place so that an older version of {product}, started \
         by mistake, does not begin again with no settings, saved logins or trusted host keys: \
         it cannot use this place. Use {product} {version} or later.\n\n\
         Remove this file only once no older version of {product} is used.\n"
    )
}

/// Copies the logins (each read back); the former ones stay.
fn copy_logins(
    keychains: Option<(&KeychainStore, &KeychainStore)>,
    watch: &mut dyn FnMut(&NameStep),
) -> Result<(), String> {
    if let Some((former_keychain, current_keychain)) = keychains {
        let copied = current_keychain
            .copy_entries_from(former_keychain)
            .map_err(|error| format!("the saved logins could not be copied ({error})"))?;
        // What is kept (not the app's, or another value under the new name)
        // is reported once the move is done: nothing is written over.
        let _ = copied;
        watch(&NameStep::CopiedEntries);
    }
    Ok(())
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Strict {
    /// Moving: a name under both is a failure.
    Yes,
    /// Committed: a name under both is kept in both and returned.
    No,
}

/// Renames every entry of the former folders into the current ones, never
/// over one that is there. Returns the names found in both (kept), or why
/// it stopped.
fn move_entries(
    former: &NameFolders,
    current: &NameFolders,
    watch: &mut dyn FnMut(&NameStep),
    strict: Strict,
) -> Result<Vec<String>, String> {
    let mut kept = Vec::new();
    for ((label, from), (_, to)) in former.each().into_iter().zip(current.each()) {
        let Ok(meta) = fs::symlink_metadata(from) else {
            continue;
        };
        if meta.file_type().is_symlink() {
            return Err(format!(
                "{} is a link to a folder elsewhere, which the app does not move",
                from.display()
            ));
        }
        if !meta.is_dir() {
            // The note of an earlier move: nothing here.
            continue;
        }
        fs::create_dir_all(to)
            .and_then(|()| fs::set_permissions(to, owners_too(meta.permissions())))
            .map_err(|error| format!("{} cannot be made ({error})", to.display()))?;
        let entries = fs::read_dir(from)
            .map_err(|error| format!("{} cannot be read ({error})", from.display()))?;
        for entry in entries {
            let entry =
                entry.map_err(|error| format!("{} cannot be read ({error})", from.display()))?;
            let name = entry.file_name();
            if !is_data(&name) {
                // The locks, a marker of a move into this former name, an
                // agent's socket: not data, they go with the folder.
                continue;
            }
            let target = to.join(&name);
            if is_cache(label, &name) && present(&target) {
                if strict == Strict::No {
                    // Two caches after the commit: the current one is the
                    // one in use; the former one (WebView2's cache, which
                    // the interface keeps nothing in) is deleted, so that
                    // its folder can be replaced by the note.
                    remove_all(&entry.path()).map_err(|error| {
                        format!("{} could not be deleted ({error})", entry.path().display())
                    })?;
                    continue;
                }
                // Made by a start that used the former name: a cache.
                remove_all(&target)
                    .map_err(|error| format!("{} is in the way ({error})", target.display()))?;
            }
            match rename_new(&entry.path(), &target) {
                Ok(()) => watch(&NameStep::Moved {
                    folder: label,
                    entry: name.to_string_lossy().into_owned(),
                }),
                Err(error) if error.kind() == io::ErrorKind::AlreadyExists => {
                    let both = format!("{} (and {})", target.display(), entry.path().display());
                    match strict {
                        Strict::Yes => return Err(format!("{both} is there already")),
                        Strict::No => kept.push(both),
                    }
                }
                Err(error) => {
                    let advice = if cross_device(&error) {
                        ": the two folders are on different drives, and the app moves only by \
                         renaming. Close the app, move the folder yourself to the new name \
                         beside it, then start the app"
                    } else {
                        ""
                    };
                    return Err(format!(
                        "{} could not be moved to {} ({error}){advice}",
                        entry.path().display(),
                        to.display()
                    ));
                }
            }
        }
    }
    Ok(kept)
}

/// A former folder's permissions for the current one, which the app must
/// be able to write itself (its marker, its locks, an undo): the owner's
/// read, write and search always kept; the rest (Linux: nobody else's,
/// 0700) as the former folder had it.
fn owners_too(permissions: fs::Permissions) -> fs::Permissions {
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        fs::Permissions::from_mode(permissions.mode() & 0o7777 | 0o700)
    }
    #[cfg(not(unix))]
    {
        // Windows: the read-only flag, which a folder ignores anyway.
        let mut permissions = permissions;
        #[allow(clippy::permissions_set_readonly_false)]
        permissions.set_readonly(false);
        permissions
    }
}

/// Puts back what a move that stopped before the commit did: every entry
/// of the current folders (all of them the former name's: the current name
/// held no data when the move began) renamed back where its name is free,
/// and the copies of the logins removed. `Err` with what stays.
fn put_back(
    former: &NameFolders,
    current: &NameFolders,
    keychains: Option<(&KeychainStore, &KeychainStore)>,
    watch: &mut dyn FnMut(&NameStep),
) -> Result<(), String> {
    let mut stays = Vec::new();
    for ((label, from), (_, to)) in former.each().into_iter().zip(current.each()) {
        let Ok(entries) = fs::read_dir(to) else {
            continue;
        };
        for entry in entries.flatten() {
            let name = entry.file_name();
            if !is_data(&name) {
                continue;
            }
            let back = from.join(&name);
            if is_cache(label, &name) && present(&back) {
                // Two caches: the current one stays.
                continue;
            }
            match fs::create_dir_all(from).and_then(|()| rename_new(&entry.path(), &back)) {
                Ok(()) => watch(&NameStep::PutBack {
                    folder: label,
                    entry: name.to_string_lossy().into_owned(),
                }),
                Err(error) => stays.push(if error.kind() == io::ErrorKind::AlreadyExists {
                    format!("{} is in both folders", name.to_string_lossy())
                } else {
                    format!("{} ({error})", entry.path().display())
                }),
            }
        }
    }
    if let Some((former_keychain, current_keychain)) = keychains {
        if let Err(error) = current_keychain.remove_copies_of(former_keychain) {
            stays.push(format!("the copies of the saved logins ({error})"));
        }
    }
    if stays.is_empty() {
        Ok(())
    } else {
        Err(stays.join("; "))
    }
}

/// Replaces the emptied former folder `folder` with the note (already a
/// file: left as it is). The locks, an agent's stale socket and a marker
/// are deleted first; anything else left in it is an error.
fn leave_note(folder: &Path, note: &str) -> io::Result<()> {
    match fs::symlink_metadata(folder) {
        Err(error) if error.kind() == io::ErrorKind::NotFound => {}
        Err(error) => return Err(error),
        Ok(meta) if !meta.is_dir() => return Ok(()),
        Ok(_) => {
            for name in [
                MOVING_LOCK,
                RUNNING_LOCK,
                MARKER,
                MARKER_WRITTEN,
                AGENT_SOCKET,
            ] {
                match fs::remove_file(folder.join(name)) {
                    Err(error) if error.kind() != io::ErrorKind::NotFound => return Err(error),
                    _ => {}
                }
            }
            if let Err(error) = fs::remove_dir(folder) {
                // Say what is in the way: what is left in it, or, with
                // nothing left, something that has it open.
                let left: Vec<String> = fs::read_dir(folder)
                    .map(|entries| {
                        entries
                            .flatten()
                            .map(|entry| entry.file_name().to_string_lossy().into_owned())
                            .collect()
                    })
                    .unwrap_or_default();
                return Err(io::Error::new(
                    error.kind(),
                    if left.is_empty() {
                        format!(
                            "{error}; it is empty, so a window, a shell or another program \
                             has it open"
                        )
                    } else {
                        format!("{error}; it still holds {}", left.join(", "))
                    },
                ));
            }
        }
    }
    let mut temporary = folder.as_os_str().to_owned();
    temporary.push(".note");
    let temporary = PathBuf::from(temporary);
    let mut file = File::create(&temporary)?;
    io::Write::write_all(&mut file, note.as_bytes())?;
    file.sync_all()?;
    drop(file);
    rename_new(&temporary, folder).inspect_err(|_| {
        let _ = fs::remove_file(&temporary);
    })
}

/// Whether no copy of an older version runs on the former folders: their
/// moving and running locks are free (tried for a moment: a copy that is
/// just ending holds them a little longer), and no credential agent
/// answers on the socket in the settings folder. Returns the locks held
/// (made where the local folder is one): an older copy that starts
/// meanwhile waits on the moving one.
fn alone(former: &NameFolders) -> Result<Vec<File>, String> {
    let other = "a copy of an older version of the app is running";
    #[cfg(unix)]
    if std::os::unix::net::UnixStream::connect(former.settings.join(AGENT_SOCKET)).is_ok() {
        return Err(other.into());
    }
    let mut held = Vec::new();
    let local_is_folder = fs::symlink_metadata(&former.local).is_ok_and(|meta| meta.is_dir());
    for name in [MOVING_LOCK, RUNNING_LOCK] {
        let path = former.local.join(name);
        if !local_is_folder && !present(&path) {
            continue;
        }
        let lock =
            open_deletable_lock(&path).map_err(|error| format!("{} ({error})", path.display()))?;
        let deadline = Instant::now() + Duration::from_secs(1);
        loop {
            match lock.try_lock() {
                Ok(()) => {
                    held.push(lock);
                    break;
                }
                Err(fs::TryLockError::WouldBlock) if Instant::now() < deadline => {
                    std::thread::sleep(Duration::from_millis(50));
                }
                Err(fs::TryLockError::WouldBlock) => return Err(other.into()),
                Err(fs::TryLockError::Error(error)) => {
                    return Err(format!("{} ({error})", path.display()))
                }
            }
        }
    }
    Ok(held)
}

/// Points the Python choice at the environment in the current folder when
/// it named one under a former folder.
fn point_choice_at_moved_environment(former: &NameFolders, current: &NameFolders) {
    let Some(choice) = PythonChoice::load(&current.settings) else {
        return;
    };
    for ((_, from), (_, to)) in former.each().into_iter().zip(current.each()) {
        let Ok(inside) = choice.interpreter.strip_prefix(from) else {
            continue;
        };
        if !inside.starts_with(ENVIRONMENT_FOLDER) {
            continue;
        }
        let pointed = PythonChoice {
            interpreter: to.join(inside),
            ..choice
        };
        if let Err(error) = pointed.save(&current.settings) {
            eprintln!("the Python choice still names the environment's old folder: {error}");
        }
        return;
    }
}

fn not_moved(former: &NameFolders, current: &NameFolders, reason: &str) -> Notice {
    Notice {
        what: FOLDERS,
        kind: NoticeKind::NotMoved,
        message: format!(
            "the data in {} could not be moved to {}: {reason}. Nothing was deleted or written \
             over: the app uses it where it is and tries again at its next start",
            shown(former),
            shown(current)
        ),
    }
}

fn both_hold(former: &NameFolders, current: &NameFolders, folders: bool) -> Notice {
    let what = if folders {
        format!("{} holds data too", shown(former))
    } else {
        "the keychain holds saved logins under a former name too".into()
    };
    Notice {
        what: FOLDERS,
        kind: NoticeKind::BothHold,
        message: format!(
            "{what} (an older version of the app run after the data moved, or a copy put \
             back?). The app uses {} and changed neither. If something you expect is missing, \
             it may be in the other: close the app and copy what you need from there; do not \
             delete either folder before you have looked in it",
            shown(current)
        ),
    }
}

fn left_behind(what: &'static str, message: &str) -> Notice {
    Notice {
        what,
        kind: NoticeKind::LeftBehind,
        message: message.into(),
    }
}

/// The folders, as the user reads them.
fn shown(folders: &NameFolders) -> String {
    folders
        .each()
        .iter()
        .map(|(_, folder)| folder.display().to_string())
        .collect::<Vec<_>>()
        .join(" and ")
}

/// The current name's folder that stands where `link` is among the
/// former's.
fn beside_named(link: &Path, current: &NameFolders) -> String {
    let parent = link.parent();
    current
        .each()
        .into_iter()
        .map(|(_, folder)| folder)
        .find(|folder| folder.parent() == parent)
        .unwrap_or(&current.settings)
        .display()
        .to_string()
}

fn entries_of(keychain: &KeychainStore) -> Result<usize, crate::credentials::StoreError> {
    keychain
        .count_all()
        .map(|found| found.profiles + found.secrets)
}

/// Whether an entry of a data folder moves with the data: anything but the
/// two locks, the marker (and its copy being written) and an agent's
/// socket, which belong to the folder.
fn is_data(name: &std::ffi::OsStr) -> bool {
    name != MOVING_LOCK
        && name != RUNNING_LOCK
        && name != MARKER
        && name != MARKER_WRITTEN
        && name != AGENT_SOCKET
}

/// Whether an entry is WebView2's cache: [`WEBVIEW_FOLDER`] in the local
/// folder, where WebView2 keeps it (Windows). Of that name anywhere else
/// (the settings folder) it is data like any other: moved or kept, never
/// deleted.
fn is_cache(label: &str, name: &std::ffi::OsStr) -> bool {
    label == "local" && name == WEBVIEW_FOLDER
}

/// Whether the folder labelled `label` holds the user's data: anything that
/// moves but WebView2's cache. A link is followed: a former folder that is
/// a link to data holds data (and is not moved).
fn holds_data(label: &str, folder: &Path) -> bool {
    let Ok(entries) = fs::read_dir(folder) else {
        return false;
    };
    entries.flatten().any(|entry| {
        let name = entry.file_name();
        is_data(&name) && !is_cache(label, &name)
    })
}

/// A rename refused because the two places are on different drives.
fn cross_device(error: &io::Error) -> bool {
    #[cfg(windows)]
    {
        // ERROR_NOT_SAME_DEVICE.
        error.raw_os_error() == Some(17)
    }
    #[cfg(unix)]
    {
        error.raw_os_error() == Some(libc::EXDEV)
    }
}

/// A junction or a symbolic link (not followed).
fn is_link(path: &Path) -> bool {
    fs::symlink_metadata(path).is_ok_and(|meta| meta.file_type().is_symlink())
}

fn present(path: &Path) -> bool {
    fs::symlink_metadata(path).is_ok()
}

/// Removes `path`: a folder with what is in it, a file, or a link itself
/// (never what it points to).
fn remove_all(path: &Path) -> io::Result<()> {
    match fs::symlink_metadata(path) {
        Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(()),
        Err(error) => Err(error),
        Ok(meta) if meta.file_type().is_symlink() => remove_link(path),
        Ok(meta) if meta.is_dir() => fs::remove_dir_all(path),
        Ok(_) => fs::remove_file(path),
    }
}

/// Removes the link `path` itself. On Windows a directory junction or a
/// directory symbolic link is removed as a folder (`remove_file` refuses
/// it), a file symbolic link as a file; neither follows the link.
fn remove_link(path: &Path) -> io::Result<()> {
    #[cfg(windows)]
    {
        fs::remove_dir(path).or_else(|_| fs::remove_file(path))
    }
    #[cfg(not(windows))]
    {
        fs::remove_file(path)
    }
}

fn open_lock(path: &Path) -> io::Result<File> {
    fs::OpenOptions::new()
        .read(true)
        .write(true)
        .create(true)
        .truncate(false)
        .open(path)
}

/// A former folder's lock, opened so that it can be deleted while held
/// (Windows: with delete sharing), for the note to replace the folder.
fn open_deletable_lock(path: &Path) -> io::Result<File> {
    let mut options = fs::OpenOptions::new();
    options.read(true).write(true).create(true).truncate(false);
    #[cfg(windows)]
    {
        use std::os::windows::fs::OpenOptionsExt;
        // FILE_SHARE_READ | FILE_SHARE_WRITE | FILE_SHARE_DELETE.
        options.share_mode(0x1 | 0x2 | 0x4);
    }
    options.open(path)
}

fn marked(marker: &Path, formers: &[NameFolders]) -> Marked {
    if !present(marker) {
        return Marked::None;
    }
    let text = fs::read_to_string(marker).unwrap_or_default();
    let (word, named) = text.split_once('\n').unwrap_or((text.as_str(), ""));
    let phase = match word {
        "moving" => Phase::Moving,
        "stuck" => Phase::Stuck,
        "committed" => Phase::Committed,
        _ => return Marked::Unknown(text),
    };
    formers
        .iter()
        .position(|former| same_folder(&marker_folder(former), named))
        .map_or(Marked::Unknown(text.clone()), |index| {
            Marked::At(phase, index)
        })
}

/// Whether the marker's folder is this one: on Windows whatever the case of
/// its letters (a profile folder renamed only in case is the same folder).
fn same_folder(written: &str, named: &str) -> bool {
    if cfg!(windows) {
        written.to_lowercase() == named.to_lowercase()
    } else {
        written == named
    }
}

/// How the marker names a former name: its local folder.
fn marker_folder(former: &NameFolders) -> String {
    former.local.to_string_lossy().into_owned()
}

/// Writes the marker: a file beside it, synced, renamed over it (the one
/// file the move replaces: its own).
fn write_marker(path: &Path, phase: Phase, former: &NameFolders) -> io::Result<()> {
    let temporary = path.with_file_name(MARKER_WRITTEN);
    let mut file = File::create(&temporary)?;
    io::Write::write_all(
        &mut file,
        format!("{}\n{}", phase.word(), marker_folder(former)).as_bytes(),
    )?;
    file.sync_all()?;
    drop(file);
    fs::rename(&temporary, path)
}

/// Renames `from` to `to` unless `to` is there: never replaces
/// ([`io::ErrorKind::AlreadyExists`] then).
pub(crate) fn rename_new(from: &Path, to: &Path) -> io::Result<()> {
    #[cfg(windows)]
    {
        use std::os::windows::ffi::OsStrExt;
        use windows_sys::Win32::Storage::FileSystem::{MoveFileExW, MOVEFILE_WRITE_THROUGH};
        let wide = |path: &Path| -> Vec<u16> {
            path.as_os_str()
                .encode_wide()
                .chain(std::iter::once(0))
                .collect()
        };
        let (from_wide, to_wide) = (wide(from), wide(to));
        // SAFETY: both are NUL-terminated wide strings that outlive the
        // call. Without MOVEFILE_REPLACE_EXISTING it fails when `to` exists.
        let moved =
            unsafe { MoveFileExW(from_wide.as_ptr(), to_wide.as_ptr(), MOVEFILE_WRITE_THROUGH) };
        if moved != 0 {
            return Ok(());
        }
        let error = io::Error::last_os_error();
        // ERROR_FILE_EXISTS, ERROR_ALREADY_EXISTS.
        if matches!(error.raw_os_error(), Some(80 | 183)) {
            Err(io::Error::new(io::ErrorKind::AlreadyExists, error))
        } else {
            Err(error)
        }
    }
    #[cfg(target_os = "linux")]
    {
        use std::ffi::CString;
        use std::os::unix::ffi::OsStrExt;
        let c = |path: &Path| {
            CString::new(path.as_os_str().as_bytes())
                .map_err(|error| io::Error::new(io::ErrorKind::InvalidInput, error))
        };
        let (from_c, to_c) = (c(from)?, c(to)?);
        // SAFETY: both are NUL-terminated paths that outlive the call.
        let done = unsafe {
            libc::renameat2(
                libc::AT_FDCWD,
                from_c.as_ptr(),
                libc::AT_FDCWD,
                to_c.as_ptr(),
                libc::RENAME_NOREPLACE,
            )
        };
        if done == 0 {
            return Ok(());
        }
        let error = io::Error::last_os_error();
        match error.raw_os_error() {
            Some(libc::EEXIST) => return Err(io::Error::new(io::ErrorKind::AlreadyExists, error)),
            // A file system without it: looked at first, under the lock.
            Some(libc::EINVAL | libc::ENOSYS) => {}
            _ => return Err(error),
        }
    }
    #[cfg(not(windows))]
    {
        // Without RENAME_NOREPLACE (another Unix, or a Linux file system
        // without it). A file: a hard link, which fails when the name is
        // taken, whoever takes it in between, then the old name removed. A
        // folder cannot be linked, but a rename can only put it in the
        // place of an empty folder (a file there, or a folder with
        // anything in it, fails it), so nothing is lost; a name that is
        // there is refused first.
        let exists = || {
            io::Error::new(
                io::ErrorKind::AlreadyExists,
                format!("{} is there already", to.display()),
            )
        };
        let source = fs::symlink_metadata(from)?;
        if source.is_dir() {
            if present(to) {
                return Err(exists());
            }
            return fs::rename(from, to);
        }
        {
            use std::os::unix::fs::MetadataExt;
            if let Ok(target) = fs::symlink_metadata(to) {
                // A move cut short between the link and the removal: the
                // two names are one file, and the old one goes.
                if (target.dev(), target.ino()) == (source.dev(), source.ino()) {
                    return fs::remove_file(from);
                }
                return Err(exists());
            }
        }
        match fs::hard_link(from, to) {
            Ok(()) => fs::remove_file(from),
            Err(error) if error.kind() == io::ErrorKind::AlreadyExists => Err(exists()),
            // Another drive: kept as it is, so that the move says to move
            // the folder by hand.
            Err(error) if cross_device(&error) => Err(error),
            Err(error) => Err(io::Error::new(
                error.kind(),
                format!(
                    "this file system can neither rename without replacing nor make a hard \
                     link ({error}), so the app does not move files on it"
                ),
            )),
        }
    }
}
