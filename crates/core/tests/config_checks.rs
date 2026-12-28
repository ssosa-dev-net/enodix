//! Configuration checks: the rules of the checks file, and what they find in
//! the newest kept backup of each host, through the core's public API.

use std::fs;
use std::path::Path;

use enodix_core::checks::{
    example_rules, report_csv, rule_problem, CheckException, CheckPart, CheckPlan, CheckReport,
    CheckRule, CheckScope, HostResult, Outcome, MAX_FINDINGS,
};
use enodix_core::configs::ConfigStore;
use enodix_core::job::JobTarget;
use enodix_core::workspace::{EditError, EntryNow, HostId, Workspace, CHECKS_FILE};
use tempfile::TempDir;

const IOS: &str = "\
hostname mad-acc-3
!
interface GigabitEthernet1/0/1
 switchport mode access
 spanning-tree bpduguard enable
!
interface GigabitEthernet1/0/7
 switchport mode access
!
interface GigabitEthernet1/0/8
 switchport mode access
 shutdown
!
interface GigabitEthernet1/0/48
 switchport mode trunk
!
ntp server 10.0.0.1 prefer
ntp server vrf MGMT 192.0.2.50
!
line con 0
line vty 0 4
 transport input ssh
line vty 5 15
 transport input telnet ssh
!
end
";

const JUNOS: &str = "\
set version 23.2R1
set system host-name ex-1
set system services ssh
set system ntp server 10.0.0.1
set system ntp server 10.0.0.2 version 4
";

/// A workspace with one host per platform, and the backups of some.
struct Lab {
    temp: TempDir,
    configs: ConfigStore,
}

impl Lab {
    fn new(checks: &str) -> Self {
        let temp = TempDir::new().unwrap();
        let lab = Self {
            configs: ConfigStore::new(temp.path().join("configs")),
            temp,
        };
        for (file, text) in [
            ("_workspace.yaml", "id: lab\n"),
            ("_filters.yaml", "Switches:\n  tags: [switch]\n"),
            (
                "Madrid/acc-3.yaml",
                "address: 10.0.0.3\nplatform: cisco_ios\ntags: [switch]\n",
            ),
            ("Madrid/ex-1.yaml", "address: 10.0.0.4\nplatform: junos\n"),
            ("Paris/new.yaml", "address: 10.0.0.5\nplatform: ios\n"),
            ("Paris/odd.yaml", "address: 10.0.0.6\n"),
        ] {
            write(&lab.root(), file, text);
        }
        write(&lab.root(), CHECKS_FILE, checks);
        lab.back_up("Madrid/acc-3.yaml", IOS);
        lab.back_up("Madrid/ex-1.yaml", JUNOS);
        lab
    }

    fn root(&self) -> std::path::PathBuf {
        self.temp.path().join("workspace")
    }

    fn back_up(&self, host: &str, text: &str) {
        self.configs
            .save("lab", &HostId::new(host), text, None)
            .unwrap();
    }

    fn open(&self) -> Workspace {
        let workspace = Workspace::open(self.root()).unwrap();
        assert!(
            workspace.problems().is_empty(),
            "{:?}",
            workspace.problems()
        );
        workspace
    }

    fn check(&self) -> CheckReport {
        let workspace = self.open();
        CheckPlan::new(&workspace, workspace.check_rules(), None).run(&self.configs)
    }

    /// `text` as the backup of an `ios` host, checked by one rule made of
    /// `part`.
    fn found(part: &str, text: &str) -> HostResult {
        let lab = Self::new(&format!("Rule:\n  ios:\n{part}"));
        lab.back_up("Paris/new.yaml", text);
        result(&lab.check(), "Rule", "Paris/new.yaml").clone()
    }
}

fn write(root: &Path, file: &str, text: &str) {
    let path = root.join(file);
    fs::create_dir_all(path.parent().unwrap()).unwrap();
    fs::write(path, text).unwrap();
}

fn result<'a>(report: &'a CheckReport, rule: &str, host: &str) -> &'a HostResult {
    let rule = report.rules.iter().find(|r| r.rule == rule).unwrap();
    let mut results = rule.results.iter();
    results.find(|r| r.host.as_str() == host).unwrap()
}

/// What `result` found, each with its line.
fn findings(result: &HostResult) -> Vec<(Option<usize>, &str)> {
    let findings = result.findings.iter();
    findings.map(|f| (f.line, f.message.as_str())).collect()
}

