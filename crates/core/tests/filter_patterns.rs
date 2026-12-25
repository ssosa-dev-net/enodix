//! Saved-filter conditions beyond "equals": negation, alternatives, regular
//! expressions, address prefixes and ranges, and how they are kept in
//! `_filters.yaml`.

use std::fs;
use std::path::Path;

use enodix_core::workspace::{
    Condition, EditError, MatchKind, SavedFilter, Workspace, FILTERS_FILE,
};
use tempfile::TempDir;

const HOSTS: [(&str, &str); 7] = [
    (
        "a-sw1",
        "address: 10.20.0.5\nvendor: Cisco\nsite: Madrid\ntags: [edge]\n",
    ),
    (
        "b-sw2",
        "address: 10.20.255.200\nvendor: Arista\nsite: Madrid\n",
    ),
    (
        "c-rt1",
        "address: 10.21.0.1\nvendor: Juniper\nsite: Bilbao\ntags: [core]\n",
    ),
    ("d-v6", "address: 2001:db8:1::10\nvendor: Arista\n"),
    ("e-v6", "address: 2001:db9::1\nvendor: Cisco\n"),
    (
        "f-dns",
        "address: router.example.com\nvendor: Cisco\nsite: Bilbao\n",
    ),
    (
        "g-lab",
        "address: 192.168.1.20\ncustom:\n  circuit: CID-77\n",
    ),
];

fn workspace() -> (TempDir, Workspace) {
    let temp = TempDir::new().unwrap();
    for (name, body) in HOSTS {
        fs::write(temp.path().join(format!("{name}.yaml")), body).unwrap();
    }
    let workspace = Workspace::open(temp.path()).unwrap();
    (temp, workspace)
}

fn run(workspace: &Workspace, conditions: Vec<Condition>) -> Vec<String> {
    let view = workspace.apply_filter(&SavedFilter {
        name: "Test".into(),
        conditions,
    });
    let view = view.unwrap();
    view.hosts
        .iter()
        .map(|id| id.as_str().trim_end_matches(".yaml").to_string())
        .collect()
}

fn address(kind: MatchKind, value: &str) -> Condition {
    Condition::new("address", value).of_kind(kind)
}

#[test]
fn a_negated_condition_holds_when_no_value_matches() {
    let (_temp, workspace) = workspace();

    // Hosts without the field count as not matching.
    assert_eq!(
        run(
            &workspace,
            vec![Condition::new("vendor", "cisco").negated()]
        ),
        ["b-sw2", "c-rt1", "d-v6", "g-lab"]
    );
    assert_eq!(
        run(&workspace, vec![Condition::new("tag", "edge").negated()]),
        ["b-sw2", "c-rt1", "d-v6", "e-v6", "f-dns", "g-lab"]
    );
}

#[test]
fn alternatives_hold_when_any_value_matches() {
    let (_temp, workspace) = workspace();

    assert_eq!(
        run(
            &workspace,
            vec![Condition::new("vendor", "juniper").or("ARISTA")]
        ),
        ["b-sw2", "c-rt1", "d-v6"]
    );
    // Negated alternatives: neither.
    assert_eq!(
        run(
            &workspace,
            vec![Condition::new("vendor", "cisco").or("arista").negated()]
        ),
        ["c-rt1", "g-lab"]
    );
    // Alternatives of free text.
    assert_eq!(
        run(
            &workspace,
            vec![Condition::new("text", "madrid edge").or("bilbao core")]
        ),
        ["a-sw1", "c-rt1"]
    );
}

