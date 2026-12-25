//! The problems listed after a save in the app are the ones a fresh start
//! would list (#624).

use std::fs;

use enodix_core::workspace::{CustomField, ForwardSetting, HostId, Workspace};
use tempfile::TempDir;

const RECORD: &str = "netbox_sync:\n  source: https://netbox.example\n";

struct Lab {
    temp: TempDir,
    workspace: Workspace,
}

impl Lab {
    fn new(files: &[(&str, &str)]) -> Self {
        let temp = TempDir::new().unwrap();
        for (path, text) in files {
            fs::write(temp.path().join(path), text).unwrap();
        }
        let workspace = Workspace::open(temp.path()).unwrap();
        Self { temp, workspace }
    }

    /// Saves the host `id` as `edit` leaves it; the problems listed then,
    /// which are those of a fresh start.
    fn save(&mut self, id: &str, edit: impl FnOnce(&mut enodix_core::workspace::Host)) -> usize {
        let mut host = self.workspace.host(&HostId::new(id)).unwrap().clone();
        edit(&mut host);
        self.workspace.write_host(&host).unwrap();
        let fresh = Workspace::open(self.temp.path()).unwrap();
        assert_eq!(self.workspace.problems(), fresh.problems());
        self.workspace.problems().len()
    }
}

#[test]
fn a_shared_device_id_is_listed_while_it_is_shared() {
    for (marker, record) in [
        ("netbox_id", RECORD.to_owned()),
        (
            "nautobot_id",
            RECORD.replace("netbox_sync", "nautobot_sync"),
        ),
    ] {
        let synced = |id: u32| format!("address: 10.0.0.{id}\ncustom:\n  {marker}: {id}\n{record}");
        let mut lab = Lab::new(&[("a.yaml", &synced(7)), ("b.yaml", &synced(7))]);
        assert_eq!(lab.workspace.problems().len(), 1, "{marker}");
        // The problem is filed under `a`; `b` is the one put right.
        assert_eq!(lab.save("b.yaml", |host| host.custom.clear()), 0);
        let shared = CustomField::new(marker, "7");
        assert_eq!(lab.save("b.yaml", |host| host.custom.push(shared)), 1);
        let other = CustomField::new(marker, "8");
        assert_eq!(lab.save("b.yaml", |host| host.custom = vec![other]), 0);
    }
}

#[test]
fn a_forward_put_right_is_no_longer_listed() {
    let mut lab = Lab::new(&[("a.yaml", "address: 10.0.0.1\nforwards:\n  web: nonsense\n")]);
    assert_eq!(lab.workspace.problems().len(), 1);
    let left = lab.save("a.yaml", |host| {
        host.settings.forwards = vec![ForwardSetting::new("web", "L 8443:10.0.0.9:443")];
    });
    assert_eq!(left, 0);
}

#[test]
fn any_other_save_reads_only_its_own_file() {
    let mut lab = Lab::new(&[
        ("a.yaml", "address: 10.0.0.1\n"),
        ("b.yaml", "address: 10.0.0.2\nenviroment: lab\n"),
    ]);
    let new = HostId::new("new.yaml");
    fs::write(lab.temp.path().join("new.yaml"), "address: 10.0.0.3\n").unwrap();
    let vendor = |host: &mut enodix_core::workspace::Host| host.vendor = Some("ACME".into());
    assert_eq!(lab.save("a.yaml", vendor), 1);
    assert!(lab.workspace.host(&new).is_none());
    // One with a problem of its own reads everything again.
    assert_eq!(lab.save("b.yaml", vendor), 1);
    assert!(lab.workspace.host(&new).is_some());
}