const NTP: &str = "\
NTP servers:
  why: Clocks must agree
  ios:
    must_have:
      - ntp server * 10.0.0.1 *
      - ntp server * 10.0.0.2 *
    nothing_else: ntp server *
  junos:
    must_have:
      - set system ntp server 10.0.0.1 *
      - set system ntp server 10.0.0.2 *
    nothing_else: set system ntp server *
";

#[test]
fn a_rule_asks_each_platform_in_its_own_commands() {
    let report = Lab::new(NTP).check();

    let switch = result(&report, "NTP servers", "Madrid/acc-3.yaml");
    assert_eq!(switch.outcome, Outcome::Failed);
    assert_eq!(
        findings(switch),
        [
            (None, "missing `ntp server * 10.0.0.2 *`"),
            (
                Some(18),
                "not one of those asked for: `ntp server vrf MGMT 192.0.2.50`"
            ),
        ]
    );
    let junos = result(&report, "NTP servers", "Madrid/ex-1.yaml");
    assert_eq!(junos.outcome, Outcome::Passed);
    assert_eq!(findings(junos), []);
    assert!(report.failed());
    assert_eq!(report.rules[0].why, "Clocks must agree");
}

#[test]
fn what_was_not_looked_at_never_counts_as_passed() {
    let report = Lab::new(&format!(
        "{NTP}No finger:\n  junos: {{must_not_have: set system services finger}}\n"
    ))
    .check();

    for (rule, host, why) in [
        ("NTP servers", "Paris/new.yaml", "it has no backup yet"),
        ("NTP servers", "Paris/odd.yaml", "it has no platform set"),
        (
            "No finger",
            "Madrid/acc-3.yaml",
            "the rule says nothing for ios",
        ),
    ] {
        let result = result(&report, rule, host);
        assert_eq!(result.outcome, Outcome::NotChecked, "{host}");
        assert_eq!(result.reason.as_deref(), Some(why), "{host}");
    }
    let rule = &report.rules[0];
    let counted = [Outcome::Passed, Outcome::Failed, Outcome::NotChecked].map(|o| rule.count(o));
    assert_eq!(counted, [1, 1, 2]);
    // The backup each was checked by, for its age.
    let backups: Vec<&str> = report.backups.iter().map(|b| b.host.as_str()).collect();
    assert_eq!(backups, ["Madrid/acc-3.yaml", "Madrid/ex-1.yaml"]);
}

#[test]
fn each_block_is_checked_by_itself() {
    let report = Lab::new(
        "\
SSH only:
  ios: {each: line vty *, must_have: transport input ssh}
BPDU guard:
  ios:
    each: interface *
    when: switchport mode access
    unless: shutdown
    must_have: spanning-tree bpduguard enable
No telnet:
  ios: {each: line vty *, must_not_have: transport input * telnet *}
Tunnels:
  ios: {each: interface Tunnel*, must_have: ip mtu 1400}
",
    )
    .check();
    let host = "Madrid/acc-3.yaml";

    assert_eq!(
        findings(result(&report, "SSH only", host)),
        [(Some(23), "line vty 5 15: missing `transport input ssh`")]
    );
    assert_eq!(
        findings(result(&report, "BPDU guard", host)),
        [(
            Some(7),
            "interface GigabitEthernet1/0/7: missing `spanning-tree bpduguard enable`"
        )]
    );
    assert_eq!(
        findings(result(&report, "No telnet", host)),
        [(
            Some(24),
            "line vty 5 15: must not have `transport input telnet ssh`"
        )]
    );
    // Nothing to look at is not the same as nothing wrong.
    let tunnels = result(&report, "Tunnels", host);
    assert_eq!(tunnels.outcome, Outcome::NotChecked);
    assert_eq!(
        tunnels.reason.as_deref(),
        Some("it has no `interface Tunnel*` that the rule is about")
    );
}

