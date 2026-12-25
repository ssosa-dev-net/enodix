//! The policy through Windows' Group Policy (#176): what the values in the
//! registry mean, how they go together with the policy file, and the
//! template that puts the settings in the Group Policy editor.
//!
//! What it says is made up here, so that all but the reading itself runs on
//! every system; that one reads keys of its own below the user's part of the
//! registry, never this computer's policy.

use std::collections::{BTreeMap, BTreeSet};
use std::path::PathBuf;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use enodix_core::policy::{
    template, Account, Data, FileRead, MistakeKind, Policy, Reading, Rule, Setting, Source,
    Template, Timing, ValuesRead, Watcher, GROUP_POLICY_KEY,
};
use quick_xml::events::Event;
use quick_xml::Reader;

/// How long anything here may take.
const SOON: Duration = Duration::from_secs(20);

/// Reads often, so that the tests need not wait.
const QUICK: Timing = Timing {
    every: Duration::from_millis(20),
    gone: Duration::from_millis(300),
    folder_only: Duration::from_millis(100),
    kept_away: Duration::from_millis(20),
    first_tries: Duration::from_millis(100),
    first_retry: Duration::from_millis(10),
    first_answer: Duration::from_secs(10),
    names: SOON,
};

const NOTHING: Reading = Reading::Absent { folder: false };

fn text(text: &str) -> Data {
    Data::Text(text.into())
}

fn values(values: &[(&str, Data)]) -> Reading {
    Reading::Values(ValuesRead {
        values: values
            .iter()
            .map(|(name, data)| ((*name).to_owned(), data.clone()))
            .collect(),
        ..ValuesRead::default()
    })
}

fn file(text: &str) -> Reading {
    Reading::Read(FileRead {
        bytes: text.into(),
        ..FileRead::default()
    })
}

/// What stands in the file and in the registry, to be changed while a
/// program runs.
#[derive(Clone)]
struct Computer {
    file: Arc<Mutex<Reading>>,
    group_policy: Arc<Mutex<Reading>>,
}

impl Computer {
    fn with(file: Reading, group_policy: Reading) -> Self {
        Self {
            file: Arc::new(Mutex::new(file)),
            group_policy: Arc::new(Mutex::new(group_policy)),
        }
    }

    /// A program that starts now.
    fn program(&self) -> Watcher {
        let (file, group_policy) = (self.file.clone(), self.group_policy.clone());
        Watcher::reading_with(PathBuf::from("the file"), QUICK, move || {
            file.lock().unwrap().clone()
        })
        .and_group_policy(move || group_policy.lock().unwrap().clone())
    }

    fn policy(&self) -> Arc<Policy> {
        self.program().in_force()
    }
}

fn under(group_policy: Reading) -> Arc<Policy> {
    Computer::with(NOTHING, group_policy).policy()
}

fn eventually(what: &str, check: impl Fn() -> bool) {
    let deadline = Instant::now() + SOON;
    while !check() {
        assert!(Instant::now() < deadline, "never: {what}");
        std::thread::sleep(Duration::from_millis(5));
    }
}

/// A full path on this system.
const A_FOLDER: &str = if cfg!(windows) {
    r"C:\Network"
} else {
    "/srv/network"
};
const ANOTHER: &str = if cfg!(windows) {
    r"D:\Labs"
} else {
    "/srv/labs"
};

// ---- What the values say ----

/// Each kind of value the editor writes: a word, a number, a list. The
/// registry does not tell upper from lower case.
#[test]
fn a_value_says_what_the_same_line_of_a_file_would() {
    let policy = under(values(&[
        ("legacy_crypto", text("forbidden")),
        ("Update_Check", text(" Required ")),
        ("vault_lock_minutes", Data::Number(15)),
        ("shared_jump_login_minutes", text("60")),
        (
            "workspace_folders",
            Data::List(vec![A_FOLDER.into(), String::new(), ANOTHER.into()]),
        ),
        ("port_forwards", text("allowed")),
    ]));
    for (setting, rule) in [
        (Setting::LegacyCrypto, Some(Rule::Forbidden)),
        (Setting::UpdateCheck, Some(Rule::Required)),
        (Setting::VaultLockMinutes, Some(Rule::Set("15".into()))),
        (
            Setting::SharedJumpLoginMinutes,
            Some(Rule::Set("60".into())),
        ),
        (
            Setting::WorkspaceFolders,
            Some(Rule::SetTo(vec![A_FOLDER.into(), ANOTHER.into()])),
        ),
        (Setting::PortForwards, None),
    ] {
        assert_eq!(policy.rule(setting), rule, "{setting:?}");
    }
    assert_eq!(policy.notices(), [""; 0]);
    let report = policy.report();
    assert!(report.set && report.fully_applied);
    assert_eq!(report.file, None);
    assert_eq!(report.group_policy.as_deref(), Some(GROUP_POLICY_KEY));
    assert_eq!(report.not_applied, []);
    assert!(report
        .settings
        .iter()
        .all(|each| each.source == Source::GroupPolicy));
}

