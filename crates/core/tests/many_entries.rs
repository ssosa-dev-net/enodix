//! Workspace files with very many entries: a list of tens of thousands of
//! snippets, saved jobs, roles and so on opens, and a host with as many
//! custom fields, tags or forwards is resolved and saved, without holding up
//! the window. Each entry used to be compared with all those before it, so
//! the time grew with the square of their number. Also that what those
//! comparisons decided is unchanged.

use std::fs;
use std::path::Path;
use std::time::{Duration, Instant};

use enodix_core::workspace::{
    CustomField, ForwardSetting, Host, HostId, Origin, ResolvedHost, WebLink, Workspace,
};
use tempfile::TempDir;

/// Comparing this many entries with each other takes minutes in any build.
const MANY: usize = 100_000;

/// Far above what a debug build needs (under ten seconds), for a busy machine.
const LIMIT: Duration = Duration::from_secs(60);

const HOST: &str = "Madrid/core-r1.yaml";

fn write(root: &Path, file: &str, text: &str) {
    let path = root.join(file);
    fs::create_dir_all(path.parent().unwrap()).unwrap();
    fs::write(path, text).unwrap();
}

/// `line` for each of [`MANY`] numbers.
fn many(line: impl Fn(usize) -> String) -> String {
    (0..MANY).map(line).collect()
}

fn in_time<T>(what: &str, work: impl FnOnce() -> T) -> T {
    let started = Instant::now();
    let done = work();
    let took = started.elapsed();
    println!("{what}: {took:?}");
    assert!(took < LIMIT, "{what} took {took:?}");
    done
}

/// Opens a workspace whose `file` has [`MANY`] entries and then one named as
/// the first is, in capitals: that one alone is a problem.
fn open_many(file: &str, text: String, twice: &str) -> (TempDir, Workspace) {
    let temp = tempfile::tempdir().unwrap();
    write(temp.path(), HOST, "address: 10.0.0.1\n");
    write(temp.path(), file, &text);
    let workspace = in_time(file, || Workspace::open(temp.path()).unwrap());
    let problems: Vec<&str> = workspace
        .problems()
        .iter()
        .map(|problem| problem.message.as_str())
        .collect();
    assert_eq!(problems, [twice], "{file}");
    (temp, workspace)
}

#[test]
fn a_snippets_file_with_very_many_entries_opens_at_once() {
    let text = many(|n| format!("s{n}: show {n}\n")) + "S0: again\n";
    let (_temp, workspace) = open_many("_snippets.yaml", text, "snippet `S0` is defined twice");
    assert_eq!(workspace.snippets().len(), MANY);
    assert_eq!(workspace.snippet("s0").unwrap().text, "show 0");
}

#[test]
fn a_jobs_file_with_very_many_entries_opens_at_once() {
    let text = many(|n| format!("j{n}: {{snippet: s, folder: ''}}\n"))
        + "J0: {snippet: again, folder: ''}\n";
    let (_temp, workspace) = open_many("_jobs.yaml", text, "saved job `J0` is defined twice");
    assert_eq!(workspace.saved_jobs().len(), MANY);
}

#[test]
fn a_checks_file_with_very_many_entries_opens_at_once() {
    let text =
        many(|n| format!("c{n}: {{ios: {{must_have: x}}}}\n")) + "C0: {ios: {must_have: again}}\n";
    let (_temp, workspace) = open_many("_checks.yaml", text, "check `C0` is defined twice");
    assert_eq!(workspace.check_rules().len(), MANY);
}

#[test]
fn a_roles_file_with_very_many_entries_opens_at_once() {
    let text = many(|n| format!("r{n}: {{icon: router, color: '#abc'}}\n"))
        + "R0: {icon: router, color: '#abc'}\n";
    let (_temp, workspace) = open_many("_roles.yaml", text, "role `R0` is defined twice");
    assert!(workspace.roles().len() >= MANY);
}