#[test]
fn a_block_inside_another_ends_where_its_indentation_does() {
    let bgp = "\
router bgp 65000
 bgp log-neighbor-changes
 !
 address-family ipv4
  neighbor 10.0.0.1 activate

  neighbor 10.0.0.1 maximum-prefix 100
 exit-address-family
 !
 address-family ipv6
  neighbor 2001:db8::1 activate
 exit-address-family
end
";
    let part = "    each: address-family *\n    must_have: neighbor * maximum-prefix *\n";
    let found = Lab::found(part, bgp);
    assert_eq!(
        findings(&found),
        [(
            Some(10),
            "address-family ipv6: missing `neighbor * maximum-prefix *`"
        )]
    );
    let part = "    each: router bgp *\n    must_have: neighbor 2001:db8::1 activate\n";
    assert_eq!(Lab::found(part, bgp).outcome, Outcome::Passed);
}

#[test]
fn a_pattern_matches_a_whole_line_word_by_word() {
    for (pattern, line, matches) in [
        ("ntp server 10.0.0.1", "ntp server 10.0.0.1", true),
        ("ntp server 10.0.0.1", "ntp server 10.0.0.10", false),
        ("ntp server 10.0.0.1", "ntp server 10.0.0.1 prefer", false),
        ("ntp server 10.0.0.1 *", "ntp server 10.0.0.1", true),
        ("ntp server 10.0.0.1 *", "ntp server 10.0.0.1 prefer", true),
        ("ntp server 10.0.0.1 *", "ntp server 10.0.0.10", false),
        ("ntp * 10.0.0.1", "ntp server vrf MGMT 10.0.0.1", true),
        ("NTP  Server 10.0.0.1", "  ntp server   10.0.0.1  ", true),
        ("interface Gi*0/1", "interface Gi1/0/1", true),
        ("interface Gi*0/1", "interface Gi1/0/11", false),
        ("a * b * c", "a x b y b z c", true),
        ("a * b * c", "a x b y b z", false),
        ("*", "anything at all", true),
        // Nothing else in it means more than itself.
        (
            "snmp-server community x.y RO",
            "snmp-server community xzy RO",
            false,
        ),
        ("ip host a(b[c 10.0.0.1", "ip host a(b[c 10.0.0.1", true),
    ] {
        let part = format!("    must_have: {pattern:?}\n");
        let found = Lab::found(&part, &format!("hostname r1\n{line}\nend\n"));
        let expected = if matches {
            Outcome::Passed
        } else {
            Outcome::Failed
        };
        assert_eq!(found.outcome, expected, "{pattern:?} on {line:?}");
    }
}

#[test]
fn a_pattern_full_of_stars_takes_no_time() {
    let part = format!("    must_not_have: {:?}\n", "* a ".repeat(200) + "b");
    let text = "a ".repeat(5000) + "\n";
    let start = std::time::Instant::now();
    assert_eq!(Lab::found(&part, &text).outcome, Outcome::Passed);
    assert!(start.elapsed().as_secs() < 20, "{:?}", start.elapsed());
}

#[test]
fn a_junos_line_that_is_deactivated_is_not_there() {
    let lab = Lab::new(
        "\
NTP:
  junos: {must_have: set system ntp server 10.0.0.1 *}
Telnet:
  junos: {must_not_have: set system services telnet *}
Blocks:
  junos: {each: set system *, must_have: x}
",
    );
    let host = "Madrid/ex-1.yaml";
    let text = format!(
        "{JUNOS}set system services telnet connection-limit 5\n\
         deactivate system services telnet\ndeactivate system ntp\n"
    );
    lab.back_up(host, &text);
    let report = lab.check();

    assert_eq!(result(&report, "NTP", host).outcome, Outcome::Failed);
    assert_eq!(result(&report, "Telnet", host).outcome, Outcome::Passed);
    // Every line stands alone there: `each` would find nothing below any.
    let blocks = result(&report, "Blocks", host);
    assert_eq!(blocks.outcome, Outcome::NotChecked);
    assert!(blocks.reason.as_ref().unwrap().contains("no blocks"));
}

/// A device decides how long its lines are.
#[test]
fn a_very_long_line_among_deactivated_ones_takes_no_time() {
    let lab = Lab::new("Telnet:\n  junos: {must_not_have: set system services telnet *}\n");
    let host = "Madrid/ex-1.yaml";
    let text = format!(
        "{JUNOS}deactivate x\nset{}\nset system services telnet\ndeactivate system services\n",
        " a".repeat(100_000)
    );
    lab.back_up(host, &text);
    let start = std::time::Instant::now();
    let report = lab.check();
    assert_eq!(result(&report, "Telnet", host).outcome, Outcome::Passed);
    assert!(start.elapsed().as_secs() < 20, "{:?}", start.elapsed());
}

