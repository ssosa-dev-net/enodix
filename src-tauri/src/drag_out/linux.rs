//! The drag on Linux: a GTK drag whose files are not on this computer yet, so
//! that the usual list of paths cannot be offered. Two older agreements let the
//! file manager say where they were dropped, and only then is anything fetched:
//!
//! - the direct save protocol of X11 (XDS, `XdndDirectSave0`): Thunar and the
//!   Xfce desktop, Nemo, Caja and PCManFM. The other side writes the path it
//!   would give the file on a property of the drag's window; its folder is all
//!   that is taken from it;
//! - the one KDE's Ark uses for the files of an archive: Dolphin and the Plasma
//!   desktop, on Wayland too. The drag carries a D-Bus address, on which the
//!   other side calls `extractSelectedFilesTo` with the folder.
//!
//! GNOME's Files has neither.

use std::cell::{Cell, RefCell};
use std::path::{Path, PathBuf};
use std::rc::Rc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use std::time::Duration;

use gtk::gdk;
use gtk::glib;
use gtk::prelude::*;
use tokio::sync::{mpsc, oneshot, OnceCell};

use super::{DragEnd, Dragged};
use crate::WebviewWindow;

const DIRECT_SAVE: &str = "XdndDirectSave0";
const ARK_SERVICE: &str = "application/x-kde-ark-dndextract-service";
const ARK_PATH: &str = "application/x-kde-ark-dndextract-path";

/// How long the other side has to say the folder over D-Bus once it took the
/// drop: it does so as it handles the drop, but after it said that it has it.
const FOLDER_WAIT: Duration = Duration::from_secs(10);

/// What a target of the drag stands for, as GTK hands it back.
#[derive(Clone, Copy, PartialEq, Eq)]
#[repr(u32)]
enum Asked {
    DirectSave = 1,
    ArkService,
    ArkPath,
}

/// The D-Bus side of one drag: an object of its own, which hears of no folder
/// before the program the drag is over has asked where to say it. (Any program
/// of the user's could find the object on the bus meanwhile.)
struct Address {
    bus: &'static zbus::Connection,
    told: Told,
    folder: mpsc::Receiver<String>,
}

/// What the other side is told of it.
#[derive(Clone)]
struct Told {
    service: String,
    path: String,
    /// It was.
    asked: Arc<AtomicBool>,
}

struct Extract {
    asked: Arc<AtomicBool>,
    folder: mpsc::Sender<String>,
}

#[zbus::interface(name = "org.kde.ark.DndExtract")]
impl Extract {
    #[zbus(name = "extractSelectedFilesTo")]
    fn extract_selected_files_to(&self, path: String) {
        // The first word counts.
        if self.asked.load(Ordering::Acquire) {
            let _ = self.folder.try_send(path);
        }
    }
}

impl Address {
    /// None without a session bus: the drag then goes without this way.
    async fn new() -> Option<Self> {
        // One connection for the app, made with the first drag.
        static BUS: OnceCell<Option<zbus::Connection>> = OnceCell::const_new();
        let bus = BUS
            .get_or_init(|| async {
                // The button is down meanwhile.
                tokio::time::timeout(Duration::from_secs(1), zbus::Connection::session())
                    .await
                    .ok()?
                    .ok()
            })
            .await
            .as_ref()?;
        let told = Told {
            service: bus.unique_name()?.to_string(),
            path: format!("/DragOut/{}", uuid::Uuid::new_v4().simple()),
            asked: Arc::default(),
        };
        let (said, folder) = mpsc::channel(1);
        let object = Extract {
            asked: told.asked.clone(),
            folder: said,
        };
        bus.object_server()
            .at(told.path.as_str(), object)
            .await
            .ok()?;
        Some(Self { bus, told, folder })
    }

    async fn close(self) {
        let server = self.bus.object_server();
        let _ = server.remove::<Extract, _>(self.told.path.as_str()).await;
    }
}

/// How GTK's part of the drag ended.
enum Dropped {
    Nowhere,
    /// Where the other side says the file goes, as a URI.
    Saved(String),
    /// It asked for the D-Bus address: the folder comes there.
    OnTheBus,
}

pub(super) async fn drag(window: &WebviewWindow, what: Dragged) -> Result<DragEnd, String> {
    let mut address = Address::new().await;
    let end = dragged(window, what, address.as_mut()).await;
    if let Some(address) = address {
        address.close().await;
    }
    Ok(end)
}

