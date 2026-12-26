//! The drag on Windows: OLE's, with files that exist only once they are asked
//! for ("virtual files", as a mail program offers its attachments). Explorer and
//! other programs read their names from `FileGroupDescriptorW` and then each
//! one's bytes from `FileContents`; the folder they put them in is never told.
//!
//! **Where the calls arrive.** The other program's calls come to the apartment
//! the data object was made in, and wait there for a device. So it is made in
//! the multithreaded apartment ([`share`]), where each call has a thread of
//! COM's own, and the app's thread, which runs the drag, only has a proxy:
//! made there, every wait for a file would stop the app's windows. For the same
//! reason the objects here are not agile (`Agile = false`): an agile one is
//! handed on by whichever thread has it, the app's here.
//!
//! **A file in part.** `FileContents` is answered once the file is whole; a
//! failed or cancelled transfer gives an error instead, before the other program
//! has made anything.

use std::fs::File;
use std::io::{Read, Seek, SeekFrom};
use std::mem::ManuallyDrop;
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, MutexGuard, OnceLock};
use std::time::SystemTime;

use enodix_core::files::{HandOutError, Piece};
use tokio::sync::oneshot;
use windows::core::{implement, Interface, Ref, Result, BOOL, HRESULT, PCWSTR};
use windows::Win32::Foundation::{
    GlobalFree, DATA_S_SAMEFORMATETC, DRAGDROP_S_CANCEL, DRAGDROP_S_DROP,
    DRAGDROP_S_USEDEFAULTCURSORS, DV_E_DVASPECT, DV_E_FORMATETC, DV_E_LINDEX, DV_E_TYMED,
    ERROR_CANCELLED, ERROR_READ_FAULT, E_INVALIDARG, E_NOTIMPL, E_POINTER, FILETIME,
    OLE_E_ADVISENOTSUPPORTED, STG_E_ACCESSDENIED, STG_E_INVALIDFUNCTION, STG_E_READFAULT, S_FALSE,
    S_OK,
};
use windows::Win32::Storage::FileSystem::{FILE_ATTRIBUTE_DIRECTORY, FILE_ATTRIBUTE_NORMAL};
use windows::Win32::System::Com::Marshal::CoMarshalInterThreadInterfaceInStream;
use windows::Win32::System::Com::StructuredStorage::CoGetInterfaceAndReleaseStream;
use windows::Win32::System::Com::{
    CoIncrementMTAUsage, IAdviseSink, IBindCtx, IDataObject, IDataObject_Impl, IEnumFORMATETC,
    IEnumSTATDATA, ISequentialStream_Impl, IStream, IStream_Impl, DATADIR_GET, DVASPECT_CONTENT,
    FORMATETC, LOCKTYPE, STATFLAG, STATSTG, STGC, STGMEDIUM, STGMEDIUM_0, STGTY_STREAM,
    STREAM_SEEK, STREAM_SEEK_CUR, STREAM_SEEK_END, STREAM_SEEK_SET, TYMED_HGLOBAL, TYMED_ISTREAM,
};
use windows::Win32::System::DataExchange::RegisterClipboardFormatW;
use windows::Win32::System::Memory::{GlobalAlloc, GlobalLock, GlobalUnlock, GMEM_MOVEABLE};
use windows::Win32::System::Ole::{
    DoDragDrop, IDropSource, IDropSource_Impl, DROPEFFECT, DROPEFFECT_COPY, DROPEFFECT_NONE,
};
use windows::Win32::System::SystemServices::{MK_LBUTTON, MK_RBUTTON, MODIFIERKEYS_FLAGS};
use windows::Win32::UI::Input::KeyboardAndMouse::{
    GetAsyncKeyState, VK_ESCAPE, VK_LBUTTON, VK_RBUTTON,
};
use windows::Win32::UI::Shell::{
    IDataObjectAsyncCapability, IDataObjectAsyncCapability_Impl, SHCreateStdEnumFmtEtc,
    CFSTR_FILECONTENTS, CFSTR_FILEDESCRIPTORW, CFSTR_PREFERREDDROPEFFECT, FD_ATTRIBUTES,
    FD_FILESIZE, FD_PROGRESSUI, FD_UNICODE, FD_WRITESTIME, FILEDESCRIPTORW,
};
use windows::Win32::UI::WindowsAndMessaging::{GetSystemMetrics, SM_SWAPBUTTON};