#[test]
fn a_rule_is_for_a_folder_or_a_saved_filter_and_makes_exceptions() {
    let lab = Lab::new(
        "\
In Paris:
  folder: Paris
  except: {Paris/new.yaml: Not installed yet}
  ios: {must_have: x}
Switches:
  filter: switches
  ios: {must_have: x}
Off:
  enabled: false
  ios: {must_have: x}
",
    );
    let report = lab.check();
    let checked = |rule: &str| -> Vec<(&str, Outcome)> {
        let rule = report.rules.iter().find(|r| r.rule == rule).unwrap();
        let results = rule.results.iter();
        results.map(|r| (r.host.as_str(), r.outcome)).collect()
    };
    assert_eq!(
        checked("In Paris"),
        [
            ("Paris/new.yaml", Outcome::Excepted),
            ("Paris/odd.yaml", Outcome::NotChecked)
        ]
    );
    assert_eq!(
        result(&report, "In Paris", "Paris/new.yaml")
            .reason
            .as_deref(),
        Some("Not installed yet")
    );
    assert_eq!(
        checked("Switches"),
        [("Madrid/acc-3.yaml", Outcome::Failed)]
    );
    assert!(report.rules.iter().all(|rule| rule.rule != "Off"));

    // Only some hosts at a time.
    let workspace = lab.open();
    let madrid = JobTarget::Folder {
        path: "Madrid".into(),
    };
    let report =
        CheckPlan::new(&workspace, workspace.check_rules(), Some(&madrid)).run(&lab.configs);
    let checked: Vec<usize> = report.rules.iter().map(|r| r.results.len()).collect();
    assert_eq!(checked, [0, 1]);
}

#[test]
fn a_rule_that_names_something_gone_says_so_and_does_not_pass() {
    let lab = Lab::new(
        "\
Folder:
  folder: Lisbon
  ios: {must_have: x}
Filter:
  filter: Routers
  ios: {must_have: x}
Platform:
  ios, iso: {must_have: ntp server *}
Exception:
  except: {Paris/gone.yaml: Lab}
  ios: {must_have: ntp server *}
Good:
  ios: {must_have: ntp server *}
",
    );
    let workspace = lab.open();
    let problems: Vec<Option<String>> = workspace
        .check_rules()
        .iter()
        .map(|rule| rule_problem(&workspace, rule))
        .collect();
    let said = |index: usize| problems[index].as_deref().unwrap_or_default();
    assert!(said(0).contains("Lisbon"), "{problems:?}");
    assert!(said(1).contains("Routers"), "{problems:?}");
    assert!(said(2).contains("iso"), "{problems:?}");
    assert!(said(3).contains("Paris/gone.yaml"), "{problems:?}");
    assert_eq!(problems[4], None);

    let report = lab.check();
    assert!(report.failed());
    // It is still checked where it can be.
    let platform = result(&report, "Platform", "Madrid/acc-3.yaml");
    assert_eq!(platform.outcome, Outcome::Passed);
}

#[test]
fn a_quoted_line_has_its_secrets_masked() {
    let part = "    must_not_have: [snmp-server community * RW, username * password *]\n";
    let found = Lab::found(
        part,
        "\
hostname r1
crypto pki certificate chain TP
 certificate self-signed 01
  30820330 30820218 A0030201 02020101 300D0609 2A864886 F70D0101 05050030
  31312F30 2D060355 04031326 494F532D 53656C66 2D536967 6E65642D 43657274
  \tquit
username bob password 7 02050D480809
snmp-server community S3cretWord RW
",
    );
    let text = format!("{found:?}");
    assert_eq!(found.findings.len(), 2, "{text}");
    assert!(
        !text.contains("S3cretWord") && !text.contains("02050D480809"),
        "{text}"
    );
    let lines: Vec<_> = found.findings.iter().map(|f| f.line).collect();
    assert_eq!(lines, [Some(7), Some(8)]);
}