async fn dragged(window: &WebviewWindow, what: Dragged, address: Option<&mut Address>) -> DragEnd {
    let told = address.as_ref().map(|address| address.told.clone());
    let (ended, end) = oneshot::channel();
    let begun = window.with_webview(move |platform| {
        begin(platform.inner().upcast(), &what, told, ended);
    });
    let ended = match begun {
        Ok(()) => end.await.unwrap_or(Dropped::Nowhere),
        Err(_) => Dropped::Nowhere,
    };
    let folder = match (ended, address) {
        (Dropped::Saved(uri), _) => folder_of_file(&uri),
        (Dropped::OnTheBus, Some(address)) => {
            match tokio::time::timeout(FOLDER_WAIT, address.folder.recv()).await {
                Ok(Some(said)) => folder_said(&said),
                _ => return DragEnd::Nowhere,
            }
        }
        _ => return DragEnd::Nowhere,
    };
    let folder = match folder {
        // A look at the disk, which may be a slow share.
        Some(folder) => tokio::task::spawn_blocking(move || folder.is_dir().then_some(folder))
            .await
            .unwrap_or(None),
        None => None,
    };
    folder.map_or(DragEnd::Elsewhere, |folder| DragEnd::Into { folder })
}

/// The folder of the file `uri`, where the other side would save it; none
/// where that is no path of this computer.
fn folder_of_file(uri: &str) -> Option<PathBuf> {
    local_path(uri)?.parent().map(Path::to_owned)
}

/// The folder KDE named, a path or a URI.
fn folder_said(said: &str) -> Option<PathBuf> {
    if said.starts_with('/') {
        return Some(PathBuf::from(said));
    }
    local_path(said)
}

fn local_path(uri: &str) -> Option<PathBuf> {
    let (path, host) = glib::filename_from_uri(uri).ok()?;
    let here = host.is_none_or(|host| {
        host.is_empty() || host == "localhost" || glib::host_name().as_str() == host.as_str()
    });
    (here && path.is_absolute()).then_some(path)
}

fn pointer() -> Option<gdk::Device> {
    gdk::Display::default()?.default_seat()?.pointer()
}

/// Whether the left button is down: one let go while the drag was got ready
/// would leave it hanging on the pointer.
fn pulled(page: &gtk::Widget, pointer: &gdk::Device) -> bool {
    page.window().is_some_and(|window| {
        let (_, _, _, held) = window.device_position(pointer);
        held.contains(gdk::ModifierType::BUTTON1_MASK)
    })
}

/// Gives `page` the button's release, which the drag took: without it WebKit
/// takes the next press for a second button, and the first press after each
/// drag would be lost. It is let go outside the page, so nothing is clicked.
fn release(page: &gtk::Widget) {
    use glib::translate::{ToGlibPtr, ToGlibPtrMut};
    let Some(window) = page.window() else { return };
    let mut event = gdk::Event::new(gdk::EventType::ButtonRelease);
    event.set_device(pointer().as_ref());
    // SAFETY: an event of this type is a `GdkEventButton`; it is new and ours
    // alone, and frees the reference to the window it gets.
    unsafe {
        let event: *mut gdk::ffi::GdkEvent = event.to_glib_none_mut().0;
        let button = &mut *event.cast::<gdk::ffi::GdkEventButton>();
        button.window = window.to_glib_full();
        button.x = -1.0;
        button.y = -1.0;
        button.state = gdk::ffi::GDK_BUTTON1_MASK;
        button.button = 1;
    }
    page.event(&event);
}

