//! CSV import: reading spreadsheets, mapping their columns, the preview, the
//! folders it creates, the no-overwrite rule and the report. Each import is
//! checked by reading the workspace files on disk afterwards.

mod support;

use enodix_core::import::csv::{
    suggest_mapping, ColumnTarget, CsvError, CsvImport, CsvTable, ExistingProfile, HostField,
    ImportSetting, MappingError, PreviewOutcome, ProfileChoice, Separator,
};
use enodix_core::import::{ImportReport, ReportEntry};
use enodix_core::workspace::{HostId, Workspace};
use support::workspaces::{files, fixture_copy, read};
use tempfile::TempDir;

/// The `edit` fixture (Access/sw1, Core/core-r1, Core/core-r2.yml, Empty) as
/// a writable copy, opened.
fn workspace() -> (TempDir, std::path::PathBuf, Workspace) {
    let (temp, root) = fixture_copy("edit");
    let workspace = Workspace::open(&root).unwrap();
    (temp, root, workspace)
}

fn table(text: &str) -> CsvTable {
    CsvTable::parse(text.as_bytes()).unwrap()
}

fn field(field: HostField) -> ColumnTarget {
    ColumnTarget::Field { field }
}

fn custom(key: &str) -> ColumnTarget {
    ColumnTarget::Custom { key: key.into() }
}

fn import(text: &str, mapping: Vec<ColumnTarget>, target: &str) -> CsvImport {
    CsvImport::new(table(text), mapping, target)
}

/// `(line, name, reason)` of each entry.
fn entries(entries: &[ReportEntry]) -> Vec<(Option<usize>, String, Option<String>)> {
    entries
        .iter()
        .map(|e| (e.line, e.name.clone(), e.reason.clone()))
        .collect()
}

fn created(report: &ImportReport) -> Vec<String> {
    report
        .created
        .iter()
        .map(|e| e.host.as_ref().unwrap().to_string())
        .collect()
}

// --- Reading CSV files ---------------------------------------------------

#[test]
fn a_comma_separated_file_gives_its_header_and_rows() {
    let table = table("name,address\nr1,10.0.0.1\nr2,10.0.0.2\n");
    assert_eq!(table.separator, Separator::Comma);
    assert_eq!(table.headers, ["name", "address"]);
    let rows: Vec<_> = table
        .rows
        .iter()
        .map(|r| (r.line, r.values.clone()))
        .collect();
    assert_eq!(
        rows,
        [
            (2, vec!["r1".to_string(), "10.0.0.1".into()]),
            (3, vec!["r2".to_string(), "10.0.0.2".into()]),
        ]
    );
}

#[test]
fn a_semicolon_separated_file_is_recognised() {
    // As European spreadsheets save CSV, with commas inside values.
    let table = table("name;address;description\r\nr1;10.0.0.1;core, rack 4\r\n");
    assert_eq!(table.separator, Separator::Semicolon);
    assert_eq!(table.headers, ["name", "address", "description"]);
    assert_eq!(table.rows[0].values, ["r1", "10.0.0.1", "core, rack 4"]);
}

#[test]
fn quoted_values_may_hold_separators_quotes_and_line_breaks() {
    let table = table(
        "name,description,address\n\
         r1,\"edge, \"\"primary\"\"\",10.0.0.1\n\
         r2,\"two\nlines\",10.0.0.2\n\
         r3,,10.0.0.3\n",
    );
    assert_eq!(
        table.rows[0].values,
        ["r1", "edge, \"primary\"", "10.0.0.1"]
    );
    assert_eq!(table.rows[1].values, ["r2", "two\nlines", "10.0.0.2"]);
    // A row's line is where it starts.
    assert_eq!(table.rows[1].line, 3);
    assert_eq!(table.rows[2].line, 5);
    assert_eq!(table.rows[2].values, ["r3", "", "10.0.0.3"]);
}

#[test]
fn a_byte_order_mark_is_not_part_of_the_first_header() {
    let mut bytes = b"\xEF\xBB\xBFname;address\n".to_vec();
    bytes.extend_from_slice(b"r1;10.0.0.1\n");
    let table = CsvTable::parse(&bytes).unwrap();
    assert_eq!(table.headers, ["name", "address"]);
    assert_eq!(table.separator, Separator::Semicolon);
}

#[test]
fn utf16_files_with_a_byte_order_mark_are_read() {
    let text = "name,site\nr1,Málaga\n";
    let mut bytes = vec![0xFF, 0xFE];
    bytes.extend(text.encode_utf16().flat_map(u16::to_le_bytes));
    let table = CsvTable::parse(&bytes).unwrap();
    assert_eq!(table.rows[0].values, ["r1", "Málaga"]);
}

#[test]
fn broken_utf16_is_not_text() {
    // An odd number of bytes after the byte-order mark.
    let bytes = [0xFF, 0xFE, b'a', 0, b'b'];
    assert!(matches!(CsvTable::parse(&bytes), Err(CsvError::NotText)));
}

#[test]
fn a_file_that_is_not_utf8_is_read_as_windows_1252() {
    // Excel's plain "CSV (comma delimited)" on a Western Windows.
    let table = CsvTable::parse(b"name,site\nr1,M\xE1laga \x80\n").unwrap();
    assert_eq!(table.rows[0].values, ["r1", "Málaga €"]);
}

#[test]
fn blank_lines_are_not_rows() {
    let table = table("name,address\n\nr1,10.0.0.1\n\n\n");
    assert_eq!(table.rows.len(), 1);
    assert_eq!(table.rows[0].line, 3);
}

#[test]
fn a_quote_that_never_closes_is_an_error_naming_its_line() {
    let error = CsvTable::parse(b"name,address\nr1,\"10.0.0.1\nr2,10.0.0.2\n").unwrap_err();
    assert!(
        matches!(error, CsvError::UnclosedQuote { line: 2 }),
        "{error:?}"
    );
}

#[test]
fn an_empty_file_is_an_error() {
    assert!(matches!(CsvTable::parse(b""), Err(CsvError::Empty)));
    assert!(matches!(
        CsvTable::parse(b"\xEF\xBB\xBF\n\n"),
        Err(CsvError::Empty)
    ));
}

// --- Suggested mapping ---------------------------------------------------

#[test]
fn common_headers_are_mapped_to_their_fields() {
    let headers: Vec<String> = [
        "Hostname",
        "Management IP",
        "Vendor",
        "Serial Number",
        "Rack Unit",
        "Tags",
        "Folder",
        "Password",
        "Owner",
        "",
    ]
    .map(String::from)
    .into();
    assert_eq!(
        suggest_mapping(&headers),
        [
            field(HostField::Name),
            field(HostField::Address),
            field(HostField::Vendor),
            field(HostField::SerialNumber),
            field(HostField::RackUnit),
            ColumnTarget::Tags,
            ColumnTarget::FolderPath,
            ColumnTarget::Ignore,
            custom("Owner"),
            ColumnTarget::Ignore,
        ]
    );
}

#[test]
fn a_field_is_suggested_for_one_column_only() {
    let headers: Vec<String> = ["ip", "address"].map(String::from).into();
    assert_eq!(
        suggest_mapping(&headers),
        [field(HostField::Address), custom("address")]
    );
}

// --- Mapping and writing -------------------------------------------------

#[test]
fn each_kind_of_mapping_lands_in_the_host_file() {
    let (_temp, root, mut workspace) = workspace();
    let csv = "hostname,ip,vendor,rack u,owner,tags,more tags,notes\n\
               edge-1,192.0.2.1,Juniper,12,noc,\"edge, wan\",dc1,ignored text\n";
    let job = import(
        csv,
        vec![
            field(HostField::Name),
            field(HostField::Address),
            field(HostField::Vendor),
            field(HostField::RackUnit),
            custom("owner"),
            ColumnTarget::Tags,
            ColumnTarget::Tags,
            ColumnTarget::Ignore,
        ],
        "Empty",
    );
    let report = job.run(&mut workspace, &[]).unwrap();
    assert_eq!(created(&report), ["Empty/edge-1.yaml"]);
    assert_eq!(
        read(&root, "Empty/edge-1.yaml"),
        "address: 192.0.2.1\n\
         vendor: Juniper\n\
         rack_unit: 12\n\
         tags:\n- edge\n- wan\n- dc1\n\
         custom:\n  owner: noc\n"
    );
    let host = workspace.host(&HostId::new("Empty/edge-1.yaml")).unwrap();
    assert_eq!(host.name, "edge-1");
    assert_eq!(host.vendor.as_deref(), Some("Juniper"));
}

/// A platform column (#127: untested until then) is suggested under its
/// usual headers, lands in the host file as its `platform` setting, and the
/// definition it names then applies to the host (jobs and backups use it).
#[test]
fn a_platform_column_is_suggested_and_gives_the_host_its_platform() {
    for header in ["Platform", "OS", "Network OS"] {
        let headers: Vec<String> = ["Hostname", "IP", header].map(String::from).into();
        assert_eq!(
            suggest_mapping(&headers),
            [
                field(HostField::Name),
                field(HostField::Address),
                field(HostField::Platform)
            ],
            "{header}"
        );
    }
    let (_temp, root, mut workspace) = workspace();
    let job = import(
        "hostname,ip,network os\nedge-2,192.0.2.2,eos\nedge-3,192.0.2.3,\n",
        vec![
            field(HostField::Name),
            field(HostField::Address),
            field(HostField::Platform),
        ],
        "Empty",
    );
    let report = job.run(&mut workspace, &[]).unwrap();
    assert_eq!(created(&report), ["Empty/edge-2.yaml", "Empty/edge-3.yaml"]);
    assert_eq!(
        read(&root, "Empty/edge-2.yaml"),
        "address: 192.0.2.2\nplatform: eos\n"
    );
    // An empty cell sets no platform.
    assert_eq!(read(&root, "Empty/edge-3.yaml"), "address: 192.0.2.3\n");
    let definition = workspace
        .host_platform(&HostId::new("Empty/edge-2.yaml"))
        .expect("the eos definition applies");
    assert_eq!(definition.name, "eos");
    assert!(workspace
        .host_platform(&HostId::new("Empty/edge-3.yaml"))
        .is_none());
}