/// A certificate is many lines that masking makes one, so the lines after it
/// are looked for by their own number.
#[test]
fn a_large_configuration_with_a_certificate_takes_no_time() {
    let hex = "  30820330 30820218 A0030201 02020101 300D0609 2A864886 F70D0101 05050030\n";
    let mut text = format!(
        "hostname r1\ncrypto pki certificate chain TP\n certificate self-signed 01\n{}  \tquit\n",
        hex.repeat(40)
    );
    let ports = 6_000;
    for port in 0..ports {
        text += &format!("interface Gi1/0/{port}\n switchport mode access\n no snmp trap\n");
    }
    let began = std::time::Instant::now();
    let each = "    each: interface *\n    must_have: description *\n";
    let found = Lab::found(each, &text);
    assert_eq!(found.findings.len() + found.more, ports);
    let last = &found.findings[MAX_FINDINGS - 1];
    assert_eq!(
        (last.message.as_str(), last.line),
        (
            "interface Gi1/0/49: missing `description *`",
            Some(45 + 49 * 3)
        )
    );
    let every = Lab::found("    must_not_have: '*'\n", &text);
    assert_eq!(
        every.findings.len() + every.more,
        text.lines().count(),
        "every line"
    );
    // Seconds, where it once masked the whole text again for each line.
    let took = began.elapsed();
    assert!(took < std::time::Duration::from_secs(60), "{took:?}");
}

#[test]
fn very_many_findings_are_counted_and_not_listed() {
    let text: String = (0..500)
        .map(|n| format!("ip host h{n} 10.0.0.1\n"))
        .collect();
    let found = Lab::found("    must_not_have: ip host *\n", &text);
    assert_eq!(found.findings.len(), MAX_FINDINGS);
    assert_eq!(found.more, 500 - MAX_FINDINGS);
}

#[test]
fn only_the_newest_backup_is_checked() {
    let lab = Lab::new(NTP);
    let host = "Madrid/ex-1.yaml";
    lab.back_up(host, "set system host-name ex-1\n");
    let report = lab.check();
    assert_eq!(
        result(&report, "NTP servers", host).outcome,
        Outcome::Failed
    );
}

#[test]
fn a_host_that_fails_since_its_last_backup_is_new() {
    let lab = Lab::new("Clock:\n  ios: {must_have: ntp server 10.0.0.1}\n");
    let new = || result(&lab.check(), "Clock", "Paris/new.yaml").new;
    let (good, bad) = ("ntp server 10.0.0.1\n", "ntp server 10.0.0.9\n");
    // Its first backup: there is nothing it passed before.
    lab.back_up("Paris/new.yaml", bad);
    assert!(!new());
    lab.back_up("Paris/new.yaml", good);
    assert!(!new());
    lab.back_up("Paris/new.yaml", bad);
    assert!(new());
    assert_eq!(lab.check().rules[0].new_failures(), 1);
    // The next backup finds it still so, then changed and still wrong.
    lab.back_up("Paris/new.yaml", bad);
    assert!(!new());
    lab.back_up("Paris/new.yaml", "ntp server 10.0.0.8\n");
    assert!(!new());
}

#[test]
fn the_report_as_csv_has_a_row_for_every_host() {
    let lab = Lab::new(NTP);
    lab.back_up("Paris/new.yaml", "=cmd\n");
    let csv = report_csv(&lab.check());
    let rows: Vec<&str> = csv.trim_start_matches('\u{feff}').lines().collect();
    assert_eq!(rows[0], "rule,host,result,new,detail,line,backup");
    assert!(
        rows[1].starts_with(
            "NTP servers,Madrid/acc-3.yaml,failed,,missing `ntp server * 10.0.0.2 *`,,20"
        ),
        "{}",
        rows[1]
    );
    assert!(rows[2].contains(",18,"), "{}", rows[2]);
    assert!(
        rows[3].starts_with("NTP servers,Madrid/ex-1.yaml,passed,,,,20"),
        "{}",
        rows[3]
    );
    assert_eq!(
        *rows.last().unwrap(),
        "NTP servers,Paris/odd.yaml,not checked,,it has no platform set,,"
    );
}

fn rule(name: &str) -> CheckRule {
    CheckRule {
        name: name.into(),
        enabled: true,
        parts: vec![CheckPart {
            platforms: vec!["ios".into()],
            must_have: vec!["ntp server 10.0.0.1".into()],
            ..CheckPart::default()
        }],
        ..CheckRule::default()
    }
}

