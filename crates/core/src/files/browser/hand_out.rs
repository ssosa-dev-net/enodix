//! Files and folders of a device handed to another program (#167): dragged
//! out of the Files tab to the desktop, where the system asks for each file's
//! bytes and never says where they go.
//!
//! What was picked is offered first ([`FileBrowsers::offer_files`],
//! [`FileBrowsers::offer_folder`]): the names, sizes and times the other
//! program is told, with nothing moved. Once it is dropped,
//! [`FileBrowsers::hand_out`] downloads everything into a private folder of
//! the app, through the transfer engine as any download, so with the same
//! checks of the names, the same list of transfers and the same Cancel.
//! [`HandOut::file`] then gives a file only when it is there **whole**: a
//! transfer that failed or was cancelled gives none, so the other program never
//! gets the beginning of a file that looks like all of it.
//!
//! The private folder goes with [`HandOut::finish`], which also stops what was
//! not asked for yet; one that a crash left is removed as the editor's are
//! ([`super::sweep_edit_scratch`]).
//!
//! Where the system does say which folder the files were dropped in, none of
//! this is needed: that is an ordinary download.

use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, MutexGuard};
use std::time::{Duration, SystemTime};

use serde::Deserialize;

use super::edit::{make_private, HAND_OUT_PREFIX};
use super::{
    bad_name, join_path, listed_name, local_path, Added, BrowseError, BrowserId, FileBrowsers,
    FolderStarted, PlanId,
};
use crate::files::transfer::{Outcome, Transfer, TransferWatch};

/// The longest path of a piece, in UTF-16 units: what Windows has room for in
/// the list of files a program offers another (`MAX_PATH` with its end).
pub const PIECE_NAME_MAX: usize = 259;

const NAME_TOO_LONG: &str =
    "its path is too long to be dragged to another program: use Download instead";

/// A file to offer, as the listing shows it.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
pub struct OfferedFile {
    pub name: String,
    pub size: Option<u64>,
    /// Seconds since 1970.
    pub modified: Option<u64>,
}

/// One file or folder of what is offered.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Piece {
    /// Its path from where it is dropped, with `/` between the parts. Each part
    /// is a plain file name; a folder comes before what is in it.
    pub path: String,
    pub folder: bool,
    /// What the device says; not known for a folder.
    pub size: Option<u64>,
    pub modified: Option<SystemTime>,
}

/// Why a piece cannot be handed over.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum HandOutError {
    /// Its transfer was cancelled, or the whole hand-over was finished.
    #[error("the transfer was cancelled")]
    Cancelled,
    #[error("{0}")]
    Failed(String),
}

/// What [`FileBrowsers::hand_out`] started, for the tab to show.
#[derive(Debug)]
pub enum HandedOut {
    /// Files, one transfer each.
    Files(Vec<(Added, TransferWatch)>),
    /// A folder's run, whose end [`FileBrowsers::folder_summary`] tells.
    Folder(FolderStarted, Vec<TransferWatch>),
}

enum What {
    Files { folder: String, names: Vec<String> },
    Folder(PlanId),
}

/// Files, or a folder, offered to another program.
pub struct HandOut {
    browser: BrowserId,
    what: What,
    pieces: Arc<[Piece]>,
    stage: PathBuf,
    state: Mutex<State>,
}

#[derive(Default)]
struct State {
    /// The hand-over began: once only.
    begun: bool,
    finished: bool,
    /// The file and its transfer, by the piece's number; none for a folder,
    /// and for a file that failed before it began.
    coming: HashMap<usize, (PathBuf, TransferWatch)>,
    failed: HashMap<usize, String>,
    ids: Vec<super::TransferId>,
}

impl HandOut {
    pub fn pieces(&self) -> &Arc<[Piece]> {
        &self.pieces
    }

    fn state(&self) -> MutexGuard<'_, State> {
        self.state.lock().unwrap_or_else(|e| e.into_inner())
    }

    /// Waits until piece `at` is here whole and gives where it is. The file is
    /// there until [`Self::finish`].
    pub async fn file(&self, at: usize) -> Result<PathBuf, HandOutError> {
        let (path, watch) = {
            let state = self.state();
            if state.finished {
                return Err(HandOutError::Cancelled);
            }
            if let Some(reason) = state.failed.get(&at) {
                return Err(HandOutError::Failed(reason.clone()));
            }
            state
                .coming
                .get(&at)
                .cloned()
                .ok_or_else(|| HandOutError::Failed("there is no such file here".into()))?
        };
        match watch.outcome().await {
            // Not always at the name it was to have: two names on the device may
            // be one to this computer's disk.
            Outcome::Done(done) => Ok(done.placed.at(&path).to_owned()),
            Outcome::Cancelled { .. } => Err(HandOutError::Cancelled),
            Outcome::Failed { error, .. } => Err(HandOutError::Failed(error.to_string())),
        }
    }

    /// The other program is done, or gave up: what is still on its way stops,
    /// and the files kept for it go. Again is nothing.
    pub fn finish(&self, browsers: &FileBrowsers) {
        let ids = {
            let mut state = self.state();
            if std::mem::replace(&mut state.finished, true) {
                return;
            }
            std::mem::take(&mut state.ids)
        };
        if let What::Folder(plan) = &self.what {
            browsers.discard_plan(*plan);
        }
        // The last first, so that nothing starts in between.
        for id in ids.into_iter().rev() {
            browsers.cancel_transfer(id);
        }
        let watches: Vec<_> = {
            let mut state = self.state();
            state.coming.drain().map(|(_, (_, watch))| watch).collect()
        };
        remove_once_ended(self.stage.clone(), watches);
    }
}