#[test]
fn without_a_name_column_the_address_names_the_host() {
    let (_temp, root, mut workspace) = workspace();
    let job = import("ip\n192.0.2.7\n", vec![field(HostField::Address)], "");
    let report = job.run(&mut workspace, &[]).unwrap();
    assert_eq!(created(&report), ["192.0.2.7.yaml"]);
    assert_eq!(read(&root, "192.0.2.7.yaml"), "address: 192.0.2.7\n");
}

/// The check New host makes (#116, #131): an address with a space in it or
/// a port after it fails its row, reported like any row left out, and the
/// other rows import. A CSV import has no port column, so the port is not
/// taken: the reason says where it goes. IPv6 addresses are kept.
#[test]
fn an_address_with_a_space_or_a_port_fails_its_row_as_new_host_refuses_it() {
    let (_temp, root, mut workspace) = workspace();
    let before = files(&root);
    let job = import(
        "name,address\n\
         r1,10.0.0.1:2222\n\
         r2,10.0.0.2 10.0.0.3\n\
         r3,10.0.0.4\n\
         r4,2001:db8::4\n\
         ,edge1.example.net:22\n",
        vec![field(HostField::Name), field(HostField::Address)],
        "",
    );

    let preview = job.preview(&workspace).unwrap();
    assert_eq!(files(&root), before, "the preview wrote something");
    let outcomes: Vec<_> = preview
        .rows
        .iter()
        .map(|row| (row.line, row.name.as_str(), &row.outcome))
        .collect();
    assert!(
        matches!(outcomes[0], (2, "r1", PreviewOutcome::Fail { .. })),
        "{outcomes:?}"
    );
    assert!(
        matches!(outcomes[1], (3, "r2", PreviewOutcome::Fail { .. })),
        "{outcomes:?}"
    );
    assert!(
        matches!(outcomes[2], (4, "r3", PreviewOutcome::Create { .. })),
        "{outcomes:?}"
    );
    assert!(
        matches!(outcomes[3], (5, "r4", PreviewOutcome::Create { .. })),
        "{outcomes:?}"
    );
    // With no name column value the host would be named by the address.
    assert!(
        matches!(outcomes[4], (6, _, PreviewOutcome::Fail { .. })),
        "{outcomes:?}"
    );

    let report = job.run(&mut workspace, &[]).unwrap();
    assert_eq!(created(&report), ["r3.yaml", "r4.yaml"]);
    assert_eq!(
        entries(&report.failed),
        [
            (
                Some(2),
                "r1".to_string(),
                Some(
                    "write the address without the port (10.0.0.1); choose to split the port \
                     off the address, or set Port to 2222 in the host's details or on its folder"
                        .to_string()
                )
            ),
            (
                Some(3),
                "r2".to_string(),
                Some(
                    "the address has a space in it (10.0.0.2 10.0.0.3): write one host name or \
                     IP address"
                        .to_string()
                )
            ),
            (
                Some(6),
                "edge1.example.net:22".to_string(),
                Some(
                    "write the address without the port (edge1.example.net); choose to split \
                     the port off the address, or set Port to 22 in the host's details or on \
                     its folder"
                        .to_string()
                )
            ),
        ]
    );
    assert_eq!(read(&root, "r4.yaml"), "address: 2001:db8::4\n");
    assert!(!root.join("r1.yaml").exists());
}

#[test]
fn values_are_trimmed_and_empty_cells_set_nothing() {
    let (_temp, root, mut workspace) = workspace();
    let job = import(
        "name,address,vendor,owner\n  r9 , 10.9.9.9 ,,\n",
        vec![
            field(HostField::Name),
            field(HostField::Address),
            field(HostField::Vendor),
            custom("owner"),
        ],
        "",
    );
    job.run(&mut workspace, &[]).unwrap();
    assert_eq!(read(&root, "r9.yaml"), "address: 10.9.9.9\n");
}

#[test]
fn a_mapping_needs_an_address_column() {
    let (_temp, _root, workspace) = workspace();
    let job = import("name\nr1\n", vec![field(HostField::Name)], "");
    let error = job.preview(&workspace).unwrap_err();
    assert!(matches!(
        error,
        MappingError::NoAddress {
            first_row_is_a_device: false
        }
    ));
    // It says what to do (#116).
    assert_eq!(
        error.to_string(),
        "no column fills the management address: choose Management address for the column that holds it"
    );
}

#[test]
fn a_csv_file_that_is_not_there_says_so() {
    let temp = TempDir::new().unwrap();

    let error = CsvTable::read(temp.path().join("hosts.csv")).unwrap_err();

    assert!(matches!(error, CsvError::Io(_)));
    assert_eq!(
        error.to_string(),
        "cannot read the file: there is no such file; check the path"
    );
}

#[test]
fn a_file_without_a_row_of_column_names_is_told_to_get_one() {
    // A first export's mistake: the first device is read as the column
    // names, and its address is no column's suggestion (#116).
    let (_temp, _root, workspace) = workspace();
    let table = CsvTable::parse(b"r1,10.0.0.1,ISR4321\r\nr2,10.0.0.2,ISR4321\r\n").unwrap();
    let mapping = suggest_mapping(&table.headers);
    let job = CsvImport::new(table, mapping, "");

    let error = job.preview(&workspace).unwrap_err();

    assert_eq!(
        error.to_string(),
        "no column fills the management address, and the first row looks like a device: \
         the first row must name the columns, so add one such as name,address at the top of the file"
    );
}

#[test]
fn a_mapping_refuses_a_field_twice_and_a_missing_target() {
    let (_temp, _root, workspace) = workspace();
    let twice = import(
        "a,b\nx,y\n",
        vec![field(HostField::Address), field(HostField::Address)],
        "",
    );
    assert!(matches!(
        twice.preview(&workspace),
        Err(MappingError::FieldTwice(HostField::Address))
    ));
    let custom_twice = import(
        "a,b,c\nx,y,z\n",
        vec![field(HostField::Address), custom("owner"), custom("Owner")],
        "",
    );
    assert!(matches!(
        custom_twice.preview(&workspace),
        Err(MappingError::CustomTwice(_))
    ));
    let folders_twice = import(
        "a,b,c\nx,y,z\n",
        vec![
            field(HostField::Address),
            ColumnTarget::FolderPath,
            ColumnTarget::FolderPath,
        ],
        "",
    );
    assert!(matches!(
        folders_twice.preview(&workspace),
        Err(MappingError::FolderPathTwice)
    ));
    let short = import("a,b\nx,y\n", vec![field(HostField::Address)], "");
    assert!(matches!(
        short.preview(&workspace),
        Err(MappingError::ColumnCount { .. })
    ));
    let nowhere = import("a\nx\n", vec![field(HostField::Address)], "Nowhere");
    assert!(matches!(
        nowhere.preview(&workspace),
        Err(MappingError::NoSuchFolder(_))
    ));
}

// --- Preview ---------------------------------------------------------------

#[test]
fn the_preview_shows_what_would_happen_and_writes_nothing() {
    let (_temp, root, workspace) = workspace();
    let before = files(&root);
    let job = import(
        "name,address,folder\n\
         new-1,10.1.1.1,Europe/Madrid\n\
         core-r1,10.0.0.1,\n\
         ,,\n\
         bad:name,10.1.1.3,\n",
        vec![
            field(HostField::Name),
            field(HostField::Address),
            ColumnTarget::FolderPath,
        ],
        "Core",
    );
    let preview = job.preview(&workspace).unwrap();
    assert_eq!(files(&root), before, "the preview wrote something");

    let rows: Vec<_> = preview
        .rows
        .iter()
        .map(|row| (row.line, row.name.as_str(), &row.outcome))
        .collect();
    assert_eq!(rows.len(), 4);
    assert_eq!(
        rows[0],
        (
            2,
            "new-1",
            &PreviewOutcome::Create {
                id: HostId::new("Core/Europe/Madrid/new-1.yaml")
            }
        )
    );
    assert_eq!(
        rows[1],
        (
            3,
            "core-r1",
            &PreviewOutcome::Exists {
                id: HostId::new("Core/core-r1.yaml")
            }
        )
    );
    assert!(
        matches!(rows[2].2, PreviewOutcome::Skip { .. }),
        "{:?}",
        rows[2]
    );
    assert!(
        matches!(rows[3].2, PreviewOutcome::Fail { .. }),
        "{:?}",
        rows[3]
    );
    assert_eq!(preview.new_folders, ["Core/Europe", "Core/Europe/Madrid"]);

    let host = preview.rows[0].host.as_ref().unwrap();
    assert_eq!(host.name, "new-1");
    assert_eq!(host.address, "10.1.1.1");
    assert_eq!(host.folder, "Core/Europe/Madrid");
}

// --- Folder paths ----------------------------------------------------------

#[test]
fn a_folder_path_column_creates_folders_under_the_target() {
    let (_temp, root, mut workspace) = workspace();
    let job = import(
        "name,address,path\n\
         mad-1,10.2.0.1,Europe/Madrid\n\
         mad-2,10.2.0.2,europe\\madrid\n\
         par-1,10.2.1.1,/Europe/Paris/\n\
         top-1,10.2.2.1,\n",
        vec![
            field(HostField::Name),
            field(HostField::Address),
            ColumnTarget::FolderPath,
        ],
        "Empty",
    );
    let report = job.run(&mut workspace, &[]).unwrap();
    assert_eq!(
        created(&report),
        [
            "Empty/Europe/Madrid/mad-1.yaml",
            "Empty/Europe/Madrid/mad-2.yaml",
            "Empty/Europe/Paris/par-1.yaml",
            "Empty/top-1.yaml",
        ]
    );
    assert_eq!(
        report.created_folders,
        ["Empty/Europe", "Empty/Europe/Madrid", "Empty/Europe/Paris"]
    );
    let all = files(&root);
    for file in [
        "Empty/Europe/",
        "Empty/Europe/Madrid/",
        "Empty/Europe/Madrid/mad-1.yaml",
        "Empty/Europe/Madrid/mad-2.yaml",
        "Empty/Europe/Paris/par-1.yaml",
        "Empty/top-1.yaml",
    ] {
        assert!(
            all.contains(&file.to_string()),
            "{file} missing from {all:?}"
        );
    }
    assert!(workspace.folder("Empty/Europe/Madrid").is_some());
}