/// A mistake costs what it costs in a file, and is told with the key it is
/// in; a setting of a later version is listed and nothing else.
#[test]
fn a_value_that_means_nothing_counts_as_in_a_file() {
    let policy = under(values(&[
        ("log_colour", text("blue")),
        ("agent_forwarding", Data::Number(1)),
        ("session_logs", Data::Other),
        ("log_folder", text("logs")),
        ("vault_lock_minutes", Data::Number(0)),
        ("script_jobs", text("for\tbidden")),
        (
            "workspace_folders",
            Data::List(vec!["labs".into(), A_FOLDER.into()]),
        ),
        ("proxy_commands", text("")),
    ]));
    for (setting, rule) in [
        (Setting::AgentForwarding, Some(Rule::Forbidden)),
        (Setting::SessionLogs, Some(Rule::Required)),
        (Setting::LogFolder, None),
        (Setting::VaultLockMinutes, None),
        (Setting::ScriptJobs, Some(Rule::Forbidden)),
        (
            Setting::WorkspaceFolders,
            Some(Rule::SetTo(vec![A_FOLDER.into()])),
        ),
        (Setting::ProxyCommands, Some(Rule::Forbidden)),
    ] {
        assert_eq!(policy.rule(setting), rule, "{setting:?}");
    }
    let report = policy.report();
    assert!(!report.fully_applied);
    let said: Vec<String> = report
        .not_applied
        .iter()
        .map(|mistake| {
            assert_eq!((mistake.source, mistake.line), (Source::GroupPolicy, None));
            mistake.to_string()
        })
        .collect();
    assert_eq!(said.len(), 8, "{said:?}");
    assert_eq!(said[0], "log_colour unknown setting");
    assert_eq!(report.not_applied[0].kind, MistakeKind::UnknownKey);
    for (index, start) in [
        (
            1,
            "agent_forwarding cannot be \"1\" (it can be: allowed, forbidden)",
        ),
        (
            2,
            "session_logs is no text, no number and no list; counts as \"required\"",
        ),
        (
            3,
            "log_folder cannot be \"logs\" (it can be: allowed, or a full path",
        ),
        (4, "vault_lock_minutes cannot be \"0\""),
        (
            5,
            "script_jobs has a character in it that cannot be seen; counts as",
        ),
        (6, "workspace_folders cannot be \"labs\""),
        (7, "proxy_commands has no value"),
    ] {
        assert!(said[index].starts_with(start), "{}", said[index]);
    }
    let [notice] = &policy.notices()[..] else {
        panic!("{:?}", policy.notices())
    };
    assert!(
        notice.contains(&format!("({GROUP_POLICY_KEY}, agent_forwarding"))
            && !notice.contains("log_colour"),
        "{notice}"
    );
}

// ---- Beside the file ----