#[test]
fn a_regular_expression_is_found_anywhere_ignoring_case() {
    let (_temp, workspace) = workspace();
    let regex = |field: &str, value: &str| Condition::new(field, value).of_kind(MatchKind::Regex);

    assert_eq!(
        run(&workspace, vec![regex("name", "-SW[0-9]$")]),
        ["a-sw1", "b-sw2"]
    );
    assert_eq!(
        run(&workspace, vec![regex("name", "^[a-c]-")]),
        ["a-sw1", "b-sw2", "c-rt1"]
    );
    assert_eq!(
        run(&workspace, vec![regex("name", "^a-").or("^g-")]),
        ["a-sw1", "g-lab"]
    );
    assert_eq!(
        run(&workspace, vec![regex("custom.circuit", r"cid-\d+")]),
        ["g-lab"]
    );
    assert_eq!(
        run(&workspace, vec![regex("name", "sw").negated()]),
        ["c-rt1", "d-v6", "e-v6", "f-dns", "g-lab"]
    );
}

#[test]
fn an_ipv4_prefix_matches_the_addresses_in_it() {
    let (_temp, workspace) = workspace();

    assert_eq!(
        run(&workspace, vec![address(MatchKind::Cidr, "10.20.0.0/16")]),
        ["a-sw1", "b-sw2"]
    );
    assert_eq!(
        run(
            &workspace,
            vec![address(MatchKind::Cidr, "10.20.0.0/16").or("192.168.0.0/16")]
        ),
        ["a-sw1", "b-sw2", "g-lab"]
    );
    // A bare address is a prefix of one; host bits in the base are ignored.
    assert_eq!(
        run(&workspace, vec![address(MatchKind::Cidr, "10.21.0.1")]),
        ["c-rt1"]
    );
    assert_eq!(
        run(&workspace, vec![address(MatchKind::Cidr, "10.20.9.9/16")]),
        ["a-sw1", "b-sw2"]
    );
    // /0 is every IPv4 address; hostnames and IPv6 are not in it.
    assert_eq!(
        run(&workspace, vec![address(MatchKind::Cidr, "0.0.0.0/0")]),
        ["a-sw1", "b-sw2", "c-rt1", "g-lab"]
    );
    // Outside the prefix, hostnames included.
    assert_eq!(
        run(
            &workspace,
            vec![address(MatchKind::Cidr, "10.0.0.0/8").negated()]
        ),
        ["d-v6", "e-v6", "f-dns", "g-lab"]
    );
}

#[test]
fn an_ipv6_prefix_matches_the_addresses_in_it() {
    let (_temp, workspace) = workspace();

    assert_eq!(
        run(&workspace, vec![address(MatchKind::Cidr, "2001:db8::/32")]),
        ["d-v6"]
    );
    assert_eq!(
        run(&workspace, vec![address(MatchKind::Cidr, "2001:db8::/31")]),
        ["d-v6", "e-v6"]
    );
    assert_eq!(
        run(&workspace, vec![address(MatchKind::Cidr, "::/0")]),
        ["d-v6", "e-v6"]
    );
}

#[test]
fn an_ipv4_mapped_address_is_the_ipv4_address() {
    let temp = TempDir::new().unwrap();
    fs::write(
        temp.path().join("m.yaml"),
        "address: \"::ffff:10.0.0.1\"
",
    )
    .unwrap();
    fs::write(
        temp.path().join("o.yaml"),
        "address: 192.168.0.1
",
    )
    .unwrap();
    let workspace = Workspace::open(temp.path()).unwrap();

    assert_eq!(
        run(&workspace, vec![address(MatchKind::Cidr, "10.0.0.0/8")]),
        ["m"]
    );
    assert_eq!(
        run(
            &workspace,
            vec![address(MatchKind::Cidr, "10.0.0.0/8").negated()]
        ),
        ["o"]
    );
    assert_eq!(
        run(
            &workspace,
            vec![address(MatchKind::Cidr, "::ffff:10.0.0.0/104")]
        ),
        ["m"]
    );
    assert_eq!(
        run(
            &workspace,
            vec![address(MatchKind::Range, "10.0.0.0-10.0.0.9")]
        ),
        ["m"]
    );
}