use super::handing::{Handing, PATIENCE};
use super::DragEnd;
use crate::WebviewWindow;

/// Runs the drag of `handing`'s files, on the app's thread as OLE wants it.
pub(super) async fn drag(
    window: &WebviewWindow,
    handing: Arc<Handing>,
) -> std::result::Result<DragEnd, String> {
    let shared = {
        let handing = handing.clone();
        tokio::task::spawn_blocking(move || share(handing))
            .await
            .map_err(|error| error.to_string())?
            .map_err(|error| error.message())?
    };
    let (ended, end) = oneshot::channel();
    window
        .run_on_main_thread(move || {
            let _ = ended.send(run(shared, &handing));
        })
        .map_err(|error| error.to_string())?;
    end.await
        .map_err(|_| String::from("the drag did not start"))?
        .map_err(|error| error.message())
}

/// A data object on its way to another thread.
pub(crate) struct Shared(IStream);

// SAFETY: the stream `CoMarshalInterThreadInterfaceInStream` gives is made to be
// carried to one other thread, and is used there only.
unsafe impl Send for Shared {}

impl Shared {
    /// The object, as this thread's apartment sees it.
    pub(crate) fn here(self) -> Result<IDataObject> {
        // The call releases the stream itself.
        let stream = ManuallyDrop::new(self.0);
        unsafe { CoGetInterfaceAndReleaseStream(&*stream) }
    }
}

/// Makes the data object of `handing` in the multithreaded apartment.
pub(crate) fn share(handing: Arc<Handing>) -> Result<Shared> {
    // The apartment is there from the first drag until the app ends, as Explorer
    // may go on copying long after the drag.
    static APARTMENT: OnceLock<Result<()>> = OnceLock::new();
    APARTMENT
        .get_or_init(|| unsafe { CoIncrementMTAUsage() }.map(|_| ()))
        .clone()?;
    // A thread nobody has put in another apartment is in that one.
    std::thread::spawn(move || {
        let object: IDataObject = Files {
            handing,
            operating: AtomicBool::new(false),
        }
        .into();
        unsafe { CoMarshalInterThreadInterfaceInStream(&IDataObject::IID, &object) }.map(Shared)
    })
    .join()
    .unwrap_or_else(|_| Err(E_POINTER.into()))
}

fn run(shared: Shared, handing: &Arc<Handing>) -> Result<DragEnd> {
    let object = shared.here()?;
    // Let go while this was got ready: a drag begun now would hang on the
    // pointer until the next click.
    let button = match unsafe { GetSystemMetrics(SM_SWAPBUTTON) } {
        0 => VK_LBUTTON,
        _ => VK_RBUTTON,
    };
    if unsafe { GetAsyncKeyState(i32::from(button.0)) } >= 0 {
        handing.finish();
        return Ok(DragEnd::Nowhere);
    }
    escaped();
    // This thread, the app's, stands still until the drop is answered.
    let source: IDropSource = Source(handing.clone()).into();
    let mut effect = DROPEFFECT_NONE;
    let ended = unsafe { DoDragDrop(&object, &source, DROPEFFECT_COPY, &mut effect) };
    handing.answered();
    // A program that copies on a thread of its own may say nothing of the
    // effect, only that it has begun.
    let working = || {
        object
            .cast::<IDataObjectAsyncCapability>()
            .and_then(|object| unsafe { object.InOperation() })
            .is_ok_and(BOOL::as_bool)
    };
    if ended == DRAGDROP_S_DROP && (effect != DROPEFFECT_NONE || working()) {
        // The object lives until the other program lets go of it.
        return Ok(DragEnd::Handed);
    }
    handing.finish();
    ended.ok()?;
    Ok(DragEnd::Nowhere)
}

