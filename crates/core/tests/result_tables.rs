//! What a job's hosts answered, as one table: the templates shipped, the
//! workspace's own, and what is said of the hosts that have none.

use std::fs;
use std::path::Path;

use enodix_core::credentials::{
    CredentialProfile, CredentialStore, MemoryStore, ProfileAuth, Profiles,
};
use enodix_core::job::results::RunStore;
use enodix_core::job::{self, HostState, JobEvent, JobReport, JobStep, JobTarget};
use enodix_core::tables::{cell_text, table_csv, CommandTable, RunTables, TablePlan};
use enodix_core::workspace::Workspace;
use tempfile::TempDir;

fn sample(name: &str) -> String {
    let folder = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/device-output");
    fs::read_to_string(folder.join(name)).unwrap()
}

/// A run kept in a folder of its own, of hosts `(name, platform, output)`.
struct Kept {
    _temp: TempDir,
    workspace: Workspace,
    store: RunStore,
    run: String,
}

impl Kept {
    fn new(hosts: &[(&str, &str, String)], files: &[(&str, &str)]) -> Self {
        let temp = TempDir::new().unwrap();
        let root = temp.path().join("workspace");
        fs::create_dir_all(root.join("_templates")).unwrap();
        fs::write(root.join("_snippets.yaml"), "show: show version\n").unwrap();
        for (name, platform, _) in hosts {
            // Nothing connects to it.
            let text =
                format!("address: 192.0.2.1\ncredential_profile: lab\nplatform: {platform}\n");
            fs::write(root.join(format!("{name}.yaml")), text).unwrap();
        }
        for (name, text) in files {
            fs::write(root.join(name), text).unwrap();
        }
        let mut workspace = Workspace::open(&root).unwrap();
        workspace.ensure_id().unwrap();
        let step = JobStep::Snippet {
            name: "show".into(),
            answers: Default::default(),
            carry_on: false,
        };
        let target = JobTarget::Folder { path: "".into() };
        let logins = MemoryStore::new();
        let login = CredentialProfile {
            name: "lab".into(),
            username: "netops".into(),
            auth: ProfileAuth::Password {
                password: "lab".into(),
            },
            enable_secret: None,
        };
        logins.put(&workspace.credential_scope(), &login).unwrap();
        let profiles = Profiles::new(&logins, &workspace);
        let plan = job::plan(&workspace, &profiles, &target, &step).unwrap();
        assert_eq!(plan.hosts.len(), hosts.len(), "{:?}", plan.skipped);
        let store = RunStore::new(temp.path().join("runs"));
        let id = workspace.id().unwrap();
        let mut recorder = store.begin(id, &target, &plan).unwrap();
        for host in &plan.hosts {
            let (.., output) = hosts.iter().find(|(name, ..)| *name == host.name).unwrap();
            let of = host.id.clone();
            let text = output.clone();
            let events = [
                JobEvent::Output {
                    host: of.clone(),
                    text,
                },
                JobEvent::State {
                    host: of,
                    state: HostState::Done,
                },
            ];
            for event in &events {
                recorder.record(event).unwrap();
            }
        }
        let report = JobReport {
            hosts: Vec::new(),
            file: None,
            logins: Vec::new(),
        };
        recorder.record(&JobEvent::Finished(report)).unwrap();
        let run = recorder.id().to_string();
        drop(recorder);
        Self {
            _temp: temp,
            workspace,
            store,
            run,
        }
    }

    fn tables(&self, command: Option<&str>) -> RunTables {
        self.most(command, usize::MAX)
    }

    fn most(&self, command: Option<&str>, most: usize) -> RunTables {
        let run = self.store.run(self.workspace.id().unwrap(), &self.run);
        let plan = TablePlan::new(&self.workspace, run.unwrap());
        plan.read(&self.store, command, most).unwrap()
    }
}

/// `answers` as a device called `prompt` shows them.
fn session(prompt: &str, answers: &[(&str, &str)]) -> String {
    let mut text = String::from("Welcome to the lab\n");
    for (command, answer) in answers {
        text += &format!("{prompt}{command}\n{answer}");
        if !answer.ends_with('\n') {
            text.push('\n');
        }
    }
    text + prompt
}

/// `table` as texts: its header, then its rows with the host in front.
fn grid(table: &CommandTable) -> Vec<Vec<String>> {
    let mut header = vec!["host".to_string()];
    header.extend(table.columns.iter().cloned());
    let rows = table.rows.iter().map(|row| {
        let mut cells = vec![row.name.clone()];
        cells.extend(row.cells.iter().map(cell_text));
        cells
    });
    std::iter::once(header).chain(rows).collect()
}