#[test]
fn rules_are_added_changed_turned_off_and_deleted() {
    let lab = Lab::new("# Ours.\nMine:   # keep\n  ios: {must_have: x}\n");
    let mut workspace = lab.open();
    let file = lab.root().join(CHECKS_FILE);

    let mut full = rule(" BPDU guard ");
    full.why = " Loops ".into();
    full.scope = CheckScope::Folder {
        path: "Madrid/".into(),
    };
    full.exceptions = vec![CheckException {
        host: HostId::new("Madrid/acc-3.yaml"),
        reason: " Lab ".into(),
    }];
    full.parts = vec![CheckPart {
        platforms: vec!["ios".into(), " nxos ".into()],
        each: Some("interface *".into()),
        when: vec!["switchport mode access".into()],
        unless: vec!["shutdown".into(), "  ".into()],
        must_have: vec!["* bpduguard enable".into(), "storm-control *".into()],
        must_not_have: vec!["switchport trunk *".into()],
        nothing_else: vec!["storm-control *".into()],
    }];
    workspace.save_check_rule(None, &full).unwrap();
    assert_eq!(
        fs::read_to_string(&file).unwrap(),
        "\
# Ours.
Mine:   # keep
  ios: {must_have: x}
BPDU guard:
  why: Loops
  folder: Madrid
  except:
    Madrid/acc-3.yaml: Lab
  ios, nxos:
    each: interface *
    when: switchport mode access
    unless: shutdown
    must_have:
    - '* bpduguard enable'
    - storm-control *
    must_not_have: switchport trunk *
    nothing_else: storm-control *
"
    );

    // As it is read back, it is what was saved.
    let shown = workspace.check_rule("bpdu GUARD").unwrap().clone();
    assert_eq!(shown.why, "Loops");
    assert_eq!(shown.parts[0].platforms, ["ios", "nxos"]);
    let mut off = shown.clone();
    off.enabled = false;
    off.name = "Guard".into();
    workspace.save_check_rule(Some(&shown), &off).unwrap();
    let names: Vec<&str> = workspace
        .check_rules()
        .iter()
        .map(|rule| rule.name.as_str())
        .collect();
    assert_eq!(names, ["Mine", "Guard"]);
    assert_eq!(workspace.check_rule("guard"), Some(&off));

    workspace.delete_check_rule(&off).unwrap();
    let text = fs::read_to_string(&file).unwrap();
    assert_eq!(text, "# Ours.\nMine:   # keep\n  ios: {must_have: x}\n");
}

#[test]
fn a_rule_that_asks_nothing_or_cannot_be_kept_is_refused() {
    let lab = Lab::new("Mine:\n  ios: {must_have: x}\nOdd: 5\n");
    let mut workspace = Workspace::open(lab.root()).unwrap();
    assert_eq!(workspace.problems().len(), 1);
    let before = fs::read_to_string(lab.root().join(CHECKS_FILE)).unwrap();
    let with = |change: &dyn Fn(&mut CheckRule)| {
        let mut rule = rule("New");
        change(&mut rule);
        rule
    };
    let refused = [
        with(&|rule| rule.name = "  ".into()),
        with(&|rule| rule.name = "MINE".into()),
        // An entry that cannot be read is never written over.
        with(&|rule| rule.name = "odd".into()),
        with(&|rule| rule.parts.clear()),
        with(&|rule| rule.parts[0].platforms = vec![" ".into()]),
        with(&|rule| rule.parts[0].platforms = vec!["why".into()]),
        with(&|rule| rule.parts[0].platforms = vec!["ios".into(), "IOS".into()]),
        with(&|rule| rule.parts[0].must_have.clear()),
        with(&|rule| rule.parts[0].must_have = vec!["a\nb".into()]),
        with(&|rule| rule.parts[0].must_have = vec!["a".repeat(1001)]),
        with(&|rule| {
            rule.parts[0].must_not_have = rule.parts[0].must_have.clone();
            rule.parts[0].nothing_else = std::mem::take(&mut rule.parts[0].must_have);
        }),
        with(&|rule| rule.parts.push(rule.parts[0].clone())),
        with(&|rule| rule.scope = CheckScope::Filter { name: " ".into() }),
        with(&|rule| {
            rule.exceptions = vec![CheckException {
                host: HostId::new("Paris/new.yaml"),
                reason: " ".into(),
            }]
        }),
    ];
    for (index, rule) in refused.iter().enumerate() {
        assert!(workspace.save_check_rule(None, rule).is_err(), "{index}");
    }
    let after = fs::read_to_string(lab.root().join(CHECKS_FILE)).unwrap();
    assert_eq!(after, before);
}

