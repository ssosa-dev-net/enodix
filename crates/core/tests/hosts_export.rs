//! "Export hosts…" (#148): the hosts shown written as CSV in the import's
//! columns, or as the inventory JSON; what a round trip keeps and what it
//! cannot carry; no secret in a file.

use std::fs;
use std::path::Path;

use enodix_core::export::{export_hosts, save_shown, shown_hosts, Format};
use enodix_core::import::csv::{suggest_mapping, CsvImport, CsvTable};
use enodix_core::workspace::{Condition, Host, SavedFilter, Workspace};
use tempfile::TempDir;

fn write(root: &Path, path: &str, body: &str) {
    let path = root.join(path);
    fs::create_dir_all(path.parent().unwrap()).unwrap();
    fs::write(path, body).unwrap();
}

fn source() -> (TempDir, Workspace) {
    let temp = TempDir::new().unwrap();
    let root = temp.path();
    write(root, "lab-gw.yaml", "address: 192.0.2.1\n");
    write(
        root,
        "Core/_folder.yaml",
        "port: 2222\ntags: [from-folder]\nenvironment: production\n",
    );
    write(
        root,
        "Core/r1.yaml",
        "address: 10.0.0.1\nvendor: Arista\nplatform: eos\nmodel: 7050\nserial_number: SN1\n\
         site: Madrid\nbuilding: B1\nroom: R2\nrack: K3\nrack_unit: U12\nrole: core\n\
         description: \"Core, \\\"main\\\"\\nsecond line\"\ntags: [edge, wan]\n\
         port: 2200\nprotocol: ssh\nlegacy_crypto: true\ncredential_profile: ops\n\
         jump_host: lab-gw.yaml\nlogging: false\nterminal_type: xterm\n\
         custom:\n  circuit: CID-77\n  owner: \"Net, Ops\"\n",
    );
    write(root, "Core/r2.yaml", "address: 10.0.0.2\n");
    write(
        root,
        "Core/Edge/con1.yaml",
        "address: COM-server\nprotocol: serial\nserial:\n  port: COM3\n  baud_rate: 9600\n\
         \x20 data_bits: 7\n  parity: even\n  stop_bits: 2\n  flow_control: hardware\n",
    );
    let workspace = Workspace::open(root).unwrap();
    assert!(
        workspace.problems().is_empty(),
        "{:?}",
        workspace.problems()
    );
    (temp, workspace)
}

fn all(workspace: &Workspace) -> Vec<enodix_core::workspace::HostId> {
    shown_hosts(
        workspace,
        &SavedFilter {
            name: String::new(),
            conditions: vec![],
        },
    )
    .unwrap()
}

/// What a host sets itself, apart from where its file is.
fn own(host: &Host) -> serde_json::Value {
    let mut host = host.clone();
    host.id = enodix_core::workspace::HostId::new("");
    serde_json::to_value(&host).unwrap()
}

fn by_name<'a>(workspace: &'a Workspace, folder: &str, name: &str) -> &'a Host {
    workspace
        .host(
            &all(workspace)
                .into_iter()
                .find(|id| {
                    let host = workspace.host(id).unwrap();
                    host.name == name
                        && id.as_str().rsplit_once('/').map_or("", |(path, _)| path) == folder
                })
                .unwrap_or_else(|| panic!("no host {folder}/{name}")),
        )
        .unwrap()
}

fn import_csv(text: &str, into: &mut Workspace) {
    let table = CsvTable::parse(text.as_bytes()).unwrap();
    let mapping = suggest_mapping(&table.headers);
    let import = CsvImport::new(table, mapping, "");
    let report = import.run(into, &[]).unwrap();
    assert!(report.failed.is_empty(), "{:?}", report.failed);
}

#[test]
fn exporting_to_csv_and_importing_it_gives_the_same_hosts() {
    let (_source_dir, source) = source();
    let export = export_hosts(&source, &all(&source), Format::Csv);
    assert_eq!(export.hosts, 4);
    assert!(export.left_out.is_empty(), "{:?}", export.left_out);

    let target_dir = TempDir::new().unwrap();
    let mut target = Workspace::open(target_dir.path()).unwrap();
    import_csv(&export.text, &mut target);

    for (folder, name) in [
        ("", "lab-gw"),
        ("Core", "r1"),
        ("Core", "r2"),
        ("Core/Edge", "con1"),
    ] {
        let mut expected = by_name(&source, folder, name).clone();
        // An import keeps a text of several lines on one: a snippet types it.
        if name == "r1" {
            expected.description = Some("Core, \"main\" second line".into());
        }
        assert_eq!(
            own(by_name(&target, folder, name)),
            own(&expected),
            "{folder}/{name}"
        );
    }
    // Folders came back as folders.
    assert!(target.folder("Core/Edge").is_some());
}