/// The rules of both hold. Where both set a value, Group Policy's counts;
/// `allowed` in one takes nothing away from the other.
#[test]
fn the_file_and_group_policy_add_up() {
    let policy = Computer::with(
        file(
            "legacy_crypto: forbidden\nvault: required\nvault_lock_minutes: 5\n\
             update_check: forbidden\nlog_colour: blue\n",
        ),
        values(&[
            ("legacy_crypto", text("allowed")),
            ("vault_lock_minutes", Data::Number(30)),
            ("update_check", text("required")),
            ("port_forwards", text("forbidden")),
            ("log_size", Data::Number(1)),
        ]),
    )
    .policy();
    let report = policy.report();
    assert_eq!(report.file.as_deref(), Some("the file"));
    assert_eq!(report.group_policy.as_deref(), Some(GROUP_POLICY_KEY));
    let decided: Vec<(Setting, String, Source)> = report
        .settings
        .iter()
        .map(|each| (each.setting, each.rule.written(), each.source))
        .collect();
    assert_eq!(
        decided,
        [
            (Setting::LegacyCrypto, "forbidden".into(), Source::File),
            (Setting::UpdateCheck, "required".into(), Source::GroupPolicy),
            (Setting::Vault, "required".into(), Source::File),
            (Setting::VaultLockMinutes, "30".into(), Source::GroupPolicy),
            (
                Setting::PortForwards,
                "forbidden".into(),
                Source::GroupPolicy
            ),
        ]
    );
    for each in &report.settings {
        assert_eq!(policy.rule(each.setting), Some(each.rule.clone()));
    }
    let unknown: Vec<(Option<&str>, Source)> = report
        .not_applied
        .iter()
        .map(|mistake| (mistake.key.as_deref(), mistake.source))
        .collect();
    assert_eq!(
        unknown,
        [
            (Some("log_size"), Source::GroupPolicy),
            (Some("log_colour"), Source::File),
        ]
    );
}

/// What is wrong with one costs the other nothing.
#[test]
fn a_file_that_cannot_be_read_leaves_group_policy_alone() {
    let group_policy = || values(&[("update_check", text("required"))]);
    let broken = Computer::with(Reading::Unreadable("no rights".into()), group_policy()).policy();
    assert_eq!(broken.rule(Setting::UpdateCheck), Some(Rule::Required));
    assert_eq!(broken.rule(Setting::LegacyCrypto), None);
    assert!(broken.notices()[0].contains("(the file: no rights)"));

    // A user might be the cause: what the file might forbid is off.
    let kept = Reading::KeptAway {
        reason: "in use".into(),
        exists: true,
    };
    let kept_away = Computer::with(kept, group_policy()).policy();
    assert_eq!(kept_away.rule(Setting::UpdateCheck), Some(Rule::Required));
    assert_eq!(kept_away.rule(Setting::LegacyCrypto), Some(Rule::Forbidden));
    assert_eq!(kept_away.notices().len(), 1);
}

/// Somebody who may write to the key and should not is told of as with the
/// file, in the key's own words.
#[test]
fn who_can_change_the_key_is_said() {
    let policy = under(Reading::Values(ValuesRead {
        values: vec![("update_check".into(), text("required"))],
        changeable_by: vec![Account::ThisUser],
        ..ValuesRead::default()
    }));
    assert_eq!(policy.rule(Setting::UpdateCheck), Some(Rule::Required));
    assert_eq!(
        policy.notices(),
        [format!(
            "The policy registry key {GROUP_POLICY_KEY} can be changed by the user of this \
             program. Its rules are applied. Tell your administrator. Only administrators may \
             have the right to change it."
        )]
    );
}

// ---- While a program runs ----

/// Windows applies a changed policy by deleting its values and writing them
/// again, and any user can make it do so at any time: a program that starts
/// in between, or runs, must not take that for no policy.
#[test]
fn values_that_are_being_written_again_are_waited_for() {
    let whole = values(&[
        ("legacy_crypto", text("forbidden")),
        ("update_check", text("required")),
    ]);
    let partly = Reading::Values(ValuesRead {
        values: vec![("update_check".into(), text("required"))],
        being_written: true,
        ..ValuesRead::default()
    });
    for first in [Reading::Absent { folder: true }, partly.clone()] {
        let mut readings = [first].into_iter();
        let then = whole.clone();
        let policy = Watcher::reading_with(PathBuf::from("the file"), QUICK, || NOTHING)
            .and_group_policy(move || readings.next().unwrap_or_else(|| then.clone()))
            .in_force();
        assert_eq!(policy.rule(Setting::LegacyCrypto), Some(Rule::Forbidden));
    }

    let computer = Computer::with(NOTHING, whole.clone());
    let program = computer.program();
    let forbidden = || program.in_force().rule(Setting::LegacyCrypto) == Some(Rule::Forbidden);
    assert!(forbidden());
    *computer.group_policy.lock().unwrap() = partly;
    let begun = Instant::now();
    while begun.elapsed() < QUICK.gone / 3 {
        assert!(forbidden());
        std::thread::sleep(Duration::from_millis(5));
    }
    *computer.group_policy.lock().unwrap() = whole;
    std::thread::sleep(QUICK.gone * 2);
    assert!(forbidden());

    // Gone for good, and a file put there: each within its own time.
    *computer.file.lock().unwrap() = file("vault: required\n");
    *computer.group_policy.lock().unwrap() = NOTHING;
    eventually("the file's rule alone", || {
        let policy = program.in_force();
        policy.rule(Setting::LegacyCrypto).is_none()
            && policy.rule(Setting::Vault) == Some(Rule::Required)
    });
    assert_eq!(program.report().group_policy, None);
}