/// Whether Escape was pressed since the last call. OLE only sees keys that come
/// to this thread, and the page, which has them, is another process.
fn escaped() -> bool {
    unsafe { GetAsyncKeyState(i32::from(VK_ESCAPE.0)) != 0 }
}

/// Tells OLE when the drag ends: the button let go is the drop, Escape or the
/// other button gives up.
#[implement(IDropSource)]
struct Source(Arc<Handing>);

impl IDropSource_Impl for Source_Impl {
    fn QueryContinueDrag(&self, escape: BOOL, keys: MODIFIERKEYS_FLAGS) -> HRESULT {
        if escape.as_bool() || escaped() || keys.contains(MK_RBUTTON) {
            DRAGDROP_S_CANCEL
        } else if keys.contains(MK_LBUTTON) {
            S_OK
        } else {
            self.0.dropped(PATIENCE);
            DRAGDROP_S_DROP
        }
    }

    fn GiveFeedback(&self, _effect: DROPEFFECT) -> HRESULT {
        DRAGDROP_S_USEDEFAULTCURSORS
    }
}

fn format(name: PCWSTR) -> u16 {
    // Registered formats are 0xC000 to 0xFFFF.
    unsafe { RegisterClipboardFormatW(name) as u16 }
}

struct Formats {
    names: u16,
    contents: u16,
    effect: u16,
}

fn formats() -> &'static Formats {
    static FORMATS: OnceLock<Formats> = OnceLock::new();
    FORMATS.get_or_init(|| Formats {
        names: format(CFSTR_FILEDESCRIPTORW),
        contents: format(CFSTR_FILECONTENTS),
        effect: format(CFSTR_PREFERREDDROPEFFECT),
    })
}

/// The files, to the other program.
#[implement(IDataObject, IDataObjectAsyncCapability, Agile = false)]
struct Files {
    handing: Arc<Handing>,
    /// The other program copies on a thread of its own.
    operating: AtomicBool,
}

impl Drop for Files {
    fn drop(&mut self) {
        self.handing.finish();
    }
}

/// What is wrong with a request for `asked`, if anything.
fn refusal(asked: &FORMATETC) -> Option<HRESULT> {
    let formats = formats();
    let tymed = if asked.cfFormat == formats.contents {
        TYMED_ISTREAM.0
    } else if [formats.names, formats.effect].contains(&asked.cfFormat) {
        TYMED_HGLOBAL.0
    } else {
        return Some(DV_E_FORMATETC);
    };
    if asked.dwAspect != DVASPECT_CONTENT.0 {
        return Some(DV_E_DVASPECT);
    }
    (asked.tymed & tymed as u32 == 0).then_some(DV_E_TYMED)
}

/// What the other program is told of a file it does not get.
fn refused(error: HandOutError) -> HRESULT {
    match error {
        // Explorer stops without a word: the user knows.
        HandOutError::Cancelled => ERROR_CANCELLED.to_hresult(),
        HandOutError::Failed(_) => ERROR_READ_FAULT.to_hresult(),
    }
}

impl IDataObject_Impl for Files_Impl {
    fn GetData(&self, asked: *const FORMATETC) -> Result<STGMEDIUM> {
        let asked = unsafe { asked.as_ref() }.ok_or(E_POINTER)?;
        if let Some(refused) = refusal(asked) {
            return Err(refused.into());
        }
        let formats = formats();
        if asked.cfFormat == formats.effect {
            return memory(&DROPEFFECT_COPY.0.to_ne_bytes());
        }
        let pieces = self.handing.pieces().map_err(refused)?;
        if asked.cfFormat == formats.names {
            return memory(&descriptors(&pieces));
        }
        let at = match usize::try_from(asked.lindex) {
            Ok(at) if pieces.get(at).is_some_and(|piece| !piece.folder) => at,
            // A program that knows of one file may not say which.
            Err(_) if pieces.len() == 1 && !pieces[0].folder => 0,
            _ => return Err(DV_E_LINDEX.into()),
        };
        let path = self.handing.file(at).map_err(refused)?;
        let stream: IStream = Contents::open(path)
            .map_err(|_| ERROR_READ_FAULT.to_hresult())?
            .into();
        Ok(STGMEDIUM {
            tymed: TYMED_ISTREAM.0 as u32,
            u: STGMEDIUM_0 {
                pstm: ManuallyDrop::new(Some(stream)),
            },
            pUnkForRelease: ManuallyDrop::new(None),
        })
    }

