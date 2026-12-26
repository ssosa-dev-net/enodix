//! What another program is given of a drag whose folder is never told: the
//! names first, then each file once it is whole. Its calls come on the system's
//! threads and may wait there; none comes on the app's own.

use std::future::Future;
use std::path::PathBuf;
use std::sync::{Arc, PoisonError};
use std::time::Duration;

use enodix_core::files::{BrowserId, FolderStarted, HandOut, HandOutError, HandedOut, Piece};
use tauri::ipc::Channel;
use tauri::Manager;
use tokio::sync::{watch, OnceCell};
use tokio::time::Instant;

use super::{DragNews, Dragged};
use crate::files::{forward, FileTabs, TransferUpdate};
use crate::AppHandle;

/// How long a program may keep the drop unanswered as it waits for the files,
/// listing and all: the app's windows stand still as long as it does.
pub(crate) const PATIENCE: Duration = Duration::from_secs(30);

const CANCELLED: &str = "it was cancelled";
const TOO_SLOW: &str = "the program they were dropped on stands still until it has the files, and that took too long: use Download instead";

type Offer = Option<Result<Arc<HandOut>, String>>;

/// How far the drag is.
#[derive(Clone, Copy, Default)]
struct Stage {
    /// The button was let go: until then nothing is fetched, whoever asks.
    dropped: bool,
    /// Until when the drop may stay unanswered; none once it is answered.
    until: Option<Instant>,
    finished: bool,
}

pub(crate) struct Handing {
    app: AppHandle,
    /// What was picked, for as long as a folder is still being listed.
    top: Arc<[Piece]>,
    folder: Option<String>,
    offer: watch::Receiver<Offer>,
    stage: watch::Sender<Stage>,
    begun: OnceCell<()>,
    on_news: Channel<DragNews>,
    on_update: Channel<TransferUpdate>,
}

impl Handing {
    /// Offers `what`; a folder is listed meanwhile, as the drag goes on.
    pub(crate) fn new(
        app: AppHandle,
        id: BrowserId,
        folder: String,
        what: Dragged,
        on_news: Channel<DragNews>,
        on_update: Channel<TransferUpdate>,
    ) -> Result<Arc<Self>, String> {
        let (offered, offer) = watch::channel(None);
        let (top, name) = match what {
            Dragged::Files { files } => {
                let tabs = app.state::<FileTabs>();
                let made = tabs
                    .browsers
                    .offer_files(id, &folder, files)
                    .map_err(|error| error.to_string())?;
                let top = made.pieces().clone();
                offered.send_replace(Some(Ok(Arc::new(made))));
                (top, None)
            }
            Dragged::Folder { name } => {
                let top = app
                    .state::<FileTabs>()
                    .browsers
                    .offer_folder_name(&name)
                    .map_err(|error| error.to_string())?;
                let (app, wanted) = (app.clone(), name.clone());
                tauri::async_runtime::spawn(async move {
                    let tabs = app.state::<FileTabs>();
                    let made = tokio::select! {
                        made = tabs.browsers.offer_folder(id, &folder, &wanted) => made,
                        // Given up before it was listed.
                        () = offered.closed() => return,
                    };
                    let made = made.map(Arc::new).map_err(|error| error.to_string());
                    offered.send_replace(Some(made));
                });
                (Arc::from([top]), Some(name))
            }
        };
        let made = Arc::new(Self {
            app,
            top,
            folder: name,
            offer,
            stage: watch::Sender::default(),
            begun: OnceCell::new(),
            on_news,
            on_update,
        });
        if made.folder.is_some() {
            let tabs = made.app.state::<FileTabs>();
            let mut handing = tabs.handing.lock().unwrap_or_else(PoisonError::into_inner);
            handing.retain(|_, each| each.strong_count() > 0);
            handing.insert(id, Arc::downgrade(&made));
        }
        Ok(made)
    }

    /// The button was let go over something, which has `patience` to answer.
    pub(crate) fn dropped(&self, patience: Duration) {
        self.stage.send_modify(|stage| {
            stage.dropped = true;
            stage.until = Some(Instant::now() + patience);
        });
    }

    /// The drop was answered: whoever still waits holds nobody up.
    pub(crate) fn answered(&self) {
        self.stage.send_modify(|stage| stage.until = None);
    }

    fn at(&self) -> Stage {
        *self.stage.borrow()
    }