#[test]
fn a_buttons_file_with_very_many_entries_opens_at_once() {
    let pins = many(|n| format!("  - s{n}\n"));
    let temp = tempfile::tempdir().unwrap();
    write(temp.path(), HOST, "address: 10.0.0.1\nplatform: eos\n");
    let snippets = many(|n| format!("s{n}: show {n}\n"));
    write(temp.path(), "_snippets.yaml", &snippets);
    let text = format!("eos:\n{pins}  - S0\n");
    write(temp.path(), "_buttons.yaml", &text);
    let buttons = in_time("_buttons.yaml", || {
        let workspace = Workspace::open(temp.path()).unwrap();
        workspace.host_buttons(&HostId::new(HOST))
    });
    assert_eq!(buttons.len(), MANY);
    let last = buttons.last().unwrap();
    let sent = last.snippet.as_ref().unwrap();
    assert_eq!(sent.first_line, format!("show {}", MANY - 1));
}

/// Fewer than the others: each rule's pattern is compiled.
#[test]
fn a_highlights_file_with_many_entries_opens_at_once() {
    let rules = 10_000;
    let text: String = (0..rules)
        .map(|n| format!("h{n}: {{pattern: x, color: red}}\n"))
        .collect();
    let text = text + "H0: {pattern: x, color: red}\n";
    let twice = "highlight rule `H0` is defined twice";
    let (_temp, workspace) = open_many("_highlights.yaml", text, twice);
    assert!(workspace.highlight_rules().len() >= rules);
}

#[test]
fn a_platforms_file_with_very_many_entries_opens_at_once() {
    let text = many(|n| format!("p{n}: {{prompt: x, other_names: a{n}}}\n")) + "P0: {prompt: x}\n";
    let twice = "platform `P0` is defined twice";
    let (_temp, workspace) = open_many("_platforms.yaml", text, twice);
    assert!(workspace.platforms().len() >= MANY);
}

#[test]
fn a_platform_with_very_many_other_names_opens_at_once() {
    let names = many(|n| format!("    - a{n}\n"));
    let text = format!("mine:\n  prompt: x\n  other_names:\n{names}    - A0\n    - eos\n");
    let taken = "platform `mine`: the other name `eos` finds platform `eos`";
    let (_temp, workspace) = open_many("_platforms.yaml", text, taken);
    let mut platforms = workspace.platforms().iter();
    let mine = platforms.find(|listed| listed.definition.name == "mine");
    assert_eq!(mine.unwrap().definition.other_names.len(), MANY + 1);
}

#[test]
fn button_lists_find_a_platform_with_very_many_other_names_at_once() {
    let temp = tempfile::tempdir().unwrap();
    write(temp.path(), HOST, "address: 10.0.0.1\nplatform: mine\n");
    let names = many(|n| format!("    - a{n}\n"));
    let platform = format!("mine:\n  prompt: x\n  other_names:\n{names}");
    write(temp.path(), "_platforms.yaml", &platform);
    let lists = many(|n| format!("x{n}: other\n")) + "A7: by its other name\nMINE: by its name\n";
    write(temp.path(), "_buttons.yaml", &lists);
    let buttons = in_time("button lists", || {
        let workspace = Workspace::open(temp.path()).unwrap();
        workspace.host_buttons(&HostId::new(HOST))
    });
    let pins: Vec<&str> = buttons.iter().map(|button| button.pin.as_str()).collect();
    assert_eq!(pins, ["by its other name", "by its name"]);
}

#[test]
fn a_filter_with_very_many_values_opens_at_once() {
    let tags = many(|n| format!("    - t{n}\n"));
    let text = format!("mine:\n  tags:\n{tags}    - t0\n");
    let temp = tempfile::tempdir().unwrap();
    write(temp.path(), HOST, "address: 10.0.0.1\n");
    write(temp.path(), "_filters.yaml", &text);
    let workspace = in_time("_filters.yaml", || Workspace::open(temp.path()).unwrap());
    assert_eq!(workspace.problems(), []);
    assert_eq!(workspace.filter("mine").unwrap().conditions.len(), MANY);
}