const PORTS: &str = "\
Interface                  IP-Address      OK? Method Status                Protocol
Gi0/1                      10.0.0.1        YES NVRAM  up                    up
Gi0/2                      unassigned      YES NVRAM  administratively down down
";

#[test]
fn show_version_of_four_platforms_is_one_table_with_shared_columns() {
    let kept = Kept::new(
        &[
            // However it was typed.
            (
                "a-ios",
                "ios",
                session("sw1#", &[("sh ver", &sample("ios-show-version.txt"))]),
            ),
            (
                "b-nxos",
                "nxos",
                session(
                    "n9k# ",
                    &[("show version", &sample("nxos-show-version.txt"))],
                ),
            ),
            (
                "c-eos",
                "eos",
                session(
                    "veos>",
                    &[("show version", &sample("eos-show-version.txt"))],
                ),
            ),
            (
                "d-junos",
                "junos",
                session(
                    "ops@ex1> ",
                    &[("show version | no-more", &sample("junos-show-version.txt"))],
                ),
            ),
        ],
        &[],
    );
    let found = kept.tables(None);
    assert_eq!(found.commands.len(), 1);
    assert_eq!(
        (found.commands[0].name.as_str(), found.commands[0].hosts),
        ("show version", 4)
    );
    let table = found.table.unwrap();
    assert!(table.without.is_empty(), "{:?}", table.without);
    let grid = grid(&table);
    assert_eq!(
        grid[0][..5],
        ["host", "model", "version", "serial", "uptime"]
    );
    let first: Vec<&[String]> = grid[1..].iter().map(|row| &row[..5]).collect();
    assert_eq!(
        first,
        [
            [
                "a-ios",
                "WS-C4948E",
                "12.2(54)SG1",
                "CAT1451S15C",
                "2 years, 31 weeks, 6 days, 9 hours, 55 minutes"
            ],
            [
                "b-nxos",
                "C9396PX",
                "6.1(2)I3(1)",
                "SAL1819S6LU",
                "123 day(s), 5 hour(s), 15 minute(s), 19 second(s)"
            ],
            ["c-eos", "vEOS", "4.14.7M", "", "1 hour and 5 minutes"],
            ["d-junos", "ex4550-32f", "13.2X51-D35.3", "", ""],
        ]
    );
    // Junos's forty columns of packages are named, not shown.
    assert!(table.empty_columns.contains(&"redis_version".to_string()));
}

#[test]
fn each_command_has_its_table_and_what_has_none_is_said() {
    let output = session(
        "sw1#",
        &[
            ("terminal length 0", ""),
            ("sh ip int br", PORTS),
            ("show nothing known", "% Invalid\n"),
            ("show version | include uptime", "sw1 uptime is 1 week\n"),
            ("show module", &sample("ios-show-module.txt")),
        ],
    );
    let kept = Kept::new(&[("sw1", "ios", output)], &[]);
    let found = kept.tables(None);
    let names: Vec<&str> = found.commands.iter().map(|c| c.name.as_str()).collect();
    assert_eq!(names, ["show ip interface brief", "show module"]);
    // enodix turned the pages off, not the user.
    let typed: Vec<&str> = found.untabled.iter().map(|c| c.typed.as_str()).collect();
    assert_eq!(
        typed,
        [
            "show nothing known",
            // A part of an output is not what the template is for.
            "show version | include uptime",
        ]
    );
    assert_eq!(
        grid(found.table.as_ref().unwrap())[1..],
        [
            ["sw1", "Gi0/1", "10.0.0.1", "up", "up"],
            [
                "sw1",
                "Gi0/2",
                "unassigned",
                "administratively down",
                "down"
            ],
        ]
    );
    // Four templates that make one table.
    let modules = kept.tables(Some("show module")).table.unwrap();
    assert!(modules.columns.len() > 8, "{:?}", modules.columns);
    let cut = kept.most(None, 1).table.unwrap();
    assert_eq!((cut.rows.len(), cut.more), (1, 1));
}

