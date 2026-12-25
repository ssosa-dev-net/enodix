//! Symbolic links to files, on every system the tests run on.

use std::fs;
use std::path::Path;

use tempfile::TempDir;

/// The symbolic link `at` to `target`, or `false` where this computer lets
/// nobody make one (Windows without the right to).
pub fn linked(target: &str, at: &Path) -> bool {
    #[cfg(unix)]
    let made = std::os::unix::fs::symlink(target, at);
    #[cfg(windows)]
    // Windows follows no `/` inside a link.
    let made = std::os::windows::fs::symlink_file(target.replace('/', "\\"), at);
    made.inspect_err(|error| eprintln!("skipped: no symbolic link could be made ({error})"))
        .is_ok()
}

pub fn is_link(path: &Path) -> bool {
    fs::symlink_metadata(path).is_ok_and(|there| there.file_type().is_symlink())
}

/// Makes `etc/run.cfg` in `folder`, and `link.cfg` that leads there through
/// another link, `etc/current.cfg`; `false` where no link can be made.
pub fn link_chain(folder: &TempDir) -> bool {
    fs::create_dir(folder.path().join("etc")).unwrap();
    fs::write(folder.path().join("etc/run.cfg"), "a\n").unwrap();
    linked("run.cfg", &folder.path().join("etc/current.cfg"))
        && linked("etc/current.cfg", &folder.path().join("link.cfg"))
}