// ---- The template ----

/// An element of an XML file, with what is in it.
#[derive(Debug, Default)]
struct Element {
    name: String,
    attributes: BTreeMap<String, String>,
    text: String,
    children: Vec<Element>,
}

impl Element {
    /// All below it called `name`, however deep.
    fn all(&self, name: &str) -> Vec<&Element> {
        let mut found = Vec::new();
        for child in &self.children {
            if child.name == name {
                found.push(child);
            }
            found.extend(child.all(name));
        }
        found
    }

    fn one(&self, name: &str) -> Option<&Element> {
        self.children.iter().find(|child| child.name == name)
    }

    fn attribute(&self, name: &str) -> &str {
        self.attributes
            .get(name)
            .unwrap_or_else(|| panic!("no {name} in {self:?}"))
    }
}

/// Reads `xml`, which must be well formed.
fn parsed(xml: &str) -> Element {
    let mut reader = Reader::from_str(xml);
    let mut open = vec![Element::default()];
    loop {
        let event = reader.read_event().unwrap();
        let start = |start: &quick_xml::events::BytesStart| Element {
            name: start.name().as_ref().to_owned(),
            attributes: start
                .attributes()
                .map(|attribute| {
                    let attribute = attribute.unwrap();
                    (
                        attribute.key.as_ref().to_owned(),
                        attribute.value.to_string(),
                    )
                })
                .collect(),
            ..Element::default()
        };
        match event {
            Event::Start(element) => open.push(start(&element)),
            Event::Empty(element) => {
                let element = start(&element);
                open.last_mut().unwrap().children.push(element);
            }
            Event::End(_) => {
                let element = open.pop().unwrap();
                open.last_mut().unwrap().children.push(element);
            }
            Event::Text(text) => {
                open.last_mut().unwrap().text += &text.into_inner();
            }
            Event::GeneralRef(name) => {
                open.last_mut().unwrap().text += match name.into_inner().as_ref() {
                    "amp" => "&",
                    "lt" => "<",
                    "gt" => ">",
                    other => panic!("&{other};"),
                };
            }
            Event::Eof => break,
            _ => {}
        }
    }
    assert_eq!(open.len(), 1, "everything is closed");
    let mut root = open.pop().unwrap();
    assert_eq!(root.children.len(), 1);
    root.children.pop().unwrap()
}

/// What `$(string.name)` refers to.
fn reference<'a>(attribute: &'a str, table: &str) -> &'a str {
    attribute
        .strip_prefix(&format!("$({table}."))
        .and_then(|name| name.strip_suffix(')'))
        .unwrap_or_else(|| panic!("{attribute}"))
}

/// The editor refuses the whole template for one text that is not there,
/// and shows nothing for one that is there and not asked for.
#[test]
fn the_template_has_every_text_it_names() {
    let Template { settings, text } = template("Example & Co", "1.2.3");
    let (settings, text) = (parsed(&settings), parsed(&text));
    assert_eq!(settings.name, "policyDefinitions");
    assert_eq!(text.name, "policyDefinitionResources");

    let mut named = BTreeSet::new();
    let mut shown = BTreeSet::new();
    let mut look = vec![&settings];
    while let Some(element) = look.pop() {
        for (name, value) in &element.attributes {
            match name.as_str() {
                "displayName" | "explainText" => {
                    named.insert(reference(value, "string").to_owned());
                }
                "presentation" => {
                    shown.insert(reference(value, "presentation").to_owned());
                }
                _ => assert!(!value.contains("$("), "{name}={value}"),
            }
        }
        look.extend(&element.children);
    }
    let there = |table: &str| -> BTreeSet<String> {
        let ids = text.all(table);
        let set: BTreeSet<String> = ids
            .iter()
            .map(|element| element.attribute("id").to_owned())
            .collect();
        assert_eq!(set.len(), ids.len(), "each {table} once");
        set
    };
    assert_eq!(named, there("string"));
    assert_eq!(shown, there("presentation"));
    for string in text.all("string") {
        assert!(!string.text.trim().is_empty(), "{string:?}");
    }
    let said = |id: &str| {
        let strings = text.all("string");
        let string = strings.iter().find(|each| each.attribute("id") == id);
        string.unwrap().text.clone()
    };
    assert_eq!(said("category"), "Example & Co");
    assert_eq!(
        said("supported"),
        "Example & Co. This template was written by version 1.2.3."
    );
    // A field for each value, and none that asks for nothing.
    for policy in settings.all("policy") {
        let name = policy.attribute("name");
        let asked: Vec<&str> = policy
            .one("elements")
            .map(|elements| {
                elements
                    .children
                    .iter()
                    .map(|each| each.attribute("id"))
                    .collect()
            })
            .unwrap_or_default();
        let fields: Vec<&str> = text
            .all("presentation")
            .into_iter()
            .filter(|presentation| presentation.attribute("id") == name)
            .flat_map(|presentation| &presentation.children)
            .filter(|field| field.attributes.contains_key("refId"))
            .map(|field| field.attribute("refId"))
            .collect();
        assert_eq!(fields, asked, "{name}");
    }
}