impl Drop for HandOut {
    fn drop(&mut self) {
        // Not finished: at the least the files do not stay.
        if !self.state().finished {
            let _ = std::fs::remove_dir_all(&self.stage);
        }
    }
}

/// Removes `stage` once the transfers `watches` no longer write there. A
/// program may still have a file of it open for a moment (Windows does not
/// remove one then), so it is tried a few times; the sweep at the next start
/// has the rest.
fn remove_once_ended(stage: PathBuf, watches: Vec<TransferWatch>) {
    let Ok(runtime) = tokio::runtime::Handle::try_current() else {
        let _ = std::fs::remove_dir_all(stage);
        return;
    };
    runtime.spawn(async move {
        for watch in watches {
            watch.outcome().await;
        }
        for wait in [0, 1, 5, 30] {
            tokio::time::sleep(Duration::from_secs(wait)).await;
            let gone = {
                let stage = stage.clone();
                tokio::task::spawn_blocking(move || remove(&stage)).await
            };
            if gone.unwrap_or(false) {
                break;
            }
        }
    });
}

fn remove(stage: &Path) -> bool {
    match std::fs::remove_dir_all(stage) {
        Ok(()) => true,
        Err(error) => error.kind() == std::io::ErrorKind::NotFound,
    }
}

/// Whether another program may be told `name`: a plain name that a file here
/// can have, with room for it.
fn offerable(name: &str) -> Result<(), BrowseError> {
    listed_name(name)?;
    local_path(Path::new(""), name)?;
    if !fits(name) {
        return Err(bad_name(&format!("{name}: {NAME_TOO_LONG}")));
    }
    Ok(())
}

fn fits(path: &str) -> bool {
    path.encode_utf16().count() <= PIECE_NAME_MAX
}

impl FileBrowsers {
    /// Where an offer's files will be; made only once they are asked for.
    fn stage(&self) -> PathBuf {
        self.scratch_base()
            .join(format!("{HAND_OUT_PREFIX}{}", uuid::Uuid::new_v4()))
    }

    /// Offers the files `files` of `folder` on the device; asks the device
    /// nothing. A name that cannot be a file on this computer is refused, as
    /// a download of it is.
    pub fn offer_files(
        &self,
        id: BrowserId,
        folder: &str,
        files: Vec<OfferedFile>,
    ) -> Result<HandOut, BrowseError> {
        self.link(id)?;
        if files.is_empty() {
            return Err(bad_name("no file was picked"));
        }
        let times = self.keep_times(id);
        let mut names = Vec::new();
        let mut pieces = Vec::new();
        for file in files {
            offerable(&file.name)?;
            pieces.push(Piece {
                path: file.name.clone(),
                folder: false,
                size: file.size,
                modified: file
                    .modified
                    .filter(|_| times)
                    .and_then(|at| SystemTime::UNIX_EPOCH.checked_add(Duration::from_secs(at))),
            });
            names.push(file.name);
        }
        Ok(HandOut {
            browser: id,
            what: What::Files {
                folder: folder.to_owned(),
                names,
            },
            pieces: pieces.into(),
            stage: self.stage(),
            state: Mutex::default(),
        })
    }

    /// What can be said of the folder `name` before it is listed: its name, if
    /// a folder on this computer can have it.
    pub fn offer_folder_name(&self, name: &str) -> Result<Piece, BrowseError> {
        offerable(name)?;
        Ok(Piece {
            path: name.to_owned(),
            folder: true,
            size: None,
            modified: None,
        })
    }

    /// Removes the files kept for other programs, whoever still wants them:
    /// for the end of the app.
    pub fn remove_handed_out(&self) {
        let stages = std::mem::take(&mut *self.stages.lock().unwrap_or_else(|e| e.into_inner()));
        for stage in stages {
            // A transfer that is just stopping may still write there.
            for _ in 0..10 {
                if remove(&stage) {
                    break;
                }
                std::thread::sleep(Duration::from_millis(50));
            }
        }
    }