    /// What there is to have. As the pointer passes over a program, only what
    /// was picked, at once: a folder's listing may take long, and its window
    /// would stand still. Once dropped, everything.
    pub(crate) fn pieces(&self) -> Result<Arc<[Piece]>, HandOutError> {
        if !self.at().dropped {
            return Ok(match &*self.offer.borrow() {
                Some(Ok(offer)) => offer.pieces().clone(),
                _ => self.top.clone(),
            });
        }
        self.wait(async {
            let offer = self.offered().await?;
            // No file of it will be asked for, so it is done as it is told.
            if !self.begun.initialized() && offer.pieces().iter().all(|piece| piece.folder) {
                self.begun.get_or_init(|| self.begin(&offer)).await;
            }
            Ok(offer.pieces().clone())
        })
    }

    fn failed(&self, reason: &str) {
        let _ = self.on_news.send(DragNews::Failed {
            reason: reason.to_owned(),
        });
    }

    /// What `waiting` comes to; all of it stops once the drop stays unanswered
    /// for too long.
    fn wait<T>(
        &self,
        waiting: impl Future<Output = Result<T, HandOutError>>,
    ) -> Result<T, HandOutError> {
        let had = tauri::async_runtime::block_on(async {
            let mut stage = self.stage.subscribe();
            tokio::pin!(waiting);
            loop {
                let until = stage.borrow_and_update().until;
                let too_long = async {
                    match until {
                        Some(until) => tokio::time::sleep_until(until).await,
                        None => std::future::pending().await,
                    }
                };
                tokio::select! {
                    // What is here already is given, however late.
                    biased;
                    had = &mut waiting => return Some(had),
                    () = too_long => return None,
                    _ = stage.changed() => {}
                }
            }
        });
        had.unwrap_or_else(|| {
            self.failed(TOO_SLOW);
            self.finish();
            Err(HandOutError::Failed(TOO_SLOW.into()))
        })
    }

    /// The offer, once a folder is listed; none once finished.
    async fn offered(&self) -> Result<Arc<HandOut>, HandOutError> {
        let (mut offer, mut stage) = (self.offer.clone(), self.stage.subscribe());
        let made = tokio::select! {
            biased;
            _ = stage.wait_for(|stage| stage.finished) => return Err(HandOutError::Cancelled),
            made = offer.wait_for(Option::is_some) => match made.as_deref() {
                Ok(Some(made)) => made.clone(),
                _ => return Err(HandOutError::Cancelled),
            },
        };
        made.map_err(|reason| {
            self.failed(&reason);
            HandOutError::Failed(reason)
        })
    }

    /// Waits until piece `at` is here whole; the first call starts fetching
    /// them all. Refused before the drop, and once finished.
    pub(crate) fn file(&self, at: usize) -> Result<PathBuf, HandOutError> {
        if !self.at().dropped {
            return Err(HandOutError::Cancelled);
        }
        self.wait(async {
            let offer = self.offered().await?;
            self.begun.get_or_init(|| self.begin(&offer)).await;
            offer.file(at).await
        })
    }

    async fn begin(&self, offer: &HandOut) {
        let tabs = self.app.state::<FileTabs>();
        let news = match tabs.browsers.hand_out(offer).await {
            Err(error) => DragNews::Failed {
                reason: error.to_string(),
            },
            Ok(HandedOut::Files(added)) => DragNews::Files {
                added: forward(added, self.on_update.clone()),
            },
            Ok(HandedOut::Folder(started, watches)) => {
                let added = started.added.iter().cloned().zip(watches).collect();
                DragNews::Folder {
                    name: self.folder.clone().unwrap_or_default(),
                    started: FolderStarted {
                        added: forward(added, self.on_update.clone()),
                        ..started
                    },
                }
            }
        };
        let _ = self.on_news.send(news);
    }

    /// The user's own word, for a folder with no run to cancel yet.
    pub(crate) fn cancel(&self) {
        if !self.at().finished && !self.begun.initialized() {
            self.failed(CANCELLED);
        }
        self.finish();
    }

    /// The other program has what it wanted, or gave up. What is still on its
    /// way stops, and the files kept for it go.
    pub(crate) fn finish(&self) {
        let mut was = Stage::default();
        self.stage.send_modify(|stage| {
            was = *stage;
            stage.finished = true;
        });
        if was.finished {
            return;
        }
        if was.dropped && !self.begun.initialized() {
            let _ = self.on_news.send(DragNews::Unused);
        }
        // The core removes the files on the runtime.
        let runtime = tauri::async_runtime::handle();
        let _entered = runtime.inner().enter();
        if let Some(Ok(offer)) = &*self.offer.borrow() {
            offer.finish(&self.app.state::<FileTabs>().browsers);
        }
    }
}

impl Drop for Handing {
    fn drop(&mut self) {
        self.finish();
    }
}
