//! Saving a terminal's scrollback as a text file (#105). The interface
//! collects the text from the terminal's buffer (wrapped lines joined) and
//! the user picks the file in the system's save dialog; the writing is here.

use std::fs;
use std::io;
use std::path::Path;

/// Why the scrollback could not be saved.
#[derive(Debug, thiserror::Error)]
pub enum SaveError {
    #[error("{0} is not a file name")]
    NoFileName(String),
    #[error("the folder of {0} does not exist")]
    NoFolder(String),
    #[error("{path} could not be written: {source}")]
    Io { path: String, source: io::Error },
}

/// Writes `text` to the file `path`, replacing it (the save dialog asked
/// the user about that). The text ends with a line break, and a file never
/// holds a half-written scrollback: it is written aside and renamed.
pub fn save_text(path: &Path, text: &str) -> Result<(), SaveError> {
    let shown = path.display().to_string();
    let Some(name) = path.file_name() else {
        return Err(SaveError::NoFileName(shown));
    };
    let folder = match path.parent() {
        Some(folder) if !folder.as_os_str().is_empty() => folder,
        _ => Path::new("."),
    };
    if !folder.is_dir() {
        return Err(SaveError::NoFolder(shown));
    }
    let mut body = text.to_string();
    if !body.is_empty() && !body.ends_with('\n') {
        body.push('\n');
    }
    let mut temporary_name = name.to_os_string();
    temporary_name.push(".enodix-tmp");
    let temporary = folder.join(temporary_name);
    let io_error = |source| SaveError::Io {
        path: shown.clone(),
        source,
    };
    fs::write(&temporary, body).map_err(io_error)?;
    fs::rename(&temporary, path).map_err(|source| {
        let _ = fs::remove_file(&temporary);
        io_error(source)
    })
}
