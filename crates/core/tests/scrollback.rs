//! Saving the scrollback as a text file (#105).

use std::fs;

use enodix_core::scrollback::save_text;
use tempfile::TempDir;

#[test]
fn the_text_is_saved_with_a_closing_line_break() {
    let folder = TempDir::new().unwrap();
    let file = folder.path().join("console.txt");

    save_text(&file, "show version\nCisco IOS").unwrap();

    assert_eq!(
        fs::read_to_string(&file).unwrap(),
        "show version\nCisco IOS\n"
    );
    let names: Vec<_> = fs::read_dir(folder.path()).unwrap().collect();
    assert_eq!(names.len(), 1, "no temporary file is left behind");
}

#[test]
fn a_file_that_is_there_is_replaced() {
    let folder = TempDir::new().unwrap();
    let file = folder.path().join("console.txt");
    fs::write(&file, "old and much longer text\n").unwrap();

    save_text(&file, "new\n").unwrap();

    assert_eq!(fs::read_to_string(&file).unwrap(), "new\n");
}

#[test]
fn an_empty_scrollback_makes_an_empty_file() {
    let folder = TempDir::new().unwrap();
    let file = folder.path().join("empty.txt");

    save_text(&file, "").unwrap();

    assert_eq!(fs::read_to_string(&file).unwrap(), "");
}

#[test]
fn a_missing_folder_is_refused_with_its_name() {
    let folder = TempDir::new().unwrap();
    let file = folder.path().join("nowhere").join("console.txt");

    let error = save_text(&file, "text").unwrap_err();

    assert!(error.to_string().contains("does not exist"), "{error}");
}

#[cfg(unix)]
#[test]
fn a_link_beside_the_file_is_never_written_through() {
    let folder = TempDir::new().unwrap();
    let file = folder.path().join("console.txt");
    let other = folder.path().join("other");
    fs::write(&other, "not to be touched\n").unwrap();
    std::os::unix::fs::symlink(&other, folder.path().join("console.txt.enodix-tmp")).unwrap();

    save_text(&file, "show version\n").unwrap();

    assert_eq!(fs::read_to_string(&other).unwrap(), "not to be touched\n");
    assert_eq!(fs::read_to_string(&file).unwrap(), "show version\n");
    assert!(!fs::symlink_metadata(&file).unwrap().is_symlink());
}