#[test]
fn existing_folders_are_reused_ignoring_case() {
    let (_temp, root, mut workspace) = workspace();
    let job = import(
        "name,address,folder\nsw9,10.3.0.9,access\n",
        vec![
            field(HostField::Name),
            field(HostField::Address),
            ColumnTarget::FolderPath,
        ],
        "",
    );
    let report = job.run(&mut workspace, &[]).unwrap();
    assert_eq!(created(&report), ["Access/sw9.yaml"]);
    assert!(report.created_folders.is_empty());
    assert!(!files(&root).contains(&"access/".to_string()));
}

#[test]
fn a_folder_path_that_cannot_be_a_folder_fails_its_row() {
    let (_temp, root, mut workspace) = workspace();
    let before = files(&root);
    let job = import(
        "name,address,folder\nr1,10.0.0.9,Europe/_secret\nr2,10.0.0.8,a:b\n",
        vec![
            field(HostField::Name),
            field(HostField::Address),
            ColumnTarget::FolderPath,
        ],
        "",
    );
    let report = job.run(&mut workspace, &[]).unwrap();
    assert!(report.created.is_empty());
    assert_eq!(report.failed.len(), 2);
    assert!(report.created_folders.is_empty());
    assert_eq!(files(&root), before);
}

// --- The no-overwrite rule -------------------------------------------------

const CORE_R1: &str = "\
name: core-r1
address: 10.0.0.1
vendor: Arista
role: core
rack_unit: 12
tags:
- core
- dc1
custom:
  contract: ACME-1234
  owner: noc
port: 22
";

fn reimport_core_r1() -> CsvImport {
    import(
        "name,address,vendor,owner\n\
         CORE-R1,10.0.0.101,Cisco,ops\n\
         core-r2,10.0.0.102,Cisco,ops\n\
         core-r3,10.0.0.103,Cisco,ops\n",
        vec![
            field(HostField::Name),
            field(HostField::Address),
            field(HostField::Vendor),
            custom("owner"),
        ],
        "Core",
    )
}

#[test]
fn existing_hosts_are_skipped_without_confirmation() {
    let (_temp, root, mut workspace) = workspace();
    let core_r2 = read(&root, "Core/core-r2.yml");
    let report = reimport_core_r1().run(&mut workspace, &[]).unwrap();

    assert_eq!(read(&root, "Core/core-r1.yaml"), CORE_R1);
    assert_eq!(read(&root, "Core/core-r2.yml"), core_r2);
    assert_eq!(created(&report), ["Core/core-r3.yaml"]);
    assert!(report.updated.is_empty());
    let skipped: Vec<_> = report
        .skipped
        .iter()
        .map(|e| (e.line, e.host.clone().unwrap()))
        .collect();
    assert_eq!(
        skipped,
        [
            (Some(2), HostId::new("Core/core-r1.yaml")),
            (Some(3), HostId::new("Core/core-r2.yml")),
        ]
    );
    for entry in &report.skipped {
        let reason = entry.reason.as_deref().unwrap();
        assert!(reason.contains("already exists"), "{reason}");
    }
}

#[test]
fn a_confirmed_host_takes_the_imported_values_and_keeps_the_rest() {
    let (_temp, root, mut workspace) = workspace();
    let core_r2 = read(&root, "Core/core-r2.yml");
    let report = reimport_core_r1()
        .run(&mut workspace, &[HostId::new("Core/core-r1.yaml")])
        .unwrap();

    assert_eq!(
        read(&root, "Core/core-r1.yaml"),
        "name: core-r1\n\
         address: 10.0.0.101\n\
         vendor: Cisco\n\
         role: core\n\
         rack_unit: 12\n\
         tags:\n- core\n- dc1\n\
         custom:\n  contract: ACME-1234\n  owner: ops\n\
         port: 22\n"
    );
    // Not confirmed: untouched.
    assert_eq!(read(&root, "Core/core-r2.yml"), core_r2);
    let updated: Vec<_> = report.updated.iter().map(|e| e.host.clone()).collect();
    assert_eq!(updated, [Some(HostId::new("Core/core-r1.yaml"))]);
    assert_eq!(report.skipped.len(), 1);
    assert_eq!(created(&report), ["Core/core-r3.yaml"]);
}

#[test]
fn a_host_edited_after_the_preview_is_not_replaced_and_is_named_in_the_report() {
    let (_temp, root, mut workspace) = workspace();
    let job = reimport_core_r1();
    let preview = job.preview(&workspace).unwrap();
    assert!(matches!(
        preview.rows[0].outcome,
        PreviewOutcome::Exists { .. }
    ));
    // Someone edits the file in another program meanwhile (the watcher has
    // not reloaded the workspace yet).
    let edited = format!(
        "{}note: edited elsewhere
",
        read(&root, "Core/core-r1.yaml")
    );
    std::fs::write(root.join("Core/core-r1.yaml"), &edited).unwrap();

    let report = job
        .run(&mut workspace, &[HostId::new("Core/core-r1.yaml")])
        .unwrap();

    // Refused, and the edit is still there.
    assert_eq!(read(&root, "Core/core-r1.yaml"), edited);
    assert!(report.updated.is_empty(), "{report:?}");
    assert_eq!(report.failed.len(), 1, "{report:?}");
    let failed = &report.failed[0];
    assert_eq!(failed.host, Some(HostId::new("Core/core-r1.yaml")));
    assert_eq!(failed.line, Some(2));
    let reason = failed.reason.as_deref().unwrap();
    assert!(
        reason.contains("Core/core-r1.yaml") && reason.contains("was changed outside the app"),
        "{reason}"
    );
    // The new hosts of the same import are still created.
    assert_eq!(created(&report), ["Core/core-r3.yaml"]);

    // Once the workspace is read again, the same import replaces it.
    let mut workspace = Workspace::open(&root).unwrap();
    let report = job
        .run(&mut workspace, &[HostId::new("Core/core-r1.yaml")])
        .unwrap();
    assert_eq!(report.updated.len(), 1, "{report:?}");
    assert!(read(&root, "Core/core-r1.yaml").contains("note: edited elsewhere"));
}

#[test]
fn a_host_removed_after_the_preview_is_not_written_back_by_replace() {
    let (_temp, root, mut workspace) = workspace();
    let job = reimport_core_r1();
    job.preview(&workspace).unwrap();
    std::fs::remove_file(root.join("Core/core-r1.yaml")).unwrap();

    let report = job
        .run(&mut workspace, &[HostId::new("Core/core-r1.yaml")])
        .unwrap();

    assert!(!root.join("Core/core-r1.yaml").exists());
    assert!(report.updated.is_empty(), "{report:?}");
    assert_eq!(report.failed.len(), 1, "{report:?}");
    assert!(report.failed[0]
        .reason
        .as_deref()
        .unwrap()
        .contains("removed or moved"));
}

#[test]
fn a_host_named_in_its_file_counts_as_existing() {
    let (_temp, root) = fixture_copy("edit");
    std::fs::write(
        root.join("Access/router-1.yaml"),
        "name: R1\naddress: 10.0.0.9\n",
    )
    .unwrap();
    let mut workspace = Workspace::open(&root).unwrap();
    let job = import(
        "name,address\nr1,10.0.0.99\n",
        vec![field(HostField::Name), field(HostField::Address)],
        "Access",
    );
    let report = job.run(&mut workspace, &[]).unwrap();
    assert!(report.created.is_empty(), "{report:?}");
    assert_eq!(
        report.skipped[0].host,
        Some(HostId::new("Access/router-1.yaml"))
    );
    assert!(!root.join("Access/r1.yaml").exists());
}

#[test]
fn a_host_that_appears_after_the_preview_is_still_not_overwritten() {
    let (_temp, root, mut workspace) = workspace();
    let job = import(
        "name,address\nlate,10.0.0.50\n",
        vec![field(HostField::Name), field(HostField::Address)],
        "",
    );
    let preview = job.preview(&workspace).unwrap();
    assert!(matches!(
        preview.rows[0].outcome,
        PreviewOutcome::Create { .. }
    ));
    // Someone else adds it meanwhile (the watcher has not reloaded yet).
    std::fs::write(root.join("late.yml"), "address: 192.0.2.50\n").unwrap();

    let report = job.run(&mut workspace, &[]).unwrap();
    assert!(report.created.is_empty(), "{report:?}");
    assert_eq!(read(&root, "late.yml"), "address: 192.0.2.50\n");
    assert!(!root.join("late.yaml").exists());
    assert_eq!(report.skipped.len() + report.failed.len(), 1);
}

// --- The report ------------------------------------------------------------

#[test]
fn the_report_lists_created_skipped_and_failed_rows_with_reasons() {
    let (_temp, _root, mut workspace) = workspace();
    let job = import(
        "name,address,password\n\
         ok-1,10.5.0.1,hunter2\n\
         sw1,10.5.0.2,\n\
         no-address,,\n\
         ok-1,10.5.0.4,\n\
         bad/name,10.5.0.5,\n\
         extra,10.5.0.6,,surplus\n\
         ,,\n",
        vec![
            field(HostField::Name),
            field(HostField::Address),
            custom("password"),
        ],
        "Access",
    );
    let report = job.run(&mut workspace, &[]).unwrap();

    assert_eq!(created(&report), ["Access/ok-1.yaml"]);
    let skipped = entries(&report.skipped);
    // The password column, the existing host, the empty row.
    assert_eq!(skipped.len(), 3, "{skipped:?}");
    assert_eq!(skipped[0].0, None);
    assert_eq!(skipped[0].1, "password");
    assert!(skipped[0].2.as_deref().unwrap().contains("password"));
    assert_eq!((skipped[1].0, skipped[1].1.as_str()), (Some(3), "sw1"));
    assert_eq!(skipped[2].0, Some(8));

    let failed = entries(&report.failed);
    let lines: Vec<_> = failed.iter().map(|f| f.0).collect();
    assert_eq!(lines, [Some(4), Some(5), Some(6), Some(7)]);
    let reasons: Vec<_> = failed.iter().map(|f| f.2.clone().unwrap()).collect();
    assert!(reasons[0].contains("address"), "{}", reasons[0]);
    assert!(reasons[1].contains("row 2"), "{}", reasons[1]);
    assert!(reasons[2].contains("name"), "{}", reasons[2]);
    assert!(reasons[3].contains("values"), "{}", reasons[3]);
}