    fn GetDataHere(&self, _asked: *const FORMATETC, _medium: *mut STGMEDIUM) -> Result<()> {
        Err(DV_E_FORMATETC.into())
    }

    fn QueryGetData(&self, asked: *const FORMATETC) -> HRESULT {
        match unsafe { asked.as_ref() } {
            Some(asked) => refusal(asked).unwrap_or(S_OK),
            None => E_POINTER,
        }
    }

    fn GetCanonicalFormatEtc(&self, asked: *const FORMATETC, same: *mut FORMATETC) -> HRESULT {
        if asked.is_null() || same.is_null() {
            return E_POINTER;
        }
        unsafe {
            *same = *asked;
            (*same).ptd = std::ptr::null_mut();
        }
        DATA_S_SAMEFORMATETC
    }

    fn SetData(&self, _is: *const FORMATETC, _medium: *const STGMEDIUM, _ours: BOOL) -> Result<()> {
        Err(E_NOTIMPL.into())
    }

    fn EnumFormatEtc(&self, direction: u32) -> Result<IEnumFORMATETC> {
        if direction != DATADIR_GET.0 as u32 {
            return Err(E_NOTIMPL.into());
        }
        let formats = formats();
        let offered = [
            (formats.names, TYMED_HGLOBAL),
            (formats.contents, TYMED_ISTREAM),
            (formats.effect, TYMED_HGLOBAL),
        ]
        .map(|(format, tymed)| FORMATETC {
            cfFormat: format,
            ptd: std::ptr::null_mut(),
            dwAspect: DVASPECT_CONTENT.0,
            lindex: -1,
            tymed: tymed.0 as u32,
        });
        unsafe { SHCreateStdEnumFmtEtc(&offered) }
    }

    fn DAdvise(&self, _of: *const FORMATETC, _how: u32, _sink: Ref<IAdviseSink>) -> Result<u32> {
        Err(OLE_E_ADVISENOTSUPPORTED.into())
    }

    fn DUnadvise(&self, _connection: u32) -> Result<()> {
        Err(OLE_E_ADVISENOTSUPPORTED.into())
    }

    fn EnumDAdvise(&self) -> Result<IEnumSTATDATA> {
        Err(OLE_E_ADVISENOTSUPPORTED.into())
    }
}

/// Lets the other program copy after the drop, on a thread of its own, so that
/// neither its window nor the app's stands still meanwhile.
impl IDataObjectAsyncCapability_Impl for Files_Impl {
    fn SetAsyncMode(&self, _async: BOOL) -> Result<()> {
        Ok(())
    }

    fn GetAsyncMode(&self) -> Result<BOOL> {
        Ok(true.into())
    }

    fn StartOperation(&self, _reserved: Ref<IBindCtx>) -> Result<()> {
        self.operating.store(true, Ordering::Release);
        Ok(())
    }

    fn InOperation(&self) -> Result<BOOL> {
        Ok(self.operating.load(Ordering::Acquire).into())
    }

    fn EndOperation(
        &self,
        _result: HRESULT,
        _reserved: Ref<IBindCtx>,
        _effects: u32,
    ) -> Result<()> {
        self.operating.store(false, Ordering::Release);
        self.handing.finish();
        Ok(())
    }
}