#[test]
fn only_what_a_host_sets_itself_is_written_so_inheritance_stays() {
    let (_source_dir, source) = source();
    let export = export_hosts(&source, &all(&source), Format::Csv);
    let target_dir = TempDir::new().unwrap();
    let mut target = Workspace::open(target_dir.path()).unwrap();
    import_csv(&export.text, &mut target);

    // r1 sets a port of its own; r2 sets none and takes its folder's.
    assert_eq!(by_name(&target, "Core", "r1").settings.port, Some(2200));
    assert_eq!(by_name(&target, "Core", "r2").settings.port, None);
    assert_eq!(by_name(&target, "Core", "r2").settings.environment, None);
    assert!(by_name(&target, "Core", "r2").tags.is_empty());
    assert!(!export.text.contains("from-folder"));
    assert!(!export.text.contains("production"));
}

#[test]
fn the_csv_uses_the_columns_the_import_suggests() {
    let (_source_dir, source) = source();
    let export = export_hosts(&source, &all(&source), Format::Csv);
    let first = export
        .text
        .trim_start_matches('\u{feff}')
        .lines()
        .next()
        .unwrap();
    assert!(first.starts_with("name,address,vendor,platform,model,serial_number,"));
    assert!(first.contains(",tags,folder,"));
    assert!(first.ends_with(",circuit,owner"));
    // Hosts shown only: a column nobody fills is left out.
    let gw = enodix_core::workspace::HostId::new("lab-gw.yaml");
    let one = export_hosts(&source, &[gw], Format::Csv);
    let header = one
        .text
        .trim_start_matches('\u{feff}')
        .lines()
        .next()
        .unwrap()
        .to_string();
    assert_eq!(header, "name,address");
}

#[test]
fn a_secret_is_never_written_to_either_format() {
    let temp = TempDir::new().unwrap();
    write(
        temp.path(),
        "sw.yaml",
        "address: 10.1.1.1\ncustom:\n  password: hunter2\n  api_token: tok-123\n  rack_note: ok\n",
    );
    let workspace = Workspace::open(temp.path()).unwrap();
    let ids = all(&workspace);
    for format in [Format::Csv, Format::Json] {
        let export = export_hosts(&workspace, &ids, format);
        assert!(!export.text.contains("hunter2"), "{format:?}");
        assert!(!export.text.contains("tok-123"), "{format:?}");
        assert!(export.text.contains("rack_note") && export.text.contains("ok"));
        assert_eq!(export.left_out.len(), 2, "{format:?}");
    }
    let csv = export_hosts(&workspace, &ids, Format::Csv);
    assert!(csv.left_out.contains(&"custom.password".to_string()));
}

#[test]
fn a_custom_field_the_import_would_read_as_a_column_is_left_out_and_said() {
    let temp = TempDir::new().unwrap();
    write(
        temp.path(),
        "sw.yaml",
        "address: 10.1.1.1\ntags: [a|b, ok]\ncustom:\n  role: edge-router\n  circuit: c1\n",
    );
    let workspace = Workspace::open(temp.path()).unwrap();
    let export = export_hosts(&workspace, &all(&workspace), Format::Csv);
    assert!(export.left_out.contains(&"custom.role".to_string()));
    assert!(export.left_out.contains(&"sw.yaml: tag a|b".to_string()));
    assert!(!export.text.contains("edge-router"));
    let target_dir = TempDir::new().unwrap();
    let mut target = Workspace::open(target_dir.path()).unwrap();
    import_csv(&export.text, &mut target);
    let host = by_name(&target, "", "sw");
    assert_eq!(host.address, "10.1.1.1");
    assert_eq!(host.tags, vec!["ok".to_string()]);
    assert_eq!(host.custom.len(), 1);
}

