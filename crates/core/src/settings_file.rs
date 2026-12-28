//! Reading a small file of the settings folder that is read, changed and
//! written whole: what cannot be read must never count as nothing kept, or
//! the next write would replace it.

use std::fs;
use std::io;
use std::path::Path;
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{SystemTime, UNIX_EPOCH};

/// A name no other file of this folder has: the copy of the app, the time
/// and a count, so that two copies running at once never share one.
pub(crate) fn unique() -> String {
    static COUNTER: AtomicU64 = AtomicU64::new(0);
    let millis = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|since| since.as_millis())
        .unwrap_or_default();
    format!(
        "{}-{millis}-{}",
        std::process::id(),
        COUNTER.fetch_add(1, Ordering::Relaxed)
    )
}

/// What `parse` reads in the file `name` of `folder`; `None` if there is no
/// such file, or if it is damaged (`parse` makes nothing of it, or it is not
/// UTF-8): then it is moved aside first, to `<name>.damaged-` and a suffix
/// of its own, never over an earlier copy. An error if it cannot be read, or
/// moved aside: whoever wants to write it must not.
pub(crate) fn read<T>(
    folder: &Path,
    name: &str,
    parse: impl FnOnce(&str) -> Option<T>,
) -> io::Result<Option<T>> {
    let path = folder.join(name);
    let failed = |what: &str, error: io::Error| {
        io::Error::new(
            error.kind(),
            format!("{} cannot be {what} ({error})", path.display()),
        )
    };
    let bytes = match fs::read(&path) {
        Ok(bytes) => bytes,
        Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(None),
        Err(error) => return Err(failed("read", error)),
    };
    if let Some(read) = std::str::from_utf8(&bytes).ok().and_then(parse) {
        return Ok(Some(read));
    }
    fs::rename(&path, folder.join(format!("{name}.damaged-{}", unique())))
        .map_err(|error| failed("moved aside, and it is damaged", error))?;
    Ok(None)
}