/// `bytes` in the movable memory OLE passes data in; the other side frees it.
fn memory(bytes: &[u8]) -> Result<STGMEDIUM> {
    unsafe {
        let handle = GlobalAlloc(GMEM_MOVEABLE, bytes.len())?;
        let at = GlobalLock(handle);
        if at.is_null() {
            let error = windows::core::Error::from_thread();
            let _ = GlobalFree(Some(handle));
            return Err(error);
        }
        std::ptr::copy_nonoverlapping(bytes.as_ptr(), at.cast(), bytes.len());
        // "Fails" with no error once the last lock is gone.
        let _ = GlobalUnlock(handle);
        Ok(STGMEDIUM {
            tymed: TYMED_HGLOBAL.0 as u32,
            u: STGMEDIUM_0 { hGlobal: handle },
            pUnkForRelease: ManuallyDrop::new(None),
        })
    }
}

/// The `FILEGROUPDESCRIPTORW` of `pieces`: their number, then one
/// `FILEDESCRIPTORW` each, packed.
fn descriptors(pieces: &[Piece]) -> Vec<u8> {
    let mut bytes = (pieces.len() as u32).to_ne_bytes().to_vec();
    for piece in pieces {
        let mut told = FD_UNICODE.0 as u32 | (FD_PROGRESSUI.0 | FD_ATTRIBUTES.0) as u32;
        let mut file = FILEDESCRIPTORW {
            dwFileAttributes: match piece.folder {
                true => FILE_ATTRIBUTE_DIRECTORY.0,
                false => FILE_ATTRIBUTE_NORMAL.0,
            },
            ..Default::default()
        };
        if let Some(size) = piece.size {
            told |= FD_FILESIZE.0 as u32;
            file.nFileSizeHigh = (size >> 32) as u32;
            file.nFileSizeLow = size as u32;
        }
        if let Some(modified) = piece.modified.and_then(file_time) {
            told |= FD_WRITESTIME.0 as u32;
            file.ftLastWriteTime = modified;
        }
        file.dwFlags = told;
        // The core leaves out a path with no room here.
        let mut name = [0; 260];
        let path = piece.path.replace('/', "\\");
        for (to, from) in name.iter_mut().zip(path.encode_utf16().take(259)) {
            *to = from;
        }
        file.cFileName = name;
        // SAFETY: a plain structure of numbers, packed, so with no gaps.
        bytes.extend_from_slice(unsafe {
            std::slice::from_raw_parts((&raw const file).cast(), size_of::<FILEDESCRIPTORW>())
        });
    }
    bytes
}

/// `time` in Windows' own count: tenths of microseconds since 1601.
fn file_time(time: SystemTime) -> Option<FILETIME> {
    const SECONDS_BEFORE_1970: u64 = 11_644_473_600;
    let since = time.duration_since(SystemTime::UNIX_EPOCH).ok()?;
    let ticks = since
        .as_secs()
        .checked_add(SECONDS_BEFORE_1970)?
        .checked_mul(10_000_000)?
        .checked_add(u64::from(since.subsec_nanos() / 100))?;
    Some(FILETIME {
        dwLowDateTime: ticks as u32,
        dwHighDateTime: (ticks >> 32) as u32,
    })
}

/// A whole file, read by the other program. Opened by Rust, so that a long path
/// works and the file can be removed while it is open.
#[implement(IStream, Agile = false)]
struct Contents {
    file: Mutex<File>,
    size: u64,
    modified: Option<SystemTime>,
}

impl Contents {
    fn open(path: PathBuf) -> std::io::Result<Self> {
        let file = File::open(path)?;
        let metadata = file.metadata()?;
        Ok(Self {
            file: Mutex::new(file),
            size: metadata.len(),
            modified: metadata.modified().ok(),
        })
    }

    fn file(&self) -> MutexGuard<'_, File> {
        self.file.lock().unwrap_or_else(|e| e.into_inner())
    }
}