#[test]
fn an_address_range_is_inclusive_and_of_one_family() {
    let (_temp, workspace) = workspace();

    assert_eq!(
        run(
            &workspace,
            vec![address(MatchKind::Range, "10.20.0.5-10.20.255.200")]
        ),
        ["a-sw1", "b-sw2"]
    );
    assert_eq!(
        run(
            &workspace,
            vec![address(MatchKind::Range, "10.20.0.6-10.20.255.199")]
        ),
        Vec::<String>::new()
    );
    assert_eq!(
        run(
            &workspace,
            vec![address(MatchKind::Range, "2001:db8::-2001:db8:ffff::")]
        ),
        ["d-v6"]
    );
    assert_eq!(
        run(
            &workspace,
            vec![address(MatchKind::Range, "10.21.0.0-10.21.0.9").or("192.168.1.1-192.168.1.30")]
        ),
        ["c-rt1", "g-lab"]
    );
}

#[test]
fn conditions_combine_with_and() {
    let (_temp, workspace) = workspace();

    assert_eq!(
        run(
            &workspace,
            vec![
                address(MatchKind::Cidr, "10.0.0.0/8"),
                Condition::new("vendor", "cisco").negated(),
                Condition::new("site", "madrid").or("bilbao"),
            ]
        ),
        ["b-sw2", "c-rt1"]
    );
}

#[test]
fn plain_conditions_match_as_before() {
    let (_temp, workspace) = workspace();

    assert_eq!(
        run(&workspace, vec![Condition::new("vendor", "CISCO")]),
        ["a-sw1", "e-v6", "f-dns"]
    );
    assert_eq!(
        run(&workspace, vec![Condition::new("address", "10.20.*")]),
        ["a-sw1", "b-sw2"]
    );
}

fn refusal(workspace: &mut Workspace, condition: Condition) -> String {
    match workspace.save_filter(
        None,
        &SavedFilter {
            name: "Bad".into(),
            conditions: vec![condition],
        },
    ) {
        Err(EditError::Invalid(reason)) => reason,
        other => panic!("{other:?}"),
    }
}

#[test]
fn a_bad_pattern_is_refused_with_its_reason() {
    let (temp, mut workspace) = workspace();

    let reason = refusal(
        &mut workspace,
        Condition::new("name", "a(b").of_kind(MatchKind::Regex),
    );
    assert!(reason.contains("regular expression"), "{reason}");
    assert!(reason.contains("unclosed group"), "{reason}");

    let reason = refusal(
        &mut workspace,
        Condition::new("name", "(a{1000}){1000}").of_kind(MatchKind::Regex),
    );
    assert!(reason.contains("too large"), "{reason}");

    let reason = refusal(
        &mut workspace,
        Condition::new("name", "a".repeat(1001)).of_kind(MatchKind::Regex),
    );
    assert!(reason.contains("longer than"), "{reason}");

    for (kind, value, expected) in [
        (MatchKind::Cidr, "10.0.0.0/33", "prefix length"),
        (MatchKind::Cidr, "10.0.0.0/x", "prefix length"),
        (MatchKind::Cidr, "::/129", "prefix length"),
        (MatchKind::Cidr, "10.0.0/8", "not an IP address"),
        (MatchKind::Range, "10.0.0.9-10.0.0.1", "ends before"),
        (MatchKind::Range, "10.0.0.1-::1", "mixes"),
        (MatchKind::Range, "10.0.0.1", "first-last"),
    ] {
        let reason = refusal(&mut workspace, address(kind, value));
        assert!(reason.contains(expected), "{value}: {reason}");
    }
    // A second alternative is checked too.
    let reason = refusal(
        &mut workspace,
        address(MatchKind::Cidr, "10.0.0.0/8").or("nope"),
    );
    assert!(reason.contains("not an IP address"), "{reason}");

    // A prefix is for addresses only.
    let reason = refusal(
        &mut workspace,
        Condition::new("vendor", "10.0.0.0/8").of_kind(MatchKind::Cidr),
    );
    assert!(reason.contains("address"), "{reason}");

    assert!(!temp.path().join(FILTERS_FILE).exists());
}

fn only_filter(root: &Path) -> String {
    fs::read_to_string(root.join(FILTERS_FILE)).unwrap()
}