#[test]
fn passwords_are_never_written_whatever_the_mapping() {
    let (_temp, root, mut workspace) = workspace();
    let job = import(
        "name,address,enable secret,notes\nr1,10.6.0.1,s3cret,hello\n",
        vec![
            field(HostField::Name),
            field(HostField::Address),
            field(HostField::Description),
            custom("notes"),
        ],
        "",
    );
    let report = job.run(&mut workspace, &[]).unwrap();
    let text = read(&root, "r1.yaml");
    assert!(!text.contains("s3cret"), "{text}");
    assert_eq!(text, "address: 10.6.0.1\ncustom:\n  notes: hello\n");
    assert_eq!(entries(&report.skipped)[0].1, "enable secret");
}

#[test]
fn an_ignored_password_column_is_still_reported_as_skipped() {
    let (_temp, _root, mut workspace) = workspace();
    let job = import(
        "name,address,password,secret\nr1,10.6.0.2,hunter2,\n",
        vec![
            field(HostField::Name),
            field(HostField::Address),
            ColumnTarget::Ignore,
            ColumnTarget::Ignore,
        ],
        "",
    );
    let preview = job.preview(&workspace).unwrap();
    // Only columns that hold a password are mentioned.
    let columns: Vec<_> = preview.skipped_columns.iter().map(|c| &c.name).collect();
    assert_eq!(columns, ["password"]);
    let report = job.run(&mut workspace, &[]).unwrap();
    assert_eq!(entries(&report.skipped)[0].1, "password");
    assert_eq!(created(&report), ["r1.yaml"]);
}

#[test]
fn an_import_reloads_the_workspace_once() {
    let (_temp, _root, mut workspace) = workspace();
    let before = workspace.revision();
    let mut csv = String::from("name,address,folder\n");
    for i in 0..200 {
        csv.push_str(&format!(
            "bulk-{i},10.7.{}.{},Bulk/{}\n",
            i / 250,
            i % 250,
            i % 4
        ));
    }
    let job = import(
        &csv,
        vec![
            field(HostField::Name),
            field(HostField::Address),
            ColumnTarget::FolderPath,
        ],
        "",
    );
    let report = job.run(&mut workspace, &[]).unwrap();
    assert_eq!(report.created.len(), 200);
    assert_eq!(workspace.revision(), before + 1);
    assert_eq!(workspace.folder("Bulk").unwrap().host_count(), 200);
}

#[test]
fn an_import_that_writes_nothing_does_not_reload() {
    let (_temp, _root, mut workspace) = workspace();
    let before = workspace.revision();
    let job = import(
        "name,address\nsw1,10.0.0.1\n",
        vec![field(HostField::Name), field(HostField::Address)],
        "Access",
    );
    let report = job.run(&mut workspace, &[]).unwrap();
    assert_eq!(report.skipped.len(), 1);
    assert_eq!(workspace.revision(), before);
}

// --- Settings, port, profiles and jump host (#142) ------------------------

fn setting(setting: ImportSetting) -> ColumnTarget {
    ColumnTarget::Setting { setting }
}

#[test]
fn settings_are_suggested_from_their_headers() {
    let headers: Vec<String> = [
        "Name",
        "IP",
        "Protocol",
        "Port",
        "Jump host",
        "Environment",
        "Legacy crypto",
        "Terminal type",
        "Logging",
        "Username",
        "Serial port",
        "Baud rate",
        "Data bits",
        "Parity",
        "Stop bits",
        "Flow control",
        "Credentials",
        "Password",
    ]
    .map(String::from)
    .into();
    assert_eq!(
        suggest_mapping(&headers),
        [
            field(HostField::Name),
            field(HostField::Address),
            setting(ImportSetting::Protocol),
            setting(ImportSetting::Port),
            setting(ImportSetting::JumpHost),
            setting(ImportSetting::Environment),
            setting(ImportSetting::LegacyCrypto),
            setting(ImportSetting::TerminalType),
            setting(ImportSetting::Logging),
            ColumnTarget::Username,
            setting(ImportSetting::SerialPort),
            setting(ImportSetting::BaudRate),
            setting(ImportSetting::DataBits),
            setting(ImportSetting::Parity),
            setting(ImportSetting::StopBits),
            setting(ImportSetting::FlowControl),
            ColumnTarget::Ignore,
            ColumnTarget::Ignore,
        ]
    );
    // Others as before, and each setting once.
    let headers: Vec<String> = ["Port", "SSH port", "Env"].map(String::from).into();
    assert_eq!(
        suggest_mapping(&headers),
        [
            setting(ImportSetting::Port),
            custom("SSH port"),
            setting(ImportSetting::Environment)
        ]
    );
}

#[test]
fn every_setting_lands_in_the_host_file_as_the_app_writes_it() {
    let (_temp, root, mut workspace) = workspace();
    let job = import(
        "name,address,protocol,port,environment,legacy,term,logging\n\
         r1,192.0.2.1,SSH,2222,Production,yes,VT100,on\n\
         r2,192.0.2.2,telnet,2323,lab,No,,0\n",
        vec![
            field(HostField::Name),
            field(HostField::Address),
            setting(ImportSetting::Protocol),
            setting(ImportSetting::Port),
            setting(ImportSetting::Environment),
            setting(ImportSetting::LegacyCrypto),
            setting(ImportSetting::TerminalType),
            setting(ImportSetting::Logging),
        ],
        "Empty",
    );
    let report = job.run(&mut workspace, &[]).unwrap();
    assert!(report.failed.is_empty(), "{:?}", report.failed);
    assert_eq!(
        read(&root, "Empty/r1.yaml"),
        "address: 192.0.2.1\nprotocol: ssh\nport: 2222\nlegacy_crypto: true\nlogging: true\n\
         environment: production\nterminal_type: vt100\n"
    );
    // An empty cell sets nothing.
    assert_eq!(
        read(&root, "Empty/r2.yaml"),
        "address: 192.0.2.2\nprotocol: telnet\nport: 2323\nlegacy_crypto: false\nlogging: false\n\
         environment: lab\n"
    );
    let host = workspace
        .resolve_host(&HostId::new("Empty/r1.yaml"))
        .unwrap();
    assert_eq!(host.settings.port.map(|port| port.value), Some(2222));
}

#[test]
fn the_serial_settings_land_under_serial() {
    let (_temp, root, mut workspace) = workspace();
    let job = import(
        "name,address,protocol,serial port,baud,data bits,parity,stop bits,flow control\n\
         console,console,serial,COM3,115200,7,Even,2,Hardware\n",
        vec![
            field(HostField::Name),
            field(HostField::Address),
            setting(ImportSetting::Protocol),
            setting(ImportSetting::SerialPort),
            setting(ImportSetting::BaudRate),
            setting(ImportSetting::DataBits),
            setting(ImportSetting::Parity),
            setting(ImportSetting::StopBits),
            setting(ImportSetting::FlowControl),
        ],
        "Empty",
    );
    let report = job.run(&mut workspace, &[]).unwrap();
    assert!(report.failed.is_empty(), "{:?}", report.failed);
    assert_eq!(
        read(&root, "Empty/console.yaml"),
        "address: console\nprotocol: serial\nserial:\n  port: COM3\n  baud_rate: 115200\n  \
         data_bits: 7\n  parity: even\n  stop_bits: 2\n  flow_control: hardware\n"
    );
}

/// A value the app would refuse (a host file with it is a problem of the
/// file) is an error of its row, with the column's name; the other rows
/// import and nothing is written for the failed ones.
#[test]
fn a_value_the_app_would_refuse_fails_its_row_only() {
    let (_temp, root, mut workspace) = workspace();
    let before = files(&root);
    let job = import(
        "name,address,protocol,port,environment,logging,baud,serial port\n\
         ok,192.0.2.1,ssh,22,lab,yes,,\n\
         p1,192.0.2.2,,70000,,,,\n\
         p2,192.0.2.3,,0,,,,\n\
         p3,192.0.2.4,,ssh,,,,\n\
         pr,192.0.2.5,http,,,,,\n\
         env,192.0.2.6,,,prod,,,\n\
         log,192.0.2.7,,,,maybe,,\n\
         baud,192.0.2.8,,,,,0,\n\
         unc,192.0.2.9,,,,,,\\\\server\\share\n",
        vec![
            field(HostField::Name),
            field(HostField::Address),
            setting(ImportSetting::Protocol),
            setting(ImportSetting::Port),
            setting(ImportSetting::Environment),
            setting(ImportSetting::Logging),
            setting(ImportSetting::BaudRate),
            setting(ImportSetting::SerialPort),
        ],
        "Empty",
    );
    let report = job.run(&mut workspace, &[]).unwrap();
    assert_eq!(created(&report), ["Empty/ok.yaml"]);
    let reasons: Vec<(String, String)> = report
        .failed
        .iter()
        .map(|entry| (entry.name.clone(), entry.reason.clone().unwrap()))
        .collect();
    let reason = |name: &str| {
        reasons
            .iter()
            .find(|(n, _)| n == name)
            .unwrap_or_else(|| panic!("{name} did not fail: {reasons:?}"))
            .1
            .clone()
    };
    assert_eq!(reasons.len(), 8, "{reasons:?}");
    assert_eq!(
        reason("p1"),
        "column port: `port` must be a number from 1 to 65535"
    );
    assert!(
        reason("p2").starts_with("column port: "),
        "{}",
        reason("p2")
    );
    assert!(
        reason("p3").starts_with("column port: "),
        "{}",
        reason("p3")
    );
    assert_eq!(
        reason("pr"),
        "column protocol: `protocol` must be one of ssh, telnet, raw, serial"
    );
    assert!(
        reason("env").starts_with("column environment: "),
        "{}",
        reason("env")
    );
    assert_eq!(
        reason("log"),
        "column logging: `logging` must be true or false"
    );
    assert!(
        reason("baud").starts_with("column baud: "),
        "{}",
        reason("baud")
    );
    assert!(
        reason("unc").starts_with("column serial port: "),
        "{}",
        reason("unc")
    );
    let mut after = files(&root);
    after.retain(|f| f != "Empty/ok.yaml");
    assert_eq!(after, before);
}