#[test]
fn a_host_without_a_table_says_why() {
    let ports = |more: &str| session("sw#", &[("show ports", &format!("{PORTS}{more}"))]);
    let cut = ports("");
    let cut = cut.trim_end_matches("sw#").to_string();
    let mut kept = Kept::new(
        &[
            ("a", "ios", ports("")),
            ("b", "ios", ports("something new\n")),
            ("c", "ios", cut),
            ("d", "ios", ports("")),
            ("e", "ios", "nothing at all".into()),
            (
                "f",
                "srlinux",
                session("A:srl1# ", &[("show version", "x\n")]),
            ),
        ],
        &[(
            "_templates/ios_show_ports.textfsm",
            "Value PORT (Gi\\S+)\n\nStart\n  ^Interface\n  ^${PORT}\\s -> Record\n  ^. -> Error\n",
        )],
    );
    fs::remove_file(kept.workspace.root().join("d.yaml")).unwrap();
    kept.workspace = Workspace::open(kept.workspace.root()).unwrap();
    let found = kept.tables(None);
    let said = |without: &[enodix_core::tables::WithoutTable]| -> Vec<(String, String)> {
        let said = without.iter().map(|w| (w.name.clone(), w.reason.clone()));
        said.collect()
    };
    let table = found.table.unwrap();
    assert_eq!(table.rows.len(), 2);
    assert_eq!(
        said(&table.without),
        [
            (
                "b".into(),
                "your template ios_show_ports.textfsm does not know line 6 of its output".into()
            ),
            ("c".into(), "its answer was cut off".into()),
            (
                "f".into(),
                "it was sent no command that has this table".into()
            ),
        ] as [(String, String); 3]
    );
    assert_eq!(
        said(&found.unread),
        [
            (
                "d".into(),
                "it is no longer in the workspace, so its platform is not known".into()
            ),
            ("e".into(), "it answered no command".into()),
        ] as [(String, String); 2]
    );
    assert_eq!(found.untabled[0].typed, "show version");
}

/// What the lab found with real devices: some have no template, and some
/// print what the one of ntc-templates was not written for.
#[test]
fn hosts_that_no_shipped_template_fits_are_named_under_the_table() {
    let ports = |prompt: &str| session(prompt, &[("Show  ip int brief", PORTS)]);
    let routes = "\nVRF: default\nSource Codes:\n       C - connected, S - static\n\n";
    let version = "Hostname: j1\nModel: ptx10001-36mr\nJunos: 25.4R1-EVO\nYocto: 4.0.22\n";
    let hosts = [
        ("a", "ios", ports("a#")),
        ("b", "srlinux", ports("A:b# ")),
        ("c", "frr", ports("c# ")),
        ("d", "ios", session("d#", &[("show version", "x\n")])),
        ("e", "eos", session("e#", &[("show ip route", routes)])),
        (
            "f",
            "junos",
            session("lab@f> ", &[("show version", version)]),
        ),
    ];
    let kept = Kept::new(&hosts, &[]);
    let said = |command: &str| -> Vec<(String, String)> {
        let table = kept.tables(Some(command)).table.unwrap();
        let without = table.without.into_iter();
        without.map(|w| (w.name, w.reason)).collect()
    };
    let none = |host: &str, platform: &str| {
        let why = "there is no template for this command on its platform";
        (host.to_string(), format!("{why}, {platform}"))
    };
    let brief = said("show ip interface brief");
    assert_eq!(brief[..2], [none("b", "srlinux"), none("c", "frr")]);
    let unsent: Vec<&str> = brief[2..].iter().map(|(_, why)| why.as_str()).collect();
    assert_eq!(unsent, ["it was not sent this command"; 3]);

    let unknown = |line: usize| {
        format!(
            "ntc-templates has no template for output in this form: \
             the one it has does not know line {line}"
        )
    };
    assert!(said("show ip route").contains(&("e".into(), unknown(5))));
    assert!(said("show version").contains(&("f".into(), unknown(6))));

    let untabled = kept.tables(None).untabled;
    assert_eq!(untabled[0].typed, "Show  ip int brief");
    assert_eq!(untabled[0].hosts, ["b", "c"]);
}

#[test]
fn a_short_command_has_the_table_of_the_command_it_is_short_for() {
    let output = session("r1#", &[("sh ip bgp su", "% BGP not active\n")]);
    let found = Kept::new(&[("r1", "ios", output)], &[]).tables(None);
    assert_eq!(found.commands[0].name, "show ip bgp summary");
    // Brief or breakout: a guess would read it with the wrong template.
    let output = session("n1#", &[("sh int br", "x\n"), ("show version", "x\n")]);
    let found = Kept::new(&[("n1", "nxos", output)], &[]).tables(None);
    assert_eq!(found.commands.len(), 1);
    assert_eq!(found.untabled[0].typed, "sh int br");
    assert!(found.untabled[0].unclear);
}