#[test]
fn the_hosts_shown_are_the_ones_a_filter_matches_and_a_json_file_is_the_inventory() {
    let (_source_dir, source) = source();
    let out = TempDir::new().unwrap();
    let filter = SavedFilter {
        name: String::new(),
        conditions: vec![Condition::new("vendor", "Arista")],
    };
    let csv_path = out.path().join("shown.csv");
    let saved = save_shown(&source, &filter, &csv_path).unwrap();
    assert_eq!(saved.hosts, 1);
    let text = fs::read_to_string(&csv_path).unwrap();
    assert_eq!(CsvTable::parse(text.as_bytes()).unwrap().rows.len(), 1);
    assert!(text.contains("r1"));

    let json_path = out.path().join("shown.JSON");
    save_shown(&source, &filter, &json_path).unwrap();
    let json: serde_json::Value =
        serde_json::from_str(&fs::read_to_string(&json_path).unwrap()).unwrap();
    let expected = enodix_core::inventory::export(
        &source,
        &enodix_core::inventory::Limit::Hosts(vec!["Core/r1.yaml".into()]),
    )
    .unwrap();
    assert_eq!(json, serde_json::to_value(&expected).unwrap());
    assert_eq!(json["hosts"].as_array().unwrap().len(), 1);
}

#[test]
fn a_filter_that_is_not_valid_exports_nothing() {
    let (_source_dir, source) = source();
    let out = TempDir::new().unwrap();
    let filter = SavedFilter {
        name: String::new(),
        conditions: vec![
            Condition::new("name", "(").of_kind(enodix_core::workspace::MatchKind::Regex)
        ],
    };
    let path = out.path().join("x.csv");
    assert!(save_shown(&source, &filter, &path).is_err());
    assert!(!path.exists());
}

fn imported(text: &str) -> (TempDir, Workspace) {
    let dir = TempDir::new().unwrap();
    let mut target = Workspace::open(dir.path()).unwrap();
    import_csv(text, &mut target);
    (dir, target)
}

#[test]
fn a_jump_host_is_written_as_the_id_the_import_creates() {
    let temp = TempDir::new().unwrap();
    write(
        temp.path(),
        "Core/x1.yaml",
        "name: edge1\naddress: 10.0.0.1\n",
    );
    write(
        temp.path(),
        "Core/user.yaml",
        "address: 10.0.0.2\njump_host: Core/x1.yaml\n",
    );
    let workspace = Workspace::open(temp.path()).unwrap();
    let export = export_hosts(&workspace, &all(&workspace), Format::Csv);
    assert!(export.left_out.is_empty(), "{:?}", export.left_out);
    assert!(export.text.contains("Core/edge1.yaml"));
    assert!(!export.text.contains("x1.yaml"));

    let (_dir, target) = imported(&export.text);
    let user = by_name(&target, "Core", "user");
    let jump = user.settings.jump_host.clone().unwrap();
    assert_eq!(jump, "Core/edge1.yaml");
    assert_eq!(by_name(&target, "Core", "edge1").id.as_str(), jump);
}

#[test]
fn hosts_that_an_import_would_write_as_one_are_listed_and_no_jump_goes_to_them() {
    let temp = TempDir::new().unwrap();
    write(temp.path(), "A/one.yaml", "name: dup\naddress: 10.0.0.1\n");
    write(temp.path(), "A/two.yaml", "name: DUP\naddress: 10.0.0.2\n");
    write(
        temp.path(),
        "A/user.yaml",
        "address: 10.0.0.3\njump_host: A/two.yaml\n",
    );
    let workspace = Workspace::open(temp.path()).unwrap();
    let export = export_hosts(&workspace, &all(&workspace), Format::Csv);
    let said = export.left_out.join("\n");
    assert!(said.contains("A/two.yaml: same folder and name as A/one.yaml"));
    assert!(said.contains("A/user.yaml: jump host A/two.yaml has the folder and name"));
    assert!(!export.text.contains("A/dup.yaml"));
}

#[test]
fn a_jump_host_left_out_of_a_filtered_export_is_listed() {
    let temp = TempDir::new().unwrap();
    write(temp.path(), "gw.yaml", "address: 10.0.0.1\n");
    write(
        temp.path(),
        "user.yaml",
        "address: 10.0.0.2\njump_host: gw.yaml\n",
    );
    let workspace = Workspace::open(temp.path()).unwrap();
    let only = [enodix_core::workspace::HostId::new("user.yaml")];
    let export = export_hosts(&workspace, &only, Format::Csv);
    assert_eq!(
        export.left_out,
        vec!["user.yaml: jump host gw.yaml is not among the hosts exported".to_string()]
    );
    assert!(!export.text.contains("gw.yaml"));
    let (_dir, target) = imported(&export.text);
    assert_eq!(by_name(&target, "", "user").settings.jump_host, None);
}