#[test]
fn a_port_after_the_address_is_split_off_when_asked() {
    let (_temp, root, mut workspace) = workspace();
    let mut job = import(
        "name,address,port\n\
         r1,10.0.0.1:2222,\n\
         r2,10.0.0.2:2222,2222\n\
         r3,10.0.0.3:2222,22\n\
         r4,10.0.0.4:99999,\n\
         r5,10.0.0.5,2200\n\
         r6,2001:db8::6,\n\
         r7,10.0.0.7 8,\n",
        vec![
            field(HostField::Name),
            field(HostField::Address),
            setting(ImportSetting::Port),
        ],
        "Empty",
    );
    job.split_port = true;
    let report = job.run(&mut workspace, &[]).unwrap();
    assert_eq!(
        created(&report),
        [
            "Empty/r1.yaml",
            "Empty/r2.yaml",
            "Empty/r5.yaml",
            "Empty/r6.yaml"
        ]
    );
    assert_eq!(
        read(&root, "Empty/r1.yaml"),
        "address: 10.0.0.1\nport: 2222\n"
    );
    assert_eq!(
        read(&root, "Empty/r2.yaml"),
        "address: 10.0.0.2\nport: 2222\n"
    );
    assert_eq!(
        read(&root, "Empty/r5.yaml"),
        "address: 10.0.0.5\nport: 2200\n"
    );
    assert_eq!(read(&root, "Empty/r6.yaml"), "address: 2001:db8::6\n");
    let failed = entries(&report.failed);
    assert_eq!(
        failed.iter().map(|f| f.1.as_str()).collect::<Vec<_>>(),
        ["r3", "r4", "r7"]
    );
    assert_eq!(
        failed[0].2.as_deref(),
        Some("the address 10.0.0.3:2222 has port 2222 after it, but the Port column says 22")
    );
    assert_eq!(
        failed[1].2.as_deref(),
        Some("99999, after the address 10.0.0.4:99999, is not a port (1 to 65535)")
    );
    assert!(failed[2].2.as_deref().unwrap().contains("space"));
}

#[test]
fn a_row_named_by_its_address_is_named_without_the_split_port() {
    let (_temp, root, mut workspace) = workspace();
    let mut job = import("ip\n10.0.0.1:2222\n", vec![field(HostField::Address)], "");
    job.split_port = true;
    let report = job.run(&mut workspace, &[]).unwrap();
    assert_eq!(created(&report), ["10.0.0.1.yaml"]);
    assert_eq!(
        read(&root, "10.0.0.1.yaml"),
        "address: 10.0.0.1\nport: 2222\n"
    );
}

#[test]
fn a_username_column_proposes_one_profile_per_username_and_the_user_names_them() {
    let (_temp, root, mut workspace) = workspace();
    let csv = "name,address,user,password\n\
               r1,192.0.2.1,admin,hunter2\n\
               r2,192.0.2.2,netops,hunter3\n\
               r3,192.0.2.3,admin,hunter2\n\
               r4,192.0.2.4,,\n\
               r5,192.0.2.5,guest,x\n\
               r6,bad address,admin,hunter2\n";
    let mapping = suggest_mapping(&table(csv).headers);
    assert_eq!(mapping[2], ColumnTarget::Username);
    let mut job = import(csv, mapping, "Empty");

    // The proposal: distinct usernames of the rows that will be written, in
    // the order of the file; rows without one give none.
    let preview = job.preview(&workspace).unwrap();
    let proposed: Vec<_> = preview
        .proposed_profiles
        .iter()
        .map(|p| (p.username.as_str(), p.suggested_name.as_str(), p.rows))
        .collect();
    assert_eq!(
        proposed,
        [
            ("admin", "admin", 2),
            ("netops", "netops", 1),
            ("guest", "guest", 1)
        ]
    );

    // The user names two of them; guest gets no profile.
    job.profiles = vec![
        ProfileChoice {
            username: "admin".into(),
            name: "lab-admin".into(),
            login: None,
        },
        ProfileChoice {
            username: "netops".into(),
            name: "  ".into(),
            login: None,
        },
    ];
    let report = job.run(&mut workspace, &[]).unwrap();
    assert_eq!(report.created.len(), 5);
    assert_eq!(
        read(&root, "Empty/r1.yaml"),
        "address: 192.0.2.1\ncredential_profile: lab-admin\n"
    );
    assert_eq!(read(&root, "Empty/r2.yaml"), "address: 192.0.2.2\n");
    assert_eq!(
        read(&root, "Empty/r3.yaml"),
        "address: 192.0.2.3\ncredential_profile: lab-admin\n"
    );
    assert_eq!(read(&root, "Empty/r5.yaml"), "address: 192.0.2.5\n");
    // What the user has to set up, since an import stores no password: the
    // profile, the username it was proposed for and how many hosts use it.
    assert_eq!(
        report
            .profiles
            .iter()
            .map(|p| (p.name.as_str(), p.username.as_str(), p.hosts))
            .collect::<Vec<_>>(),
        [("lab-admin", "admin", 2)]
    );
    // No password, and no username, in any file.
    for file in files(&root) {
        if file.ends_with(".yaml") {
            let text = read(&root, &file);
            assert!(!text.contains("hunter"), "{file}");
            for word in ["username", "netops", "guest"] {
                assert!(!text.contains(word), "{file}: {word}");
            }
        }
    }
    assert!(report.skipped.iter().any(|e| e.name == "password"));
}

#[test]
fn a_profile_column_names_the_profile_and_an_invalid_name_fails_its_row() {
    let (_temp, root, mut workspace) = workspace();
    let job = import(
        "name,address,credential profile\n\
         r1,192.0.2.1,lab-admin\n\
         r2,192.0.2.2,\n\
         r3,192.0.2.3,bad\u{7}name\n",
        vec![
            field(HostField::Name),
            field(HostField::Address),
            setting(ImportSetting::CredentialProfile),
        ],
        "Empty",
    );
    let report = job.run(&mut workspace, &[]).unwrap();
    assert_eq!(created(&report), ["Empty/r1.yaml", "Empty/r2.yaml"]);
    assert_eq!(
        read(&root, "Empty/r1.yaml"),
        "address: 192.0.2.1\ncredential_profile: lab-admin\n"
    );
    assert_eq!(report.failed.len(), 1);
    assert!(report.failed[0]
        .reason
        .as_deref()
        .unwrap()
        .contains("control characters"));
}

#[test]
fn a_jump_host_names_a_host_of_the_workspace_or_of_the_file() {
    let (_temp, root, mut workspace) = workspace();
    let job = import(
        "name,address,jump host\n\
         bastion,192.0.2.1,\n\
         by-name,192.0.2.2,sw1\n\
         by-id,192.0.2.3,Core/core-r1.yaml\n\
         in-file,192.0.2.4,BASTION\n\
         in-file-id,192.0.2.5,Empty/bastion.yaml\n\
         lost,192.0.2.6,nowhere\n\
         self,192.0.2.7,self\n",
        vec![
            field(HostField::Name),
            field(HostField::Address),
            setting(ImportSetting::JumpHost),
        ],
        "Empty",
    );
    let report = job.run(&mut workspace, &[]).unwrap();
    assert_eq!(
        created(&report),
        [
            "Empty/bastion.yaml",
            "Empty/by-name.yaml",
            "Empty/by-id.yaml",
            "Empty/in-file.yaml",
            "Empty/in-file-id.yaml"
        ]
    );
    assert_eq!(
        read(&root, "Empty/by-name.yaml"),
        "address: 192.0.2.2\njump_host: Access/sw1.yaml\n"
    );
    assert_eq!(
        read(&root, "Empty/by-id.yaml"),
        "address: 192.0.2.3\njump_host: Core/core-r1.yaml\n"
    );
    assert_eq!(
        read(&root, "Empty/in-file.yaml"),
        "address: 192.0.2.4\njump_host: Empty/bastion.yaml\n"
    );
    assert_eq!(
        read(&root, "Empty/in-file-id.yaml"),
        "address: 192.0.2.5\njump_host: Empty/bastion.yaml\n"
    );
    let failed = entries(&report.failed);
    assert_eq!(failed.len(), 2);
    assert!(failed[0]
        .2
        .as_deref()
        .unwrap()
        .starts_with("jump host nowhere"));
    assert_eq!(
        failed[1].2.as_deref(),
        Some("the jump host self is the host itself")
    );
    // The chain works as connecting would need it.
    let host = workspace
        .resolve_host(&HostId::new("Empty/in-file.yaml"))
        .unwrap();
    assert_eq!(workspace.jump_chain(&host).unwrap().len(), 1);
}

#[test]
fn a_confirmed_existing_host_takes_the_settings_of_its_row_and_keeps_the_rest() {
    let (_temp, root, mut workspace) = workspace();
    let job = import(
        "name,address,port,environment\ncore-r1,10.0.0.1,2200,\n",
        vec![
            field(HostField::Name),
            field(HostField::Address),
            setting(ImportSetting::Port),
            setting(ImportSetting::Environment),
        ],
        "Core",
    );
    let report = job
        .run(&mut workspace, &[HostId::new("Core/core-r1.yaml")])
        .unwrap();
    assert_eq!(report.updated.len(), 1);
    let text = read(&root, "Core/core-r1.yaml");
    assert!(text.contains("port: 2200\n"), "{text}");
    assert!(text.contains("vendor: Arista\n"), "{text}");
    assert!(!text.contains("environment"), "{text}");
}