impl ISequentialStream_Impl for Contents_Impl {
    fn Read(&self, into: *mut core::ffi::c_void, wanted: u32, read: *mut u32) -> HRESULT {
        if into.is_null() {
            return E_POINTER;
        }
        let into = unsafe { std::slice::from_raw_parts_mut(into.cast::<u8>(), wanted as usize) };
        let mut file = self.file();
        let mut had = 0;
        while had < into.len() {
            match file.read(&mut into[had..]) {
                Ok(0) => break,
                Ok(more) => had += more,
                Err(error) if error.kind() == std::io::ErrorKind::Interrupted => {}
                Err(_) => return STG_E_READFAULT,
            }
        }
        if !read.is_null() {
            unsafe { *read = had as u32 };
        }
        match had < into.len() {
            true => S_FALSE,
            false => S_OK,
        }
    }

    fn Write(&self, _from: *const core::ffi::c_void, _count: u32, _written: *mut u32) -> HRESULT {
        STG_E_ACCESSDENIED
    }
}

impl IStream_Impl for Contents_Impl {
    fn Seek(&self, by: i64, from: STREAM_SEEK, now: *mut u64) -> Result<()> {
        let to = match from {
            // The number is not signed from the start.
            STREAM_SEEK_SET => SeekFrom::Start(by as u64),
            STREAM_SEEK_CUR => SeekFrom::Current(by),
            STREAM_SEEK_END => SeekFrom::End(by),
            _ => return Err(STG_E_INVALIDFUNCTION.into()),
        };
        let at = self
            .file()
            .seek(to)
            .map_err(|_| windows::core::Error::from(STG_E_INVALIDFUNCTION))?;
        if !now.is_null() {
            unsafe { *now = at };
        }
        Ok(())
    }

    fn SetSize(&self, _size: u64) -> Result<()> {
        Err(STG_E_ACCESSDENIED.into())
    }

    fn CopyTo(
        &self,
        to: Ref<IStream>,
        mut count: u64,
        read: *mut u64,
        written: *mut u64,
    ) -> Result<()> {
        let to = to.ok()?;
        let mut buffer = vec![0u8; 64 * 1024];
        let (mut had, mut gave) = (0u64, 0u64);
        while count > 0 {
            let part = buffer
                .len()
                .min(usize::try_from(count).unwrap_or(usize::MAX));
            let got = self
                .file()
                .read(&mut buffer[..part])
                .map_err(|_| windows::core::Error::from(STG_E_READFAULT))?;
            if got == 0 {
                break;
            }
            had += got as u64;
            let mut left = &buffer[..got];
            while !left.is_empty() {
                let mut took = 0;
                unsafe { to.Write(left.as_ptr().cast(), left.len() as u32, Some(&mut took)) }
                    .ok()?;
                if took == 0 {
                    return Err(E_INVALIDARG.into());
                }
                gave += u64::from(took);
                left = &left[(took as usize).min(left.len())..];
            }
            count -= got as u64;
        }
        unsafe {
            if !read.is_null() {
                *read = had;
            }
            if !written.is_null() {
                *written = gave;
            }
        }
        Ok(())
    }

    fn Commit(&self, _how: &STGC) -> Result<()> {
        Ok(())
    }

    fn Revert(&self) -> Result<()> {
        Err(STG_E_INVALIDFUNCTION.into())
    }

    fn LockRegion(&self, _at: u64, _count: u64, _how: &LOCKTYPE) -> Result<()> {
        Err(STG_E_INVALIDFUNCTION.into())
    }

    fn UnlockRegion(&self, _at: u64, _count: u64, _how: u32) -> Result<()> {
        Err(STG_E_INVALIDFUNCTION.into())
    }

    fn Stat(&self, told: *mut STATSTG, _how: &STATFLAG) -> Result<()> {
        if told.is_null() {
            return Err(E_POINTER.into());
        }
        let stat = STATSTG {
            r#type: STGTY_STREAM.0 as u32,
            cbSize: self.size,
            mtime: self.modified.and_then(file_time).unwrap_or_default(),
            ..Default::default()
        };
        unsafe { told.write(stat) };
        Ok(())
    }

    fn Clone(&self) -> Result<IStream> {
        Err(E_NOTIMPL.into())
    }
}