#[test]
fn a_rule_someone_else_changed_is_shown_before_it_is_saved_over() {
    let lab = Lab::new("Mine:\n  ios: {must_have: x}\n");
    let mut workspace = lab.open();
    let shown = workspace.check_rule("Mine").unwrap().clone();
    write(&lab.root(), CHECKS_FILE, "Mine:\n  ios: {must_have: y}\n");
    let mut mine = shown.clone();
    mine.why = "Because".into();
    let Err(EditError::ChangedSinceShown { now, .. }) =
        workspace.save_check_rule(Some(&shown), &mine)
    else {
        panic!("saved over");
    };
    let Some(EntryNow::Check(theirs)) = now.map(|now| *now) else {
        panic!("not the check");
    };
    assert_eq!(theirs.parts[0].must_have, ["y"]);
}

#[test]
fn what_moves_takes_the_rules_that_name_it_along() {
    let checks = "\
# Ours.
Exception:
  except:
    Madrid/acc-3.yaml: Lab   # until June
    Paris/new.yaml: New
  ios: {must_have: x}
Folder:
  folder: Madrid
  ios: {must_have: x}
Other:
  folder: Paris
  ios: {must_have: x}
";
    let lab = Lab::new(checks);
    let mut workspace = lab.open();
    let moved = workspace.rename_folder("Madrid", "Toledo").unwrap();
    assert_eq!(moved.rewritten, [CHECKS_FILE]);
    let text = fs::read_to_string(lab.root().join(CHECKS_FILE)).unwrap();
    assert_eq!(
        text,
        checks
            .replace("Madrid/acc-3.yaml", "Toledo/acc-3.yaml")
            .replace("folder: Madrid", "folder: Toledo")
    );
}

#[test]
fn the_examples_can_be_saved_as_they_are() {
    let lab = Lab::new("");
    let mut workspace = lab.open();
    let examples = example_rules();
    assert!(examples.len() >= 5);
    for example in &examples {
        assert_eq!(rule_problem(&workspace, example), None, "{}", example.name);
        workspace.save_check_rule(None, example).unwrap();
    }
    assert_eq!(workspace.check_rules(), examples);
}

#[test]
fn the_ssh_only_example_finds_telnet_turned_on_at_an_arista() {
    let lab = Lab::new("");
    let host = "Paris/eos-1.yaml";
    write(&lab.root(), host, "address: 10.0.0.7\nplatform: eos\n");
    let mut workspace = lab.open();
    let rule = example_rules().into_iter().find(|r| r.name == "SSH only");
    workspace.save_check_rule(None, &rule.unwrap()).unwrap();

    let ssh = "hostname eos-1\n!\nmanagement ssh\n   idle-timeout 30\n!\nend\n";
    lab.back_up(host, ssh);
    let report = lab.check();
    assert_eq!(result(&report, "SSH only", host).outcome, Outcome::Passed);

    let telnet = "hostname eos-1\n!\nmanagement telnet\n   no shutdown\n!\nend\n";
    lab.back_up(host, telnet);
    assert_eq!(
        findings(result(&lab.check(), "SSH only", host)),
        [(Some(3), "must not have `management telnet`")]
    );
}

/// Its pattern is compiled once, not for each host.
#[test]
fn the_hosts_of_a_platform_share_its_secret_pattern() {
    let lab = Lab::new("Rule:\n  big: {must_not_have: nothing}\n");
    let platform = "big:\n  prompt: '#'\n  secret_patterns: '\\w{40} (\\S+)'\n";
    write(&lab.root(), "_platforms.yaml", platform);
    for number in 0..500 {
        let host = format!(
            "address: 10.1.{}.{}\nplatform: big\n",
            number / 250,
            number % 250
        );
        write(&lab.root(), &format!("Many/h{number}.yaml"), &host);
    }
    let workspace = lab.open();
    let once = std::time::Instant::now();
    enodix_core::configs::MaskRules::with_pattern(Some("\\w{40} (\\S+)")).unwrap();
    let once = once.elapsed();
    let started = std::time::Instant::now();
    CheckPlan::new(&workspace, workspace.check_rules(), None);
    let took = started.elapsed();
    assert!(took < once * 100, "{took:?}, {once:?} for one");
}