    /// Offers the folder `name` of `folder` on the device with everything in
    /// it, which is listed for that; what a download of the folder leaves out
    /// is left out here too.
    pub async fn offer_folder(
        &self,
        id: BrowserId,
        folder: &str,
        name: &str,
    ) -> Result<HandOut, BrowseError> {
        let into = self.stage();
        let plan = self.plan_download_folder(id, folder, name, &into).await?;
        let contents = self
            .plan_contents(plan.id, fits, NAME_TOO_LONG)
            .ok_or_else(|| bad_name("the folder was planned too long ago"))?;
        let times = self.keep_times(id);
        let folders = contents.folders.into_iter().map(|path| Piece {
            path,
            folder: true,
            size: None,
            modified: None,
        });
        let files = contents.files.into_iter().map(|(path, size, at)| Piece {
            path,
            folder: false,
            size,
            modified: at.filter(|_| times),
        });
        Ok(HandOut {
            browser: id,
            what: What::Folder(plan.id),
            pieces: folders.chain(files).collect(),
            stage: into,
            state: Mutex::default(),
        })
    }

    /// The offer was taken: downloads all of it for [`HandOut::file`] to give.
    /// The transfers keep no part to go on from, as the other program will not
    /// ask again. Once per offer.
    pub async fn hand_out(&self, offer: &HandOut) -> Result<HandedOut, BrowseError> {
        {
            let mut state = offer.state();
            if state.finished || std::mem::replace(&mut state.begun, true) {
                return Err(bad_name("these files were handed over already"));
            }
        }
        let began = self.begin(offer).await;
        let mut state = offer.state();
        match &began {
            Err(error) => {
                for at in 0..offer.pieces.len() {
                    state.failed.insert(at, error.to_string());
                }
            }
            Ok(HandedOut::Files(added)) => {
                for (at, (added, watch)) in added.iter().enumerate() {
                    state.ids.push(added.id);
                    state
                        .coming
                        .insert(at, (added.local.clone(), watch.clone()));
                }
            }
            Ok(HandedOut::Folder(started, watches)) => {
                let at: HashMap<&str, usize> = offer
                    .pieces
                    .iter()
                    .enumerate()
                    .map(|(at, piece)| (piece.path.as_str(), at))
                    .collect();
                for (added, watch) in started.added.iter().zip(watches) {
                    state.ids.push(added.id);
                    if let Some(at) = at.get(added.name.as_str()) {
                        state
                            .coming
                            .insert(*at, (added.local.clone(), watch.clone()));
                    }
                }
                let begun: HashSet<usize> = state.coming.keys().copied().collect();
                for (at, piece) in offer.pieces.iter().enumerate() {
                    if !piece.folder && !begun.contains(&at) {
                        let said = started.failures.iter().find(|each| each.path == piece.path);
                        let reason = said.map_or("it could not be fetched", |each| &each.reason);
                        state.failed.insert(at, reason.to_owned());
                    }
                }
            }
        }
        // Finished meanwhile: nobody is waiting for these.
        if state.finished {
            let ids = std::mem::take(&mut state.ids);
            let watches = state.coming.drain().map(|(_, (_, watch))| watch).collect();
            drop(state);
            for id in ids.into_iter().rev() {
                self.cancel_transfer(id);
            }
            remove_once_ended(offer.stage.clone(), watches);
        }
        began
    }

    async fn begin(&self, offer: &HandOut) -> Result<HandedOut, BrowseError> {
        let stage = offer.stage.clone();
        tokio::task::spawn_blocking(move || make_private(&stage))
            .await
            .map_err(|error| bad_name(&error.to_string()))?
            .map_err(|error| {
                bad_name(&format!("could not make a folder for the files: {error}"))
            })?;
        {
            let mut stages = self.stages.lock().unwrap_or_else(|e| e.into_inner());
            // Those gone since need no removing. This one is there by now, so
            // that another hand-over does not take it for gone.
            stages.retain(|stage| stage.exists());
            stages.push(offer.stage.clone());
        }
        match &offer.what {
            What::Files { folder, names } => {
                let transfers = names
                    .iter()
                    .map(|name| {
                        let local = local_path(&offer.stage, name)?;
                        let remote = join_path(folder, name);
                        let download = Transfer::download(remote, local).replacing_only(false);
                        Ok((name.clone(), download))
                    })
                    .collect::<Result<Vec<_>, BrowseError>>()?;
                Ok(HandedOut::Files(self.add_keeping(
                    offer.browser,
                    transfers,
                    false,
                )?))
            }
            What::Folder(plan) => {
                let (started, watches) = self.start_folder(*plan, false).await?;
                Ok(HandedOut::Folder(started, watches))
            }
        }
    }
}
