//! What was made for a workspace finds that workspace and no other (#518):
//! a form left open over a switch cannot reach the host, the profile or the
//! secret of the same name in the next one.

use std::path::Path;

use enodix_core::workspace::{HostId, MadeFor, NotItsWorkspace, Workspace};
use tempfile::TempDir;

/// A workspace at `root` with the host `core-sw1` at `address`.
fn workspace(root: &Path, address: &str) -> Workspace {
    std::fs::create_dir_all(root).unwrap();
    std::fs::write(root.join("core-sw1.yaml"), format!("address: {address}\n")).unwrap();
    Workspace::open(root).unwrap()
}

fn address(workspace: &Workspace) -> String {
    let host = workspace.resolve_host(&HostId::new("core-sw1.yaml"));
    host.expect("core-sw1 is there").host.address.clone()
}

#[test]
fn it_finds_the_workspace_it_was_made_for() {
    let temp = TempDir::new().unwrap();
    let mut one = workspace(&temp.path().join("one"), "10.1.1.1");
    let made_for = MadeFor::new(&one);

    assert_eq!(address(made_for.among(Some(&one)).unwrap()), "10.1.1.1");
    assert!(made_for.among_mut(Some(&mut one)).is_ok());
    // Read again from the same folder, it is still the same one.
    let again = Workspace::open(temp.path().join("one")).unwrap();
    assert!(made_for.among(Some(&again)).is_ok());
}

#[test]
fn it_refuses_another_workspace_and_says_which_one_to_open() {
    let temp = TempDir::new().unwrap();
    let one = workspace(&temp.path().join("one"), "10.1.1.1");
    let mut other = workspace(&temp.path().join("other"), "192.0.2.1");
    let made_for = MadeFor::new(&one);

    let refused = made_for.among(Some(&other)).unwrap_err();
    assert_eq!(
        refused,
        NotItsWorkspace::Another {
            made_for: one.root().display().to_string(),
            open: other.root().display().to_string(),
        }
    );
    let said = refused.to_string();
    assert!(said.contains(&one.root().display().to_string()), "{said}");
    assert!(said.contains(&other.root().display().to_string()), "{said}");
    assert!(said.contains("nothing was done"), "{said}");
    assert!(made_for.among_mut(Some(&mut other)).is_err());
}

#[test]
fn a_copy_of_the_folder_is_another_workspace() {
    // The copy has the same identifier in its settings, and other devices
    // as soon as it is changed.
    let temp = TempDir::new().unwrap();
    let one = workspace(&temp.path().join("one"), "10.1.1.1");
    let copy = temp.path().join("copy");
    std::fs::create_dir_all(&copy).unwrap();
    for entry in std::fs::read_dir(one.root()).unwrap() {
        let path = entry.unwrap().path();
        if path.is_file() {
            std::fs::copy(&path, copy.join(path.file_name().unwrap())).unwrap();
        }
    }
    let copy = Workspace::open(&copy).unwrap();

    assert!(MadeFor::new(&one).among(Some(&copy)).is_err());
}

#[test]
fn with_none_open_it_says_so() {
    let temp = TempDir::new().unwrap();
    let one = workspace(&temp.path().join("one"), "10.1.1.1");
    let refused = MadeFor::new(&one).among(None).unwrap_err();
    assert_eq!(refused, NotItsWorkspace::NoneOpen);
    assert_eq!(refused.to_string(), "no workspace is open");
}

#[test]
fn it_is_plain_text_to_the_interface() {
    // The root as the interface is given it with the workspace.
    let temp = TempDir::new().unwrap();
    let one = workspace(&temp.path().join("one"), "10.1.1.1");
    let root = one.root().display().to_string();
    let made_for: MadeFor = serde_json::from_value(serde_json::json!(root)).unwrap();
    assert_eq!(made_for, MadeFor::new(&one));
}