#[test]
fn settings_columns_are_mapped_once_and_the_username_does_not_mix_with_the_profile() {
    let (_temp, _root, workspace) = workspace();
    let twice = import(
        "a,b,c\n1,2,3\n",
        vec![
            field(HostField::Address),
            setting(ImportSetting::Port),
            setting(ImportSetting::Port),
        ],
        "",
    );
    assert_eq!(
        twice.preview(&workspace).unwrap_err().to_string(),
        "more than one column is mapped to port"
    );
    let users = import(
        "a,b,c\n1,2,3\n",
        vec![
            field(HostField::Address),
            ColumnTarget::Username,
            ColumnTarget::Username,
        ],
        "",
    );
    assert_eq!(
        users.preview(&workspace).unwrap_err().to_string(),
        "more than one column is mapped to the username"
    );
    let both = import(
        "a,b,c\n1,2,3\n",
        vec![
            field(HostField::Address),
            ColumnTarget::Username,
            setting(ImportSetting::CredentialProfile),
        ],
        "",
    );
    assert!(matches!(
        both.preview(&workspace).unwrap_err(),
        MappingError::UsernameAndProfile
    ));
}

#[test]
fn a_row_that_fails_to_find_its_jump_host_leaves_no_new_folder() {
    let (_temp, root, mut workspace) = workspace();
    let job = import(
        "name,address,folder,jump host\n\
         lost,192.0.2.1,Brand/New,nowhere\n\
         fine,192.0.2.2,Other/Dir,sw1\n",
        vec![
            field(HostField::Name),
            field(HostField::Address),
            ColumnTarget::FolderPath,
            setting(ImportSetting::JumpHost),
        ],
        "Empty",
    );
    let preview = job.preview(&workspace).unwrap();
    assert_eq!(preview.new_folders, ["Empty/Other", "Empty/Other/Dir"]);
    let report = job.run(&mut workspace, &[]).unwrap();
    assert_eq!(report.created_folders, ["Empty/Other", "Empty/Other/Dir"]);
    assert!(!root.join("Empty/Brand").exists());
}

// --- The review of #204: profile names and jump hosts that fail -----------

fn choice(username: &str, name: &str) -> ProfileChoice {
    ProfileChoice {
        username: username.into(),
        name: name.into(),
        login: None,
    }
}

fn users_import(users: &[&str]) -> CsvImport {
    let mut csv = String::from("name,address,user\n");
    for (index, user) in users.iter().enumerate() {
        csv.push_str(&format!("h{index},192.0.2.{},{user}\n", index + 1));
    }
    import(
        &csv,
        vec![
            field(HostField::Name),
            field(HostField::Address),
            ColumnTarget::Username,
        ],
        "Empty",
    )
}

fn outcome_kinds(preview: &enodix_core::import::csv::ImportPreview) -> Vec<&'static str> {
    preview
        .rows
        .iter()
        .map(|row| match row.outcome {
            PreviewOutcome::Create { .. } => "create",
            PreviewOutcome::Fail { .. } => "fail",
            _ => "other",
        })
        .collect()
}

#[test]
fn suggested_profile_names_are_one_name_ignoring_case_so_no_two_usernames_share_one() {
    let (_temp, _root, workspace) = workspace();
    let job = users_import(&["admin", "Admin", "ADMIN", "ops"]);
    let preview = job.preview(&workspace).unwrap();
    let suggested: Vec<&str> = preview
        .proposed_profiles
        .iter()
        .map(|p| p.suggested_name.as_str())
        .collect();
    assert_eq!(suggested, ["admin", "Admin-2", "ADMIN-3", "ops"]);
    assert!(preview
        .proposed_profiles
        .iter()
        .all(|p| p.problem.is_none()));
}

#[test]
fn two_usernames_cannot_choose_the_same_profile_and_their_rows_fail_saying_so() {
    let (_temp, root, mut workspace) = workspace();
    let mut job = users_import(&["admin", "netops", "ops"]);
    // The same name, and the same ignoring case.
    job.profiles = vec![
        choice("admin", "shared"),
        choice("netops", "SHARED"),
        choice("ops", "ops"),
    ];
    let preview = job.preview(&workspace).unwrap();
    let problems: Vec<(&str, bool)> = preview
        .proposed_profiles
        .iter()
        .map(|p| (p.username.as_str(), p.problem.is_some()))
        .collect();
    assert_eq!(
        problems,
        [("admin", true), ("netops", true), ("ops", false)]
    );
    assert!(preview.proposed_profiles[0]
        .problem
        .as_deref()
        .unwrap()
        .contains("also chosen for user netops"));
    assert_eq!(outcome_kinds(&preview), ["fail", "fail", "create"]);

    let report = job.run(&mut workspace, &[]).unwrap();
    assert_eq!(created(&report), ["Empty/h2.yaml"]);
    assert_eq!(report.failed.len(), 2);
    assert_eq!(
        report
            .profiles
            .iter()
            .map(|p| (p.name.as_str(), p.username.as_str()))
            .collect::<Vec<_>>(),
        [("ops", "ops")]
    );
    assert!(!root.join("Empty/h0.yaml").exists());

    // Resolved: each has its own.
    job.profiles = vec![choice("admin", "shared"), choice("netops", "shared-2")];
    let preview = job.preview(&workspace).unwrap();
    assert!(preview
        .proposed_profiles
        .iter()
        .all(|p| p.problem.is_none()));
}

#[test]
fn a_chosen_name_may_be_an_existing_profile_only_for_its_own_username() {
    let (_temp, _root, mut workspace) = workspace();
    let mut job = users_import(&["admin", "root"]);
    job.existing_profiles = vec![
        ExistingProfile {
            name: "Admin".into(),
            username: "admin".into(),
        },
        ExistingProfile {
            name: "ROOT".into(),
            username: "someone".into(),
        },
    ];
    // Suggestions keep clear of profiles that log in as another user.
    let preview = job.preview(&workspace).unwrap();
    let suggested: Vec<&str> = preview
        .proposed_profiles
        .iter()
        .map(|p| p.suggested_name.as_str())
        .collect();
    assert_eq!(suggested, ["admin", "root-2"]);

    job.profiles = vec![choice("admin", "admin"), choice("root", "root")];
    let preview = job.preview(&workspace).unwrap();
    // admin: an existing profile of admin, nothing to set up. root: taken.
    assert!(preview.proposed_profiles[0].exists);
    assert!(preview.proposed_profiles[0].problem.is_none());
    assert!(!preview.proposed_profiles[1].exists);
    assert_eq!(
        preview.proposed_profiles[1].problem.as_deref(),
        Some("a profile called ROOT already exists for user someone: choose another name, or none")
    );
    let report = job.run(&mut workspace, &[]).unwrap();
    assert_eq!(created(&report), ["Empty/h0.yaml"]);
    assert_eq!(report.failed.len(), 1);
    // The existing profile is used, and it is not asked to be set up.
    assert!(report.profiles.is_empty(), "{:?}", report.profiles);
}

#[test]
fn a_row_whose_jump_host_is_a_row_that_fails_fails_too() {
    let (_temp, root, mut workspace) = workspace();
    let job = import(
        "name,address,jump host\n\
         tochained,10.0.0.9,lost\n\
         lost,10.0.0.10,nowhere\n\
         deeper,10.0.0.11,tochained\n\
         fine,10.0.0.12,sw1\n",
        vec![
            field(HostField::Name),
            field(HostField::Address),
            setting(ImportSetting::JumpHost),
        ],
        "Empty",
    );
    let preview = job.preview(&workspace).unwrap();
    assert_eq!(outcome_kinds(&preview), ["fail", "fail", "fail", "create"]);
    let report = job.run(&mut workspace, &[]).unwrap();
    assert_eq!(created(&report), ["Empty/fine.yaml"]);
    let failed = entries(&report.failed);
    assert_eq!(failed.len(), 3);
    assert!(failed[0]
        .2
        .as_deref()
        .unwrap()
        .contains("a host of the file that is not imported"));
    assert!(!root.join("Empty/tochained.yaml").exists());
    assert!(!root.join("Empty/deeper.yaml").exists());
}

#[test]
fn jump_hosts_that_loop_among_the_rows_fail_those_rows() {
    let (_temp, root, mut workspace) = workspace();
    let job = import(
        "name,address,jump host\n\
         a,10.0.0.1,b\n\
         b,10.0.0.2,c\n\
         c,10.0.0.3,a\n\
         d,10.0.0.4,a\n\
         e,10.0.0.5,sw1\n",
        vec![
            field(HostField::Name),
            field(HostField::Address),
            setting(ImportSetting::JumpHost),
        ],
        "Empty",
    );
    let report = job.run(&mut workspace, &[]).unwrap();
    // The three in the loop, and d, which goes through them.
    assert_eq!(created(&report), ["Empty/e.yaml"]);
    let failed = entries(&report.failed);
    assert_eq!(failed.len(), 4);
    assert!(failed[0]
        .2
        .as_deref()
        .unwrap()
        .starts_with("the jump hosts form a loop: a → b → c → a"));
    assert!(!root.join("Empty/d.yaml").exists());
}

/// A workspace of `files`, opened.
fn workspace_of(files: &[(&str, &str)]) -> (TempDir, std::path::PathBuf, Workspace) {
    let temp = TempDir::new().unwrap();
    let root = temp.path().join("ws");
    for (path, text) in files {
        let file = root.join(path);
        std::fs::create_dir_all(file.parent().unwrap()).unwrap();
        std::fs::write(file, text).unwrap();
    }
    let workspace = Workspace::open(&root).unwrap();
    (temp, root, workspace)
}

fn with_jump_hosts(rows: &str, target: &str) -> CsvImport {
    import(
        &format!("name,address,jump host\n{rows}"),
        vec![
            field(HostField::Name),
            field(HostField::Address),
            setting(ImportSetting::JumpHost),
        ],
        target,
    )
}

fn loops(reason: Option<&String>) -> bool {
    reason.is_some_and(|reason| reason.starts_with("the jump hosts form a loop: "))
}