const UPTIME: &str = "Value UP (.+)\n\nStart\n  ^\\S+ uptime is ${UP} -> Record\n";

#[test]
fn templates_of_the_workspace_come_first() {
    let output = session(
        "sw1#",
        &[
            ("show version | include uptime", "sw1 uptime is 1 week\n"),
            ("show version", "sw1 uptime is 2 weeks\n"),
            ("sh my thing", "sw1 uptime is 3 weeks\n"),
        ],
    );
    let hosts = [("sw1", "ios", output)];
    let kept = Kept::new(
        &hosts,
        &[
            // By its name, by that of a shipped one, and by the index.
            ("_templates/ios_show_version_include_uptime.textfsm", UPTIME),
            ("_templates/cisco_ios_show_version.textfsm", UPTIME),
            ("_templates/thing.textfsm", UPTIME),
            (
                "_templates/index",
                "# mine\nTemplate, Hostname, Platform, Command\n\n\
                 thing.textfsm, sw.*, ios, sh[[ow]] my th[[ing]]\n",
            ),
        ],
    );
    let found = kept.tables(None);
    let names: Vec<&str> = found.commands.iter().map(|c| c.name.as_str()).collect();
    assert_eq!(
        names,
        ["show version include uptime", "show version", "thing"]
    );
    for (name, up) in names.iter().zip(["1 week", "2 weeks", "3 weeks"]) {
        let table = kept.tables(Some(name)).table.unwrap();
        assert_eq!(grid(&table), [["host", "up"], ["sw1", up]]);
    }

    let broken = Kept::new(
        &hosts,
        &[("_templates/cisco_ios_show_version.textfsm", "Value UP .+\n")],
    );
    let table = broken.tables(None).table.unwrap();
    assert_eq!(
        table.without[0].reason,
        "the template cisco_ios_show_version.textfsm cannot be used: line 1: the pattern `.+` is \
         not in brackets"
    );
}

#[cfg(unix)]
#[test]
fn a_template_that_is_a_link_is_not_followed() {
    let output = session("sw1#", &[("show version", "x\n")]);
    let kept = Kept::new(&[("sw1", "ios", output)], &[]);
    let link = kept
        .workspace
        .root()
        .join("_templates/ios_show_version.textfsm");
    std::os::unix::fs::symlink("/etc/passwd", link).unwrap();
    let table = kept.tables(None).table.unwrap();
    assert!(table.without[0]
        .reason
        .ends_with("it is not a file of its own"));
}

#[test]
fn a_table_is_saved_for_a_spreadsheet() {
    let output = |ports: &str| session("sw#", &[("show ip interface brief", ports)]);
    let kept = Kept::new(
        &[
            ("a", "ios", output(&PORTS.replace("Gi0/2", "=1+1"))),
            ("b", "ios", output("what\n")),
        ],
        &[],
    );
    let table = kept.tables(None).table.unwrap();
    let csv = table_csv(&table);
    let lines: Vec<&str> = csv.trim_start_matches('\u{feff}').lines().collect();
    assert_eq!(
        lines,
        [
            "host,interface,ip_address,status,proto,no table",
            "a.yaml,Gi0/1,10.0.0.1,up,up,",
            "a.yaml,'=1+1,unassigned,administratively down,down,",
            "b.yaml,,,,,its answer has nothing that the template looks for",
        ]
    );
}

#[test]
fn a_device_that_prints_its_own_prompt_is_still_read_in_time() {
    let mut output = String::new();
    for n in 0..60_000 {
        output.push_str(&format!("r1#word{n}\n"));
    }
    output.push_str("r1#\n");
    let lab = Kept::new(&[("r1", "ios", output)], &[]);
    let begun = std::time::Instant::now();
    let tables = lab.tables(None);
    assert!(begun.elapsed() < std::time::Duration::from_secs(60));
    assert_eq!(tables.untabled.len(), 5_000);
    assert_eq!(tables.unread.len(), 1, "{:?}", tables.unread);
}

#[test]
fn an_index_whose_patterns_are_too_large_is_said() {
    let rows = r"mine.textfsm, .*, cisco_ios, \w{99}".to_string() + "\n";
    let lab = Kept::new(
        &[("r1", "ios", session("r1#", &[("show clock", "12:00")]))],
        &[("_templates/index", &rows.repeat(200))],
    );
    let problems = lab.tables(None).problems;
    assert!(
        problems
            .iter()
            .any(|p| p.contains("patterns are too large")),
        "{problems:?}"
    );
}
