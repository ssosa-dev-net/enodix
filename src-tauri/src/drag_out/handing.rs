//! What another program is given of a drag whose folder is never told: the
//! names first, then each file once it is whole. Its calls come on the system's
//! threads and may wait there; none comes on the app's own.

use std::future::Future;
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, OnceLock};
use std::time::Duration;

use enodix_core::files::{BrowserId, FolderStarted, HandOut, HandOutError, HandedOut, Piece};
use tauri::ipc::Channel;
use tauri::Manager;
use tokio::sync::{watch, OnceCell};
use tokio::time::Instant;

use super::{DragNews, Dragged};
use crate::files::{forward, FileTabs, TransferUpdate};
use crate::AppHandle;

/// How long a program may wait for the files, listing and all, when it does
/// nothing else meanwhile: the app's windows stand still as long as it does.
#[cfg_attr(not(windows), allow(dead_code))]
pub(crate) const PATIENCE: Duration = Duration::from_secs(30);

const TOO_SLOW: &str = "the program they were dropped on stands still until it has the files, and that took too long: use Download instead";

type Offer = Option<Result<Arc<HandOut>, String>>;

pub(crate) struct Handing {
    app: AppHandle,
    /// What was picked, for as long as a folder is still being listed.
    top: Arc<[Piece]>,
    folder: Option<String>,
    offer: watch::Receiver<Offer>,
    /// The button was let go: until then nothing is fetched, whoever asks.
    dropped: AtomicBool,
    finished: AtomicBool,
    begun: OnceCell<()>,
    /// When a program that stands still first waited.
    waited: OnceLock<Instant>,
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
        Ok(Arc::new(Self {
            app,
            top,
            folder: name,
            offer,
            dropped: AtomicBool::new(false),
            finished: AtomicBool::new(false),
            begun: OnceCell::new(),
            waited: OnceLock::new(),
            on_news,
            on_update,
        }))
    }

    /// The button was let go over something.
    pub(crate) fn dropped(&self) {
        self.dropped.store(true, Ordering::Release);
    }

    fn is_dropped(&self) -> bool {
        self.dropped.load(Ordering::Acquire)
    }

    /// What there is to have. As the pointer passes over a program, only what
    /// was picked, at once: a folder's listing may take long, and its window
    /// would stand still. Once dropped, everything. `patience` is for a program
    /// that stands still as it waits ([`PATIENCE`]).
    pub(crate) fn pieces(&self, patience: Option<Duration>) -> Result<Arc<[Piece]>, String> {
        if !self.is_dropped() {
            return Ok(match &*self.offer.borrow() {
                Some(Ok(offer)) => offer.pieces().clone(),
                _ => self.top.clone(),
            });
        }
        tauri::async_runtime::block_on(async {
            let offered = self.within(patience, self.offered()).await;
            let offer = offered.unwrap_or_else(|| Err(TOO_SLOW.into()));
            let offer = offer.inspect_err(|reason| self.failed(reason))?;
            Ok(offer.pieces().clone())
        })
    }

    fn failed(&self, reason: &str) {
        let _ = self.on_news.send(DragNews::Failed {
            reason: reason.to_owned(),
        });
    }

    /// What `waiting` comes to; none once `patience`, counted from the first
    /// wait, is over.
    async fn within<T>(
        &self,
        patience: Option<Duration>,
        waiting: impl Future<Output = T>,
    ) -> Option<T> {
        match patience {
            None => Some(waiting.await),
            Some(patience) => {
                let until = *self.waited.get_or_init(Instant::now) + patience;
                tokio::time::timeout_at(until, waiting).await.ok()
            }
        }
    }

    async fn offered(&self) -> Result<Arc<HandOut>, String> {
        let mut offer = self.offer.clone();
        let made = offer.wait_for(Option::is_some).await;
        match made.as_deref() {
            Ok(Some(made)) => made.clone(),
            _ => Err("the drag was given up".into()),
        }
    }

    /// Waits until piece `at` is here whole; the first call starts fetching
    /// them all. Refused before the drop, and once finished. When `patience`
    /// is over, all of it stops.
    pub(crate) fn file(
        &self,
        at: usize,
        patience: Option<Duration>,
    ) -> Result<PathBuf, HandOutError> {
        if !self.is_dropped() || self.finished.load(Ordering::Acquire) {
            return Err(HandOutError::Cancelled);
        }
        let had = tauri::async_runtime::block_on(self.within(patience, async {
            let offer = self.offered().await.map_err(HandOutError::Failed)?;
            // Finished while the folder was still being listed.
            if self.finished.load(Ordering::Acquire) {
                return Err(HandOutError::Cancelled);
            }
            self.begun.get_or_init(|| self.begin(&offer)).await;
            offer.file(at).await
        }));
        had.unwrap_or_else(|| {
            self.failed(TOO_SLOW);
            self.finish();
            Err(HandOutError::Failed(TOO_SLOW.into()))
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

    /// The other program has what it wanted, or gave up. What is still on its
    /// way stops, and the files kept for it go.
    pub(crate) fn finish(&self) {
        if self.finished.swap(true, Ordering::AcqRel) {
            return;
        }
        if self.is_dropped() && !self.begun.initialized() {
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
