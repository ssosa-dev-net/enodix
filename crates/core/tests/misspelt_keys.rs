//! Keys of host files and folder settings files that are nearly one the app
//! knows (#620): named among the workspace's problems, and nothing else
//! changes.

use std::fs;

use enodix_core::workspace::{Folder, HostId, Settings, Workspace};
use tempfile::TempDir;

fn open(files: &[(&str, &str)]) -> (TempDir, Workspace) {
    let temp = TempDir::new().unwrap();
    for (path, text) in files {
        let file = temp.path().join(path);
        fs::create_dir_all(file.parent().unwrap()).unwrap();
        fs::write(file, text).unwrap();
    }
    let workspace = Workspace::open(temp.path()).unwrap();
    (temp, workspace)
}

fn problems(workspace: &Workspace) -> Vec<String> {
    let problems = workspace.problems().iter();
    problems.map(ToString::to_string).collect()
}

/// What is said of `key` in a host file, if it was taken for a slip: the
/// key it is said to be.
fn taken_for(key: &str) -> Option<String> {
    let (_temp, workspace) = open(&[("r1.yaml", &format!("address: 10.0.0.1\n{key}: x\n"))]);
    let problems = problems(&workspace);
    assert!(problems.len() <= 1, "{problems:?}");
    let said = problems.first()?;
    let start = format!("r1.yaml: `{key}` is not a key this version of the app knows");
    assert!(said.starts_with(&start), "{said}");
    let (_, meant) = said.split_once("if `").unwrap();
    Some(meant.split_once('`').unwrap().0.to_owned())
}

#[test]
fn a_misspelt_key_is_named_in_a_host_file_and_in_a_folders() {
    let (_temp, workspace) = open(&[
        ("Site/_folder.yaml", "enviroment: production\n"),
        (
            "Site/r1.yaml",
            "address: 10.0.0.1\njumphost: gw.yaml\nserial:\n  baudrate: 9600\n",
        ),
    ]);
    let said = |file: &str, key: &str, meant: &str| {
        format!(
            "{file}: `{key}` is not a key this version of the app knows, so it is ignored; if \
             `{meant}` was meant, correct it"
        )
    };
    assert_eq!(
        problems(&workspace),
        [
            said("Site/_folder.yaml", "enviroment", "environment"),
            said("Site/r1.yaml", "jumphost", "jump_host"),
            said("Site/r1.yaml", "serial.baudrate", "serial.baud_rate"),
        ]
    );
    // It is only said: the host is there, and nothing is taken from it.
    let host = workspace
        .resolve_host(&HostId::new("Site/r1.yaml"))
        .unwrap();
    assert_eq!(host.settings.environment, None);
    assert!(workspace.unreadable_way(&host).is_none());
}

#[test]
fn slips_are_told_from_other_words() {
    for (key, meant) in [
        ("enviorment", "environment"),
        ("Environment", "environment"),
        ("credential-profile", "credential_profile"),
        ("credentialProfile", "credential_profile"),
        ("credentials_profile", "credential_profile"),
        ("jump_hots", "jump_host"),
        ("prot", "port"),
        ("tag", "tags"),
        ("x11_forwardng", "x11_forwarding"),
        ("telnet_tsl", "telnet_tls"),
        ("backup_keep_version", "backup_keep_versions"),
        ("desciption", "description"),
    ] {
        assert_eq!(taken_for(key).as_deref(), Some(meant), "{key}");
    }
    for other in [
        "owner",
        "contact",
        "asn",
        "notes",
        "netbox_id",
        "maintenance_window",
        "x-environment",
        "environment_owner",
        "keepalive_interval",
        "sla",
        "url",
        "a_key_far_longer_than_any_the_app_has_ever_known",
    ] {
        assert_eq!(taken_for(other), None, "{other}");
    }
}

#[test]
fn custom_fields_and_names_the_user_gives_are_never_flagged() {
    let (_temp, workspace) = open(&[(
        "r1.yaml",
        "address: 10.0.0.1\ncustom:\n  enviroment: a\n  prot: b\nweb_links:\n  prot: https://x\n\
         forwards:\n  jumphost: L 8443:10.0.0.9:443\n",
    )]);
    assert_eq!(problems(&workspace), [""; 0]);
}

/// Every key a settings file can hold is known, however close to another it
/// is, and so is a host's own key in a folder's file.
#[test]
fn no_key_the_app_reads_is_taken_for_a_slip_of_another() {
    let settings = serde_json::to_value(Settings::default()).unwrap();
    let mut keys: Vec<String> = settings.as_object().unwrap().keys().cloned().collect();
    let serial = settings["serial"].as_object().unwrap().keys();
    let serial: String = serial.map(|key| format!("  {key}:\n")).collect();
    keys.retain(|key| key != "serial");
    let folder: String = keys.iter().map(|key| format!("{key}:\n")).collect();
    let own = [
        "name",
        "vendor",
        "model",
        "serial_number",
        "site",
        "building",
        "room",
        "rack",
        "rack_unit",
        "role",
        "description",
        "tags",
        "custom",
    ];
    let own: String = own.iter().map(|key| format!("{key}:\n")).collect();
    let all = format!("{folder}{own}serial:\n{serial}");
    let (_temp, workspace) = open(&[
        ("Site/_folder.yaml", &all),
        ("Site/r1.yaml", &format!("address: 10.0.0.1\n{all}")),
    ]);
    assert_eq!(problems(&workspace), [""; 0]);
    let Folder { hosts, .. } = workspace.folder("Site").unwrap();
    assert_eq!(hosts.len(), 1);
}

#[test]
fn a_slip_that_keeps_a_host_from_loading_is_named_beside_the_reason() {
    let (_temp, workspace) = open(&[("r1.yaml", "adress: 10.0.0.1\n")]);
    let said = problems(&workspace);
    assert_eq!(said.len(), 2, "{said:?}");
    assert!(said.iter().any(|said| said.contains("missing `address`")));
    assert!(said
        .iter()
        .any(|said| said.contains("if `address` was meant")));
}

#[test]
fn a_save_keeps_the_key_and_the_problem() {
    let (temp, mut workspace) = open(&[("r1.yaml", "address: 10.0.0.1\nenviroment: lab\n")]);
    let id = HostId::new("r1.yaml");
    let mut host = workspace.host(&id).unwrap().clone();
    host.vendor = Some("ACME".into());
    workspace.write_host(&host).unwrap();
    let text = fs::read_to_string(temp.path().join("r1.yaml")).unwrap();
    assert!(text.contains("enviroment: lab\n"), "{text}");
    assert!(text.contains("vendor: ACME\n"), "{text}");
    assert_eq!(problems(&workspace).len(), 1);
}