/// Whatever the editor can write for a setting is a rule of that setting,
/// and each rule there is can be chosen.
#[test]
fn whatever_the_template_writes_counts() {
    let settings = parsed(&template("Example", "1.2.3").settings);
    let policies = settings.all("policy");
    let names: Vec<&str> = policies.iter().map(|each| each.attribute("name")).collect();
    let keys: Vec<&str> = Setting::ALL.iter().map(|each| each.file_key()).collect();
    assert_eq!(names, keys);
    let below = GROUP_POLICY_KEY
        .strip_prefix(r"HKEY_LOCAL_MACHINE\")
        .unwrap();
    for (policy, &setting) in policies.into_iter().zip(Setting::ALL) {
        assert_eq!(policy.attribute("class"), "Machine");
        assert_eq!(policy.attribute("key"), below);
        let word = |value: &Element| text(&value.one("string").unwrap().text);
        let mut written: Vec<(String, Data, Option<Rule>)> = Vec::new();
        if let Some(name) = policy.attributes.get("valueName") {
            let value = |state: &str| word(policy.one(state).unwrap());
            written.push((name.clone(), value("enabledValue"), setting.rules().pop()));
            written.push((name.clone(), value("disabledValue"), None));
        }
        for element in policy
            .one("elements")
            .iter()
            .flat_map(|each| &each.children)
        {
            assert_eq!(element.attribute("required"), "true");
            let name = element.attribute("valueName");
            let mut writes = |data: Data, rule: Rule| {
                written.push((name.to_owned(), data, Some(rule)));
            };
            match element.name.as_str() {
                "enum" => {
                    let items = element.all("value");
                    assert_eq!(items.len(), setting.rules().len(), "{name}");
                    for (item, rule) in items.into_iter().zip(setting.rules()) {
                        writes(word(item), rule);
                    }
                }
                "text" => {
                    let [rule] = &setting.rules()[..] else {
                        panic!("{name}")
                    };
                    writes(text(rule.value().unwrap()), rule.clone());
                }
                "decimal" => {
                    for end in ["minValue", "maxValue"] {
                        let number = element.attribute(end);
                        writes(
                            Data::Number(number.parse().unwrap()),
                            Rule::Set(number.to_owned()),
                        );
                    }
                }
                "multiText" => writes(
                    Data::List(vec![A_FOLDER.into(), ANOTHER.into()]),
                    Rule::SetTo(vec![A_FOLDER.into(), ANOTHER.into()]),
                ),
                other => panic!("{other}"),
            }
        }
        assert!(!written.is_empty(), "{setting:?}");
        for (name, data, rule) in written {
            let policy = under(values(&[(&name, data.clone())]));
            assert_eq!(policy.rule(setting), rule, "{name}: {data:?}");
            assert_eq!(policy.report().not_applied, [], "{name}: {data:?}");
        }
    }
}

// ---- Reading the registry ----

#[cfg(windows)]
mod on_windows {
    use std::process::Command;

    use enodix_core::policy::{read_users_key_for_tests, AskUser, Writers};

    use super::*;

    /// A key of its own below `HKEY_CURRENT_USER`, deleted at the end.
    struct Key(String);

    impl Key {
        fn new() -> Self {
            let mut bytes = [0u8; 8];
            getrandom::fill(&mut bytes).unwrap();
            let name: String = bytes.iter().map(|byte| format!("{byte:02x}")).collect();
            let key = Self(format!(r"Software\enodix-test-{name}"));
            key.reg(&["add"], &["/f"]);
            key
        }

        /// Runs `reg <before> <key> <after>`.
        fn reg(&self, before: &[&str], after: &[&str]) {
            let output = Command::new("reg")
                .args(before)
                .arg(format!(r"HKCU\{}", self.0))
                .args(after)
                .args(["/reg:64"])
                .output()
                .unwrap();
            assert!(output.status.success(), "{output:?}");
        }

        fn set(&self, name: &str, kind: &str, data: &str) {
            self.reg(&["add"], &["/v", name, "/t", kind, "/d", data, "/f"]);
        }

        fn read(&self, user: AskUser) -> Reading {
            let writers = Writers {
                user,
                ..Writers::default()
            };
            read_users_key_for_tests(&self.0, &writers)
        }

        /// What is read right after `write`, which is `wanted`. A computer
        /// may be so busy that what was just written is old by then: then
        /// it is written again.
        fn read_after(&self, write: impl Fn(), wanted: impl Fn(&Reading) -> bool) -> Reading {
            let mut reading = NOTHING;
            for _ in 0..10 {
                write();
                reading = self.read(AskUser::Never);
                if wanted(&reading) {
                    return reading;
                }
            }
            panic!("{reading:?}");
        }
    }

    impl Drop for Key {
        fn drop(&mut self) {
            let _ = Command::new("reg")
                .args(["delete", &format!(r"HKCU\{}", self.0), "/f", "/reg:64"])
                .output();
        }
    }

    #[test]
    fn the_values_of_a_key_are_read_as_they_are() {
        let key = Key::new();
        let more_may_come = |reading: &Reading| *reading == Reading::Absent { folder: true };
        // Just made, and its default value says nothing.
        let make = || key.reg(&["add"], &["/ve", "/d", "no name", "/f"]);
        key.read_after(make, more_may_come);
        key.set("legacy_crypto", "REG_SZ", "forbidden");
        key.set(
            "log_folder",
            "REG_EXPAND_SZ",
            r"D:\Sitzungen für %USERNAME%",
        );
        key.set("vault_lock_minutes", "REG_DWORD", "15");
        key.set("workspace_folders", "REG_MULTI_SZ", r"C:\Network\0D:\Labs");
        key.set("vault", "REG_BINARY", "01");
        // Longer than the first buffer.
        let long = "x".repeat(5000);
        let write = || key.set("long", "REG_SZ", &long);
        let just_written =
            |reading: &Reading| matches!(reading, Reading::Values(read) if read.being_written);
        let Reading::Values(read) = key.read_after(write, just_written) else {
            unreachable!()
        };
        let found: BTreeMap<String, Data> = read.values.into_iter().collect();
        let expected: BTreeMap<String, Data> = [
            ("legacy_crypto", text("forbidden")),
            ("log_folder", text(r"D:\Sitzungen für %USERNAME%")),
            ("vault_lock_minutes", Data::Number(15)),
            (
                "workspace_folders",
                Data::List(vec![r"C:\Network".into(), r"D:\Labs".into()]),
            ),
            ("vault", Data::Other),
            ("long", text(&long)),
        ]
        .map(|(name, data)| (name.to_owned(), data))
        .into();
        assert_eq!(found, expected);

        // Windows deletes the key with its last value, and makes it again.
        let write_again = || {
            key.reg(&["add"], &["/f"]);
            key.reg(&["delete"], &["/f"]);
        };
        key.read_after(write_again, more_may_come);
        // There is nothing it could be made in.
        let nowhere = format!(r"{}\no\policies", key.0);
        let reading = read_users_key_for_tests(&nowhere, &Writers::default());
        assert_eq!(reading, NOTHING);
    }

    /// Everybody can write below their own part of the registry.
    #[test]
    fn whoever_can_write_to_the_key_is_found() {
        let key = Key::new();
        key.set("legacy_crypto", "REG_SZ", "forbidden");
        let Reading::Values(read) = key.read(AskUser::Always) else {
            panic!("{:?}", key.read(AskUser::Always))
        };
        assert!(
            read.changeable_by.contains(&Account::ThisUser),
            "{:?}",
            read.changeable_by
        );
    }
}