/// A workspace whose one host has `text` after its address.
fn with_host(text: &str) -> (TempDir, Workspace, Host) {
    let temp = tempfile::tempdir().unwrap();
    write(temp.path(), HOST, &format!("address: 10.0.0.1\n{text}"));
    let workspace = Workspace::open(temp.path()).unwrap();
    assert_eq!(workspace.problems(), []);
    let host = workspace.host(&HostId::new(HOST)).unwrap().clone();
    (temp, workspace, host)
}

/// Saves the only host of a workspace, which has `text` after its address,
/// as `edit` leaves it; the result is the file's new text and the host.
fn saved(what: &str, text: &str, edit: impl FnOnce(&mut Host)) -> (String, Host) {
    let (temp, mut workspace, shown) = with_host(text);
    let mut host = shown.clone();
    edit(&mut host);
    in_time(what, || workspace.save_host(&shown, &host).unwrap());
    let written = fs::read_to_string(temp.path().join(HOST)).unwrap();
    let host = workspace.host(&HostId::new(HOST)).unwrap().clone();
    (written, host)
}

#[test]
fn a_host_with_very_many_custom_fields_is_saved_at_once() {
    let fields = many(|n| format!("  {n}: 0{n}\n"));
    let (written, host) = saved("custom fields", &format!("custom:\n{fields}"), |host| {
        host.custom[1].value = "changed".into();
        host.custom.push(CustomField::new("new", "one"));
    });
    // The others keep the form they had, their names too.
    let kept = fields.replacen("  1: 01\n", "  1: changed\n", 1);
    assert_eq!(
        written,
        format!("address: 10.0.0.1\ncustom:\n{kept}  new: one\n")
    );
    assert_eq!(host.custom.len(), MANY + 1);
}

#[test]
fn a_host_with_very_many_tags_is_saved_at_once() {
    let tags = many(|n| format!("  - {n}\n"));
    let (written, host) = saved("tags", &format!("tags:\n{tags}"), |host| {
        host.tags.extend(["new".into(), " 0 ".into(), "new".into()]);
    });
    assert_eq!(
        written,
        format!("address: 10.0.0.1\ntags:\n{tags}  - new\n")
    );
    assert_eq!(host.tags.len(), MANY + 1);
}

#[test]
fn a_host_with_very_many_web_links_is_saved_at_once() {
    let links = many(|n| format!("  l{n}: https://l{n}.example\n"));
    let (_, host) = saved("web links", &format!("web_links:\n{links}"), |host| {
        let new = WebLink::new("new", "https://new.example");
        host.settings.web_links.push(new);
    });
    assert_eq!(host.settings.web_links.len(), MANY + 1);
}

fn forward_names(host: &ResolvedHost) -> Vec<&str> {
    let forwards = host.settings.forwards.iter();
    forwards.map(|f| f.value.name.as_str()).collect()
}

#[test]
fn a_host_with_very_many_forwards_is_resolved_and_saved_at_once() {
    let forwards = many(|n| format!("  f{n}: D {}\n", 1024 + n % 50_000));
    let text = format!("forwards:\n{forwards}  odd: nothing\n");
    let temp = tempfile::tempdir().unwrap();
    write(temp.path(), HOST, &format!("address: 10.0.0.1\n{text}"));
    let id = HostId::new(HOST);
    let mut workspace = Workspace::open(temp.path()).unwrap();
    let resolved = in_time("resolving", || workspace.resolve_host(&id).unwrap());
    assert_eq!(resolved.settings.forwards.len(), MANY);

    let shown = resolved.host;
    let mut host = shown.clone();
    let new = ForwardSetting::new("new", "D 1080");
    host.settings.forwards.push(new);
    in_time("forwards", || workspace.save_host(&shown, &host).unwrap());
    // The one that cannot be used stays in the file.
    let written = fs::read_to_string(temp.path().join(HOST)).unwrap();
    assert!(written.ends_with("  new: D 1080\n  odd: nothing\n"));
    let resolved = workspace.resolve_host(&id).unwrap();
    assert_eq!(resolved.settings.forwards.len(), MANY + 1);
}