/// On GTK's thread: starts the drag, which says how it went on `ended`.
fn begin(
    page: gtk::Widget,
    what: &Dragged,
    address: Option<Told>,
    ended: oneshot::Sender<Dropped>,
) {
    if !pointer().is_some_and(|pointer| pulled(&page, &pointer)) {
        return;
    }
    let (name, icon) = match what {
        Dragged::Files { files } => (
            files.first().map(|file| file.name.as_str()),
            "text-x-generic",
        ),
        Dragged::Folder { name } => (Some(name.as_str()), "folder"),
    };
    // A widget of its own, as the page's has WebKit's drag handlers.
    let source = gtk::Invisible::new();
    source.show();
    let targets = gtk::TargetList::new(&[]);
    if address.is_some() {
        for (name, asked) in [(ARK_SERVICE, Asked::ArkService), (ARK_PATH, Asked::ArkPath)] {
            targets.add(&gdk::Atom::intern(name), 0, asked as u32);
        }
    }
    if !gdk::Display::default().is_some_and(|display| display.type_().name().contains("Wayland")) {
        targets.add(&gdk::Atom::intern(DIRECT_SAVE), 0, Asked::DirectSave as u32);
    }

    let result = Rc::new(RefCell::new(Dropped::Nowhere));
    source.connect_drag_data_get({
        let result = result.clone();
        move |_, context, selection, info, _| {
            let answer = |bytes: &[u8]| selection.set(&selection.target(), 8, bytes);
            if info == Asked::DirectSave as u32 {
                match saved_as(context) {
                    Some(uri) => {
                        *result.borrow_mut() = Dropped::Saved(uri);
                        // "Success": it is ours to save from here on.
                        answer(b"S");
                    }
                    None => answer(b"E"),
                }
            } else if info == Asked::ArkService as u32 {
                *result.borrow_mut() = Dropped::OnTheBus;
                let Some(told) = &address else { return };
                told.asked.store(true, Ordering::Release);
                answer(told.service.as_bytes());
            } else if info == Asked::ArkPath as u32 {
                let Some(told) = &address else { return };
                answer(told.path.as_bytes());
            }
        }
    });
    let failed = Rc::new(Cell::new(false));
    source.connect_drag_failed({
        let failed = failed.clone();
        move |_, _, _| {
            failed.set(true);
            glib::Propagation::Stop
        }
    });
    let ended = RefCell::new(Some(ended));
    source.connect_drag_end(move |source, _| {
        let how = result.replace(Dropped::Nowhere);
        // A drag given up may have been looked into on its way.
        let how = match (failed.get(), how) {
            (true, Dropped::OnTheBus) => Dropped::Nowhere,
            (_, how) => how,
        };
        if let Some(ended) = ended.borrow_mut().take() {
            let _ = ended.send(how);
        }
        // A drag the other side called over before the button was let go would
        // keep the pointer for good: PCManFM's side pane does that to every
        // drag of this kind that passes over it.
        if let Some(seat) = gdk::Display::default().and_then(|display| display.default_seat()) {
            seat.ungrab();
        }
        release(&page);
        let source = source.clone();
        // Not from inside its own signal.
        glib::idle_add_local_once(move || unsafe { source.destroy() });
    });
    let Some(context) =
        source.drag_begin_with_coordinates(&targets, gdk::DragAction::COPY, 1, None, -1, -1)
    else {
        // Another program holds the pointer. The source has the sender, and
        // stays until it is told to go.
        unsafe { source.destroy() };
        return;
    };
    context.drag_set_icon_name(icon, 0, 0);
    let name = name.filter(|name| !name.contains('/')).unwrap_or("files");
    gdk::property_change(
        &context.source_window(),
        &gdk::Atom::intern(DIRECT_SAVE),
        &gdk::Atom::intern("text/plain"),
        8,
        gdk::PropMode::Replace,
        gdk::ChangeData::UChars(name.as_bytes()),
    );
}

/// The URI the other side wrote on the drag's window, once it was dropped.
fn saved_as(context: &gdk::DragContext) -> Option<String> {
    use glib::translate::ToGlibPtr;
    let window = context.source_window();
    let property = gdk::Atom::intern(DIRECT_SAVE);
    let kind = gdk::Atom::intern("text/plain");
    let mut length = 0;
    let mut data: *mut u8 = std::ptr::null_mut();
    // SAFETY: GDK's own call, with places for what it gives; the data is ours
    // to free, and is read only as long as GDK says it is.
    let bytes = unsafe {
        let found = gdk::ffi::gdk_property_get(
            window.to_glib_none().0,
            property.to_glib_none().0,
            kind.to_glib_none().0,
            0,
            8192,
            glib::ffi::GFALSE,
            std::ptr::null_mut(),
            std::ptr::null_mut(),
            &mut length,
            &mut data,
        );
        if found == glib::ffi::GFALSE || data.is_null() {
            return None;
        }
        let bytes = std::slice::from_raw_parts(data, usize::try_from(length).unwrap_or(0)).to_vec();
        glib::ffi::g_free(data.cast());
        bytes
    };
    let text = String::from_utf8(bytes).ok()?;
    let uri = text.trim_end_matches(['\0', '\r', '\n']);
    // Still the bare name: the other side wrote nothing.
    uri.contains(":/").then(|| uri.to_owned())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_folder_is_taken_from_what_the_file_manager_says() {
        let saved = |uri| folder_of_file(uri).map(|path| path.display().to_string());
        assert_eq!(
            saved("file:///home/me/My%20files/a.cfg").as_deref(),
            Some("/home/me/My files")
        );
        let named = format!("file://{}/tmp/a.cfg", glib::host_name());
        assert_eq!(saved(&named).as_deref(), Some("/tmp"));
        assert_eq!(saved("file://another-computer/tmp/a.cfg"), None);
        assert_eq!(saved("smb://server/share/a.cfg"), None);
        assert_eq!(saved("trash:///a.cfg"), None);
        assert_eq!(folder_said("/home/me"), Some(PathBuf::from("/home/me")));
        assert_eq!(folder_said("file:///tmp"), Some(PathBuf::from("/tmp")));
        assert_eq!(folder_said("sftp://host/tmp"), None);
        assert_eq!(folder_said("tmp"), None);
    }
}
