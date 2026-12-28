//! Files given to the importers, with a fuzzer's text in them
//! ([`crate::fuzzing`]).

use std::fs;
use std::path::Path;

use super::csv::{suggest_mapping, CsvImport, CsvTable};
use super::mobaxterm::MobaXterm;
use super::netbox::{Flavor, NetBoxSync};
use super::nornir::{GroupFolder, NornirImport, NornirInventory};
use super::putty::Putty;
use super::securecrt::SecureCrt;
use super::sessions::{decode_text, Session, SessionImport};
use super::ssh_config::{SshConfig, SshConfigImport};
use super::*;
use crate::fuzzing::Script;

/// The most entries of a file that is imported and not only previewed:
/// writing more takes the time of many other files.
const MOST_WRITTEN: usize = 8;

/// The host that is there before, and what its file holds.
const EXISTING: (&str, &str) = ("sites/core1.yaml", "address: 192.0.2.10 # by hand\n");

/// What is imported, whichever tool it is from.
enum File {
    Csv(CsvImport),
    Nornir(NornirImport),
    Sessions(SessionImport),
    SshConfig(SshConfigImport),
    NetBox(NetBoxSync),
}

impl File {
    /// What becomes of each entry, as the preview shows it; `None` for a file
    /// that cannot be imported as it is (no column has addresses, too large).
    fn preview(&self, workspace: &Workspace) -> Option<Vec<PreviewOutcome>> {
        Some(match self {
            Self::Csv(import) => {
                let preview = import.preview(workspace).ok()?;
                preview.rows.into_iter().map(|row| row.outcome).collect()
            }
            Self::Nornir(import) => {
                let preview = import.preview(workspace).ok()?;
                preview.hosts.into_iter().map(|host| host.outcome).collect()
            }
            Self::Sessions(import) => {
                let preview = import.preview(workspace).unwrap();
                preview.hosts.into_iter().map(|host| host.outcome).collect()
            }
            Self::SshConfig(import) => {
                let preview = import.preview(workspace).ok()?;
                preview.hosts.into_iter().map(|host| host.outcome).collect()
            }
            Self::NetBox(import) => {
                let preview = import.preview(workspace).unwrap();
                let outcome = |host: super::netbox::NetBoxPreviewHost| host.host.outcome;
                preview.hosts.into_iter().map(outcome).collect()
            }
        })
    }

    fn run(&self, workspace: &mut Workspace) -> ImportReport {
        match self {
            Self::Csv(import) => import.run(workspace, &[]).unwrap(),
            Self::Nornir(import) => import.run(workspace, &[]).unwrap(),
            Self::Sessions(import) => import.run(workspace, &[]).unwrap(),
            Self::SshConfig(import) => import.run(workspace, &[]).unwrap(),
            Self::NetBox(import) => import.run(workspace, false).unwrap(),
        }
    }
}

fn sessions(sessions: Vec<Session>) -> File {
    File::Sessions(SessionImport {
        sessions,
        target: "sites".into(),
        ..SessionImport::default()
    })
}

/// The file `bytes` as the importer number `format` reads it, if it can.
fn read(format: u8, bytes: &[u8], script: &mut Script) -> Option<File> {
    if format == 0 {
        let table = CsvTable::parse(bytes).ok()?;
        let mapping = suggest_mapping(&table.headers);
        return Some(File::Csv(CsvImport::new(table, mapping, "sites")));
    }
    let text = decode_text(bytes)?;
    Some(match format {
        1 | 2 => {
            let mut aliased = text.contains('*');
            let inventory = if format == 1 {
                NornirInventory::parse_ansible(&text)
            } else {
                let (groups, defaults) = (script.chunk(), script.chunk());
                let groups = String::from_utf8_lossy(&groups);
                let defaults = String::from_utf8_lossy(&defaults);
                aliased |= groups.contains('*') || defaults.contains('*');
                NornirInventory::parse(&text, Some(&groups), Some(&defaults))
            };
            // One nested too deep is refused before the YAML library reads
            // it, which would take minutes of a long one. (What an alias stands
            // for is nested where the text does not show it.)
            if let Err(error) = &inventory {
                let words = error.to_string();
                assert!(aliased || !words.contains("recursion limit"), "{words}");
            }
            File::Nornir(NornirImport {
                inventory: inventory.ok()?,
                target: "sites".into(),
                group_folders: Some(GroupFolder::First),
            })
        }
        3 => sessions(MobaXterm::parse(&text).ok()?.sessions),
        4 => sessions(Putty::parse_reg(&text).ok()?.sessions),
        5 => sessions(SecureCrt::parse_xml(&text).ok()?.sessions),
        6 => File::SshConfig(SshConfigImport::new(SshConfig::parse(&text), "sites")),
        _ => {
            let flavor = if format == 7 {
                Flavor::NetBox
            } else {
                Flavor::Nautobot
            };
            let devices: Vec<serde_json::Value> = serde_json::from_str(&text).ok()?;
            File::NetBox(NetBoxSync::from_devices(flavor, &devices, "sites"))
        }
    })
}

pub(crate) fn import(data: &[u8], folder: &Path) {
    let mut script = Script::new(data);
    let format = script.byte() % 9;
    let bytes = script.chunk();
    let Some(file) = read(format, &bytes, &mut script) else {
        return;
    };
    let root = folder.join("workspace");
    crate::workspace::fuzzed::make_root(&root);
    fs::create_dir(root.join("sites")).unwrap();
    fs::write(root.join(EXISTING.0), EXISTING.1).unwrap();
    let mut workspace = Workspace::open(&root).unwrap();

    let entries = file.preview(&workspace);
    if let Some(entries) = entries.filter(|entries| entries.len() <= MOST_WRITTEN) {
        let report = file.run(&mut workspace);
        assert_eq!(report.reload_error, None);
        // Every host said to be created is there for who opens it next.
        let again = Workspace::open(&root).unwrap();
        assert_eq!(again.problems(), workspace.problems());
        for entry in &report.created {
            let id = entry.host.as_ref().unwrap();
            assert!(
                again.host(id).is_some(),
                "{id} cannot be read: {:?}",
                again.problems()
            );
            assert!(
                id.as_str().starts_with("sites/"),
                "{id} is not in the folder chosen"
            );
        }
        // As the preview said, but for what the disk refuses.
        let planned = |outcome: &&PreviewOutcome| matches!(outcome, PreviewOutcome::Create { .. });
        assert!(report.created.len() <= entries.iter().filter(planned).count());
    }
    // Nothing that was there is written over, and nothing is written beside
    // the workspace or its folder for the import.
    assert_eq!(
        fs::read_to_string(root.join(EXISTING.0)).unwrap(),
        EXISTING.1
    );
    assert_eq!(fs::read_dir(folder).unwrap().count(), 1);
    assert_eq!(fs::read_dir(&root).unwrap().count(), 2);
    fs::remove_dir_all(&root).unwrap();
}