#[test]
fn jump_hosts_that_loop_among_replaced_hosts_fail_those_rows() {
    let (_temp, root, mut workspace) = workspace_of(&[
        ("a.yaml", "address: 10.0.0.1\n"),
        ("b.yaml", "address: 10.0.0.2\n"),
    ]);
    let job = with_jump_hosts(
        "a,10.0.0.1,b.yaml\nb,10.0.0.2,a.yaml\nc,10.0.0.3,a.yaml\n",
        "",
    );
    let replace = [HostId::new("a.yaml"), HostId::new("b.yaml")];
    let report = job.run(&mut workspace, &replace).unwrap();
    let failed = entries(&report.failed);
    assert_eq!(failed.len(), 2, "{failed:?}");
    assert!(
        failed.iter().all(|entry| loops(entry.2.as_ref())),
        "{failed:?}"
    );
    // c goes through a as it stays: reached directly.
    assert_eq!(created(&report), ["c.yaml"]);
    assert_eq!(read(&root, "a.yaml"), "address: 10.0.0.1\n");
    assert_eq!(read(&root, "b.yaml"), "address: 10.0.0.2\n");
}

#[test]
fn a_loop_through_a_host_that_is_not_in_the_file_fails_the_row() {
    // x goes through r already; n would be reached through its folder's x.
    let (_temp, root, mut workspace) = workspace_of(&[
        ("r.yaml", "address: 10.0.0.1\n"),
        ("x.yaml", "address: 10.0.0.2\njump_host: r.yaml\n"),
        ("Site/_folder.yaml", "jump_host: x.yaml\n"),
    ]);
    let replace = [HostId::new("r.yaml")];
    let job = with_jump_hosts("r,10.0.0.1,x.yaml\n", "");
    let report = job.run(&mut workspace, &replace).unwrap();
    let failed = entries(&report.failed);
    assert_eq!(failed.len(), 1, "{failed:?}");
    assert!(loops(failed[0].2.as_ref()), "{failed:?}");
    assert_eq!(read(&root, "r.yaml"), "address: 10.0.0.1\n");

    // A way through a host of the workspace that does not come back is fine.
    let job = with_jump_hosts("n,10.0.0.3,x.yaml\n", "Site");
    let report = job.run(&mut workspace, &[]).unwrap();
    assert_eq!(created(&report), ["Site/n.yaml"]);
}

#[test]
fn a_loop_through_a_jump_host_given_by_name_fails_the_row() {
    // b keeps its jump host, as its cell is empty.
    let (_temp, root, mut workspace) = workspace_of(&[
        ("a.yaml", "address: 10.0.0.1\n"),
        ("b.yaml", "address: 10.0.0.2\njump_host: a.yaml\n"),
    ]);
    let job = with_jump_hosts("a,10.0.0.1,b\nb,10.0.0.2,\n", "");
    let replace = [HostId::new("a.yaml"), HostId::new("b.yaml")];
    let report = job.run(&mut workspace, &replace).unwrap();
    let failed = entries(&report.failed);
    assert_eq!(failed.len(), 1, "{failed:?}");
    assert!(loops(failed[0].2.as_ref()), "{failed:?}");
    assert_eq!(read(&root, "a.yaml"), "address: 10.0.0.1\n");
}

#[test]
fn a_loop_through_a_host_that_is_not_confirmed_fails_the_row() {
    // With both rows written there is no loop; with b's alone there is.
    let (_temp, root, mut workspace) = workspace_of(&[
        ("a.yaml", "address: 10.0.0.1\njump_host: b.yaml\n"),
        ("b.yaml", "address: 10.0.0.2\n"),
        ("c.yaml", "address: 10.0.0.3\n"),
    ]);
    let job = with_jump_hosts("a,10.0.0.1,c.yaml\nb,10.0.0.2,a.yaml\n", "");
    let report = job.run(&mut workspace, &[HostId::new("b.yaml")]).unwrap();
    let failed = entries(&report.failed);
    assert_eq!(failed.len(), 1, "{failed:?}");
    assert!(loops(failed[0].2.as_ref()), "{failed:?}");
    assert_eq!(read(&root, "b.yaml"), "address: 10.0.0.2\n");

    let replace = [HostId::new("a.yaml"), HostId::new("b.yaml")];
    let report = job.run(&mut workspace, &replace).unwrap();
    assert!(report.failed.is_empty());
    assert!(read(&root, "b.yaml").contains("jump_host: a.yaml"));
}

#[test]
fn two_rows_that_are_one_host_of_the_workspace_fail_the_second() {
    let (_temp, root, mut workspace) =
        workspace_of(&[("sw1.yaml", "name: core\naddress: 10.0.0.1\n")]);
    let job = import(
        "name,address\nsw1,10.0.0.8\ncore,10.0.0.9\n",
        vec![field(HostField::Name), field(HostField::Address)],
        "",
    );
    let report = job.run(&mut workspace, &[HostId::new("sw1.yaml")]).unwrap();
    assert_eq!(report.updated.len(), 1);
    assert_eq!(
        entries(&report.failed),
        [(
            Some(3),
            "core".to_string(),
            Some("sw1 is the same host, sw1.yaml: keep one of them".to_string())
        )]
    );
    assert_eq!(read(&root, "sw1.yaml"), "name: core\naddress: 10.0.0.8\n");
}

#[test]
fn a_credential_profile_header_is_a_profile_not_a_secret() {
    let headers: Vec<String> = ["Credential profile", "Credentials"]
        .map(String::from)
        .into();
    assert_eq!(
        suggest_mapping(&headers),
        [
            setting(ImportSetting::CredentialProfile),
            ColumnTarget::Ignore
        ]
    );
}

#[test]
fn a_file_with_a_username_and_a_credential_profile_header_suggests_the_first_only() {
    let headers: Vec<String> = ["Username", "Credential profile"].map(String::from).into();
    assert_eq!(
        suggest_mapping(&headers),
        [ColumnTarget::Username, custom("Credential profile")]
    );
    let headers: Vec<String> = ["Credential profile", "Username"].map(String::from).into();
    assert_eq!(
        suggest_mapping(&headers),
        [
            setting(ImportSetting::CredentialProfile),
            custom("Username")
        ]
    );
}

#[test]
fn the_error_for_a_username_and_a_profile_column_reads_as_one_line() {
    let (_temp, _root, workspace) = workspace();
    let job = import(
        "a,b,c\n1,2,3\n",
        vec![
            field(HostField::Address),
            ColumnTarget::Username,
            setting(ImportSetting::CredentialProfile),
        ],
        "",
    );
    assert_eq!(
        job.preview(&workspace).unwrap_err().to_string(),
        "a column is mapped to the username and another to the credential profile: choose \
         one, as the username column proposes the profiles"
    );
}

#[test]
fn a_bracketed_ipv6_address_with_a_port_is_split_when_asked() {
    let (_temp, root, mut workspace) = workspace();
    let mut job = import(
        "name,address\nv6,[2001:db8::1]:830\nplain,2001:db8::2\n",
        vec![field(HostField::Name), field(HostField::Address)],
        "Empty",
    );
    job.split_port = true;
    let report = job.run(&mut workspace, &[]).unwrap();
    assert_eq!(created(&report), ["Empty/v6.yaml", "Empty/plain.yaml"]);
    assert_eq!(
        read(&root, "Empty/v6.yaml"),
        "address: 2001:db8::1\nport: 830\n"
    );
    assert_eq!(read(&root, "Empty/plain.yaml"), "address: 2001:db8::2\n");
}

// --- A large file does not stall the app (the workspace lock is held while
// the preview is planned) -------------------------------------------------

/// Jump hosts and profiles of thousands of rows are planned in time that
/// grows with the rows: a chain that ends at a missing host (every row
/// fails, one pass each when it was repeated), a loop, a tree under one
/// bastion, and a username for each row. The bound is generous (a debug
/// build on a slow machine takes about a tenth of it).
#[test]
fn thousands_of_rows_with_jump_hosts_and_usernames_are_planned_quickly() {
    use std::time::{Duration, Instant};

    const ROWS: usize = 4000;
    let (_temp, _root, workspace) = workspace();
    let mapping = || {
        vec![
            field(HostField::Name),
            field(HostField::Address),
            setting(ImportSetting::JumpHost),
            ColumnTarget::Username,
        ]
    };
    let file = |jump: &dyn Fn(usize) -> String| {
        let mut csv = String::from("name,address,jump host,user\n");
        for row in 0..ROWS {
            csv.push_str(&format!(
                "h{row},10.{}.{}.{},{},user{row}\n",
                row / 65536,
                (row / 256) % 256,
                row % 256,
                jump(row)
            ));
        }
        csv
    };
    let timed = |csv: String| {
        let started = Instant::now();
        let preview = import(&csv, mapping(), "Empty")
            .preview(&workspace)
            .unwrap();
        (preview, started.elapsed())
    };
    let bound = Duration::from_secs(20);

    // h0 -> h1 -> ... -> missing: every row fails.
    let (preview, took) = timed(file(&|row| {
        if row + 1 < ROWS {
            format!("h{}", row + 1)
        } else {
            "missing".into()
        }
    }));
    assert!(took < bound, "a chain took {took:?}");
    assert!(preview
        .rows
        .iter()
        .all(|row| matches!(row.outcome, PreviewOutcome::Fail { .. })));

    // One loop through every row.
    let (preview, took) = timed(file(&|row| format!("h{}", (row + 1) % ROWS)));
    assert!(took < bound, "a loop took {took:?}");
    assert!(preview
        .rows
        .iter()
        .all(|row| matches!(row.outcome, PreviewOutcome::Fail { .. })));

    // A bastion and everything else behind it, or behind the host before it
    // (chains of any length that end well).
    let (preview, took) = timed(file(&|row| match row {
        0 => String::new(),
        row if row % 2 == 0 => "h0".into(),
        row => format!("h{}", row - 1),
    }));
    assert!(took < bound, "a tree took {took:?}");
    assert_eq!(preview.rows.len(), ROWS);
    assert!(preview
        .rows
        .iter()
        .all(|row| matches!(row.outcome, PreviewOutcome::Create { .. })));
    assert_eq!(preview.proposed_profiles.len(), ROWS);
}