#[test]
fn new_conditions_are_saved_and_read_back() {
    let (temp, mut workspace) = workspace();
    let conditions = vec![
        address(MatchKind::Cidr, "10.0.0.0/8").or("192.168.0.0/16"),
        Condition::new("vendor", "cisco").negated(),
        Condition::new("name", "^[a-c]-")
            .of_kind(MatchKind::Regex)
            .negated(),
        Condition::new("tag", "edge").negated(),
        Condition::new("tag", "core"),
        Condition::new("custom.circuit", "CID-*").or("X-*"),
        Condition::new("text", "madrid").or("bilbao"),
    ];
    workspace
        .save_filter(
            None,
            &SavedFilter {
                name: "Mixed".into(),
                conditions: conditions.clone(),
            },
        )
        .unwrap();

    let reopened = Workspace::open(temp.path()).unwrap();
    assert!(reopened.problems().is_empty(), "{:?}", reopened.problems());
    assert_eq!(reopened.filters()[0].conditions, conditions);
    assert_eq!(
        reopened.apply_filter(&reopened.filters()[0]).unwrap(),
        workspace.apply_filter(&workspace.filters()[0]).unwrap()
    );
}

#[test]
fn old_filter_files_load_and_are_written_the_same() {
    let (temp, mut workspace) = workspace();
    workspace
        .save_filter(
            None,
            &SavedFilter {
                name: "Plain".into(),
                conditions: vec![
                    Condition::new("vendor", "cisco"),
                    Condition::new("tag", "edge"),
                    Condition::new("custom.circuit", "CID-*"),
                ],
            },
        )
        .unwrap();
    assert_eq!(
        only_filter(temp.path()),
        "Plain:\n  vendor: cisco\n  tags:\n  - edge\n  custom:\n    circuit: CID-*\n"
    );
}

#[test]
fn filters_can_be_written_by_hand_in_the_file() {
    let temp = TempDir::new().unwrap();
    fs::write(
        temp.path().join(FILTERS_FILE),
        "Hand:\n  address: {value: 10.20.0.0/16, match: cidr}\n  vendor: [cisco, arista]\n  \
         name: {any: ['^a', '^b'], match: regex, not: true}\n  tags: [{value: edge, not: true}, core]\n",
    )
    .unwrap();
    let workspace = Workspace::open(temp.path()).unwrap();

    assert!(
        workspace.problems().is_empty(),
        "{:?}",
        workspace.problems()
    );
    assert_eq!(
        workspace.filters()[0].conditions,
        vec![
            address(MatchKind::Cidr, "10.20.0.0/16"),
            Condition::new("vendor", "cisco").or("arista"),
            Condition::new("name", "^a")
                .or("^b")
                .of_kind(MatchKind::Regex)
                .negated(),
            Condition::new("tag", "edge").negated(),
            Condition::new("tag", "core"),
        ]
    );
}

#[test]
fn a_filter_with_a_bad_pattern_in_the_file_is_a_problem_and_left_out() {
    let temp = TempDir::new().unwrap();
    fs::write(
        temp.path().join(FILTERS_FILE),
        "Regex:\n  name: {value: 'a(', match: regex}\nRange:\n  address: {value: 10.0.0.9-10.0.0.1, match: range}\n\
         Kind:\n  vendor: {value: x, match: fuzzy}\nKey:\n  vendor: {value: x, nope: 1}\nOk:\n  vendor: cisco\n",
    )
    .unwrap();
    let workspace = Workspace::open(temp.path()).unwrap();

    let problems: Vec<String> = workspace
        .problems()
        .iter()
        .map(ToString::to_string)
        .collect();
    assert_eq!(problems.len(), 4, "{problems:?}");
    assert!(problems[0].contains("filter `Regex`") && problems[0].contains("regular expression"));
    assert!(problems[1].contains("ends before"));
    assert!(problems[2].contains("glob, regex, cidr or range"));
    assert!(problems[3].contains("unknown key"));
    assert_eq!(workspace.filters().len(), 1);
}