#[test]
fn a_cell_a_spreadsheet_would_run_is_guarded_and_the_import_takes_the_guard_off() {
    let temp = TempDir::new().unwrap();
    write(
        temp.path(),
        "a.yaml",
        "address: 10.0.0.1\ndescription: \"=HYPERLINK(\\\"http://x\\\")\"\nsite: \"-5 degrees\"\n\
         room: \"+1\"\nrack: \"@sum\"\nbuilding: \"'=quoted\"\nmodel: \"'plain\"\n\
         custom:\n  note: \"\tTabbed\"\n",
    );
    let workspace = Workspace::open(temp.path()).unwrap();
    let export = export_hosts(&workspace, &all(&workspace), Format::Csv);
    assert!(export.text.contains("'=HYPERLINK"));
    assert!(export.text.contains("'-5 degrees"));
    assert!(export.text.contains("''=quoted"));
    assert!(export.text.contains(",'plain"));
    let (_dir, target) = imported(&export.text);
    assert_eq!(
        own(by_name(&target, "", "a"))["description"],
        own(by_name(&workspace, "", "a"))["description"]
    );
    for field in ["site", "room", "rack", "building", "model", "description"] {
        assert_eq!(
            own(by_name(&target, "", "a"))[field],
            own(by_name(&workspace, "", "a"))[field],
            "{field}"
        );
    }
}

#[test]
fn the_own_settings_without_a_column_are_listed_by_host() {
    let temp = TempDir::new().unwrap();
    write(
        temp.path(),
        "a.yaml",
        "address: 10.0.0.1\nport: 22\nconnect_timeout: 30\nkeepalive: 15\n",
    );
    write(temp.path(), "b.yaml", "address: 10.0.0.2\n");
    let workspace = Workspace::open(temp.path()).unwrap();
    let export = export_hosts(&workspace, &all(&workspace), Format::Csv);
    assert_eq!(
        export.left_out,
        vec![
            "a.yaml: connect_timeout".to_string(),
            "a.yaml: keepalive".to_string()
        ]
    );
    assert!(export.text.contains("port"));
}

#[test]
fn a_custom_field_key_that_differs_in_case_between_hosts_is_listed() {
    let temp = TempDir::new().unwrap();
    write(
        temp.path(),
        "a.yaml",
        "address: 10.0.0.1\ncustom:\n  Owner: x\n",
    );
    write(
        temp.path(),
        "b.yaml",
        "address: 10.0.0.2\ncustom:\n  owner: y\n",
    );
    let workspace = Workspace::open(temp.path()).unwrap();
    let export = export_hosts(&workspace, &all(&workspace), Format::Csv);
    assert_eq!(
        export.left_out,
        vec!["b.yaml: custom.owner (written under the name custom.Owner)".to_string()]
    );
}

#[test]
fn a_cell_with_a_tab_is_quoted() {
    let temp = TempDir::new().unwrap();
    write(
        temp.path(),
        "a.yaml",
        "address: 10.0.0.1\ndescription: \"core\\t=1+1\"\n",
    );
    let workspace = Workspace::open(temp.path()).unwrap();
    let export = export_hosts(&workspace, &all(&workspace), Format::Csv);
    assert!(export.text.contains("\"core\t=1+1\""), "{}", export.text);
}

#[test]
fn a_secret_is_known_by_the_words_of_its_name() {
    let temp = TempDir::new().unwrap();
    let secret = [
        "pw",
        "enable_pw",
        "password1",
        "enablePass",
        "snmpCommunity",
        "SNMPCommunity",
        "sshKey",
        "authKey",
        "passcode",
        "Passwort",
    ];
    let plain = ["pw_id", "monkey", "compass", "Keyboard", "owner2", "bypass"];
    let fields = |names: &[&str]| -> String {
        let lines = names.iter().map(|name| format!("  {name}: v-{name}.\n"));
        lines.collect()
    };
    let text = format!(
        "address: 10.0.0.1\ncustom:\n{}{}",
        fields(&secret),
        fields(&plain)
    );
    write(temp.path(), "a.yaml", &text);
    let workspace = Workspace::open(temp.path()).unwrap();
    let export = export_hosts(&workspace, &all(&workspace), Format::Csv);
    for name in secret {
        assert!(!export.text.contains(&format!("v-{name}.")), "{name}");
        assert!(
            export.left_out.contains(&format!("custom.{name}")),
            "{name}"
        );
    }
    for name in plain {
        assert!(export.text.contains(&format!("v-{name}.")), "{name}");
    }
}