/// A forward set again nearer the host goes to the end of the list, `off`
/// and one that cannot be used drop it, and one dropped can come back.
#[test]
fn forwards_of_several_folders_keep_their_order() {
    let temp = tempfile::tempdir().unwrap();
    write(
        temp.path(),
        "_folder.yaml",
        "forwards:\n  a: D 1\n  b: D 2\n  c: D 3\n  d: D 4\n  e: D 5\n",
    );
    write(
        temp.path(),
        "Madrid/_folder.yaml",
        "forwards:\n  b: D 12\n  c: 'off'\n  d: nothing\n",
    );
    write(
        temp.path(),
        HOST,
        "address: 10.0.0.1\nforwards:\n  c: D 23\n  a: D 21\n  f: 'off'\n",
    );
    let workspace = Workspace::open(temp.path()).unwrap();
    let resolved = workspace.resolve_host(&HostId::new(HOST)).unwrap();
    assert_eq!(forward_names(&resolved), ["e", "b", "c", "a"]);
    let origins: Vec<&Origin> = resolved
        .settings
        .forwards
        .iter()
        .map(|forward| &forward.origin)
        .collect();
    let folder = |path: &str| Origin::Folder { path: path.into() };
    let expected = [folder(""), folder("Madrid"), Origin::Host, Origin::Host];
    assert_eq!(origins, expected.iter().collect::<Vec<_>>());
}

/// The first definition an other name finds is the one named: that of the
/// name wherever it stands, or an earlier one with the same other name.
#[test]
fn an_other_name_finds_the_first_definition_that_has_it() {
    let temp = tempfile::tempdir().unwrap();
    write(
        temp.path(),
        "_platforms.yaml",
        "one: {prompt: x, other_names: [shared, one]}\n\
         two: {prompt: x, other_names: [Shared, THREE]}\n\
         three: {prompt: x, other_names: [shared, three]}\n",
    );
    let workspace = Workspace::open(temp.path()).unwrap();
    let problems: Vec<&str> = workspace
        .problems()
        .iter()
        .map(|problem| problem.message.as_str())
        .collect();
    assert_eq!(
        problems,
        [
            "platform `two`: the other name `Shared` finds platform `one`",
            "platform `two`: the other name `THREE` finds platform `three`",
            "platform `three`: the other name `shared` finds platform `one`",
            "platform `three`: the other name `three` finds platform `two`",
        ]
    );
}

/// Names are one in whichever case and Unicode form they are written.
#[test]
fn names_that_look_the_same_are_still_defined_twice() {
    for (file, first, again, problem) in [
        (
            "_snippets.yaml",
            "\"Caf\\u00e9\": x\n",
            "\"cafe\\u0301\": y\n",
            "snippet `cafe\u{301}` is defined twice",
        ),
        (
            "_platforms.yaml",
            "\"Caf\\u00e9\": {prompt: x}\n",
            "\" cafe\\u0301 \": {prompt: y}\n",
            "platform `cafe\u{301}` is defined twice",
        ),
        (
            "_highlights.yaml",
            "\"Caf\\u00e9\": {pattern: x, color: red}\n",
            "\"cafe\\u0301\": {pattern: y, color: red}\n",
            "highlight rule `cafe\u{301}` is defined twice",
        ),
        (
            "_jobs.yaml",
            "\"Caf\\u00e9\": {snippet: s, folder: ''}\n",
            "\"cafe\\u0301\": {snippet: s, folder: ''}\n",
            "saved job `cafe\u{301}` is defined twice",
        ),
    ] {
        open_many(file, format!("{first}{again}"), problem);
    }
}