/// A loop through a whole file names itself once, shortly: no reason lists
/// the rows of the loop, so what goes to the window grows with the rows and
/// no faster (it was every host of the loop in every row of it).
#[test]
fn a_loop_through_twenty_thousand_rows_gives_short_reasons_and_a_small_preview() {
    const ROWS: usize = 20_000;
    let (_temp, _root, mut workspace) = workspace();
    let mut csv = String::from("name,address,jump host\n");
    for row in 0..ROWS {
        csv.push_str(&format!(
            "host-with-a-longish-name-{row},10.{}.{}.{},host-with-a-longish-name-{}\n",
            row / 65536,
            (row / 256) % 256,
            row % 256,
            (row + 1) % ROWS
        ));
    }
    let job = import(
        &csv,
        vec![
            field(HostField::Name),
            field(HostField::Address),
            setting(ImportSetting::JumpHost),
        ],
        "Empty",
    );
    let preview = job.preview(&workspace).unwrap();
    let sent = serde_json::to_string(&preview).unwrap().len();
    let longest = preview
        .rows
        .iter()
        .map(|row| match &row.outcome {
            PreviewOutcome::Fail { reason } => reason.chars().count(),
            _ => 0,
        })
        .max()
        .unwrap();
    assert!(longest <= 300, "a reason of {longest} characters");
    // About 250 bytes a row; 1 KiB a row is a wide margin and 20 MB in all.
    assert!(
        sent < ROWS * 1024,
        "the preview of {ROWS} rows is {sent} bytes"
    );
    let first = match &preview.rows[0].outcome {
        PreviewOutcome::Fail { reason } => reason.clone(),
        other => panic!("{other:?}"),
    };
    assert!(
        first.starts_with(
            "the jump hosts form a loop of 20000 hosts: host-with-a-longish-name-0 → "
        ),
        "{first}"
    );
    assert!(first.ends_with(" and 19996 more"), "{first}");

    let report = job.run(&mut workspace, &[]).unwrap();
    assert_eq!(report.failed.len(), ROWS);
    let sent = serde_json::to_string(&report).unwrap().len();
    assert!(sent < ROWS * 1024, "the report is {sent} bytes");
}

/// Reasons never list other rows or an unbounded value: a very long name or
/// value is cut.
#[test]
fn a_reason_is_never_longer_than_the_cap() {
    let (_temp, _root, workspace) = workspace();
    let long = "x".repeat(5000);
    let job = import(
        &format!("name,address,protocol\nok,192.0.2.1,{long}\n"),
        vec![
            field(HostField::Name),
            field(HostField::Address),
            setting(ImportSetting::Protocol),
        ],
        "Empty",
    );
    let preview = job.preview(&workspace).unwrap();
    match &preview.rows[0].outcome {
        PreviewOutcome::Fail { reason } => {
            assert!(reason.chars().count() <= 300, "{}", reason.len());
        }
        other => panic!("{other:?}"),
    }
}

// --- Whole host files (#412) -----------------------------------------------

#[test]
fn an_imported_host_file_is_never_seen_part_written() {
    // #412: each new host is written whole beside its file, then put in
    // place. A reader that keeps reading the folder during the import (the
    // watcher, another window, the headless binary) never finds one of them
    // empty or cut short.
    let (_temp, root, mut workspace) = workspace();
    let folder = root.join("Empty");
    let done = std::sync::Arc::new(std::sync::atomic::AtomicBool::new(false));
    let reader = {
        let folder = folder.clone();
        let done = done.clone();
        std::thread::spawn(move || {
            // Each host is read as soon as its file is there, the moment a
            // file written in place is most likely still empty.
            let mut seen = Vec::new();
            for n in 0..200 {
                let name = format!("edge-{n}.yaml");
                loop {
                    if let Ok(text) = std::fs::read_to_string(folder.join(&name)) {
                        seen.push((name, text));
                        break;
                    }
                    if done.load(std::sync::atomic::Ordering::Relaxed) {
                        return seen;
                    }
                }
            }
            seen
        })
    };
    let mut csv = String::from("name,address,vendor,owner\n");
    for n in 0..200 {
        csv.push_str(&format!("edge-{n},192.0.2.{},Juniper,noc\n", n % 250));
    }
    let job = import(
        &csv,
        vec![
            field(HostField::Name),
            field(HostField::Address),
            field(HostField::Vendor),
            custom("owner"),
        ],
        "Empty",
    );
    let report = job.run(&mut workspace, &[]).unwrap();
    done.store(true, std::sync::atomic::Ordering::Relaxed);
    let seen = reader.join().unwrap();
    assert_eq!(report.created.len(), 200, "{report:?}");
    assert!(!seen.is_empty(), "the reader saw no host file");
    for (name, text) in seen {
        assert!(
            text.starts_with("address: 192.0.2.")
                && text.ends_with("vendor: Juniper\ncustom:\n  owner: noc\n"),
            "{name} was read as {text:?}"
        );
    }
}

#[test]
fn a_host_whose_file_cannot_be_written_fails_its_row_and_leaves_nothing() {
    // #412: when a new host's file cannot be written, its row fails and
    // nothing of it is left beside the other hosts; the next row imports.
    let (_temp, root, mut workspace) = workspace();
    // A folder where the file is first written makes that write fail.
    std::fs::create_dir(root.join("Empty/.r1.yaml.tmp")).unwrap();
    let job = import(
        "name,address\nr1,10.0.0.1\nr2,10.0.0.2\n",
        vec![field(HostField::Name), field(HostField::Address)],
        "Empty",
    );
    let report = job.run(&mut workspace, &[]).unwrap();
    assert_eq!(created(&report), ["Empty/r2.yaml"]);
    assert_eq!(report.failed.len(), 1, "{report:?}");
    assert_eq!(report.failed[0].name, "r1");
    assert!(!root.join("Empty/r1.yaml").exists());
    assert!(workspace.host(&HostId::new("Empty/r1.yaml")).is_none());
    assert_eq!(read(&root, "Empty/r2.yaml"), "address: 10.0.0.2\n");
    assert_eq!(
        files(&root)
            .into_iter()
            .filter(|f| f.starts_with("Empty/"))
            .collect::<Vec<_>>(),
        [
            "Empty/",
            "Empty/.gitkeep",
            "Empty/.r1.yaml.tmp/",
            "Empty/r2.yaml"
        ]
    );
}

#[test]
fn a_file_of_very_many_values_is_refused() {
    let commas = ",".repeat(12_000_000);
    let refused = CsvTable::parse(commas.as_bytes()).unwrap_err().to_string();
    assert!(refused.contains("too many values"), "{refused}");
    let temp = TempDir::new().unwrap();
    let path = temp.path().join("large.csv");
    let file = std::fs::File::create(&path).unwrap();
    file.set_len(65 * 1024 * 1024).unwrap();
    let refused = CsvTable::read(&path).unwrap_err().to_string();
    assert!(refused.contains("larger than 64 MiB"), "{refused}");
}

#[test]
fn usernames_that_differ_only_in_case_get_names_of_their_own_at_once() {
    let started = std::time::Instant::now();
    let word = "administratorofall";
    let rows: String = (0..50_000)
        .map(|n| {
            let user: String = word
                .char_indices()
                .map(|(at, c)| match n >> at & 1 {
                    1 => c.to_ascii_uppercase(),
                    _ => c,
                })
                .collect();
            format!("10.0.0.1,h{n},{user}\n")
        })
        .collect();
    let table = CsvTable::parse(format!("address,name,username\n{rows}").as_bytes()).unwrap();
    let mapping = suggest_mapping(&table.headers);
    let (_temp, _root, workspace) = workspace();
    let preview = CsvImport::new(table, mapping, "")
        .preview(&workspace)
        .unwrap();
    let proposed = &preview.proposed_profiles;
    assert_eq!(proposed.len(), 50_000);
    assert_eq!(proposed[0].suggested_name, word);
    assert!(proposed[49_999].suggested_name.ends_with("-50000"));
    let took = started.elapsed();
    assert!(took.as_secs() < 60, "{took:?}");
}

/// A cell of several lines gives a value of one: a snippet would press Enter
/// at each.
#[test]
fn a_value_of_several_lines_is_put_on_one() {
    let (_temp, root, mut workspace) = workspace();
    let import = import(
        "name,address,notes\nr1,10.0.0.1,\"first\r\nsecond\n\nthird\rlast\"\n",
        vec![
            field(HostField::Name),
            field(HostField::Address),
            custom("notes"),
        ],
        "",
    );
    import.run(&mut workspace, &[]).unwrap();
    assert!(read(&root, "r1.yaml").contains("notes: first second third last"));
}

#[test]
fn names_of_everyday_writing_come_back_and_folders_that_are_there_are_used() {
    let (_temp, root, _) = workspace();
    let odd = "Lab\u{200B}";
    std::fs::create_dir(root.join(odd)).unwrap();
    let workspace = Workspace::open(&root).unwrap();
    let cloud = "\u{2601}\u{FE0F} Cloud";
    let persian = "\u{0645}\u{06CC}\u{200C}\u{062E}\u{0648}\u{0627}\u{0647}\u{0645}";
    let csv = format!(
        "name,address,folder\n{persian},10.0.0.1,{cloud}\nr2,10.0.0.2,{odd}\n\
         r3,10.0.0.3,New\u{200B}\ncore1\u{200B},10.0.0.4,\n"
    );
    let table = CsvTable::parse(csv.as_bytes()).unwrap();
    let mapping = suggest_mapping(&table.headers);
    let preview = CsvImport::new(table, mapping, "")
        .preview(&workspace)
        .unwrap();
    let folder = |at: usize| {
        preview.rows[at]
            .host
            .as_ref()
            .map(|host| host.folder.as_str())
    };
    assert_eq!(folder(0), Some(cloud));
    assert_eq!(folder(1), Some(odd));
    assert_eq!(folder(2), None);
    assert_eq!(folder(3), None);
    assert_eq!(preview.new_folders, [cloud]);
}
