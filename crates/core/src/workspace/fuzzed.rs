//! Workspace files with a fuzzer's text in them ([`crate::fuzzing`]).

use super::*;
use crate::fuzzing::Script;

/// The files a script can write, by the number it names them with.
const FILES: [&str; 13] = [
    "sw1.yaml",
    "sub/sw2.yaml",
    FOLDER_SETTINGS_FILE,
    "sub/_folder.yaml",
    ROLES_FILE,
    HIGHLIGHTS_FILE,
    PLATFORMS_FILE,
    SNIPPETS_FILE,
    BUTTONS_FILE,
    JOBS_FILE,
    FILTERS_FILE,
    WORKSPACE_FILE,
    CHECKS_FILE,
];

/// Makes the folder `root` with a file that gives the built-in highlight
/// rules a short pattern: compiling theirs takes ten times as long as all the
/// rest of a run.
pub(crate) fn make_root(root: &Path) {
    let short = |rule: &crate::highlight::BuiltInRule| format!("{}: {{pattern: x}}\n", rule.name);
    let rules: String = crate::highlight::BUILT_IN_RULES.iter().map(short).collect();
    fs::create_dir_all(root).unwrap();
    fs::write(root.join(HIGHLIGHTS_FILE), rules).unwrap();
}

/// Text a script gives: what is no UTF-8 is replaced, or few would be read.
fn text(bytes: &[u8]) -> String {
    String::from_utf8_lossy(bytes).into_owned()
}

/// One edit of the values of a file: an entry removed, added or given another
/// value, in a mapping or list the script picks.
fn edit(value: &mut Value, script: &mut Script) {
    let (what, pick) = (script.byte(), usize::from(script.byte()));
    match value {
        Value::Mapping(entries) if !entries.is_empty() => {
            let index = pick % entries.len();
            let (key, held) = entries.iter_mut().nth(index).unwrap();
            let key = key.clone();
            match what % 4 {
                0 => {
                    entries.shift_remove(&key);
                }
                1 => {
                    entries.insert(text(&script.chunk()).into(), text(&script.chunk()).into());
                }
                2 if held.is_mapping() || held.is_sequence() => edit(held, script),
                _ => *held = text(&script.chunk()).into(),
            }
        }
        Value::Sequence(items) if !items.is_empty() => {
            let index = pick % items.len();
            match what % 4 {
                0 => {
                    items.remove(index);
                }
                1 => items.insert(index, text(&script.chunk()).into()),
                2 if items[index].is_mapping() || items[index].is_sequence() => {
                    edit(&mut items[index], script)
                }
                _ => items[index] = text(&script.chunk()).into(),
            }
        }
        Value::Mapping(entries) => {
            entries.insert(
                text(&script.chunk()).into(),
                u64::from(script.byte()).into(),
            );
        }
        value => *value = text(&script.chunk()).into(),
    }
}

/// How many levels `value` is nested.
fn levels(value: &Value) -> usize {
    match value {
        Value::Mapping(entries) => {
            let below = entries.iter().flat_map(|(key, held)| [key, held]);
            1 + below.map(levels).max().unwrap_or(0)
        }
        Value::Sequence(items) => 1 + items.iter().map(levels).max().unwrap_or(0),
        Value::Tagged(tagged) => levels(&tagged.value),
        _ => 0,
    }
}

/// The YAML reader and the saves that change only the lines of an edit.
pub(crate) fn yaml(data: &[u8]) {
    let mut script = Script::new(data);
    let edits = script.byte() % 4;
    let file = text(&script.chunk());
    let Ok(read) = parse_mapping(&file) else {
        return;
    };
    let depth = read.values().map(levels).max().unwrap_or(0) + 1;
    let deep = depth > depth::MAX_NESTING;
    // What an alias stands for is nested where the text does not show it.
    assert!(!deep || file.contains('*'), "{depth} levels");
    // Written and read again it says the same.
    if let (false, Ok(written)) = (deep, written::to_text(&read)) {
        let again = parse_mapping(&written);
        assert_eq!(again.as_ref(), Ok(&read), "written as {written:?}");
    }

    let mut wanted = Value::Mapping(read.clone());
    for _ in 0..edits {
        edit(&mut wanted, &mut script);
    }
    let Value::Mapping(wanted) = wanted else {
        unreachable!("an edit leaves the file a mapping");
    };
    // A save changes the values that were edited, and no other.
    if let Ok(saved) = in_place::rewrite(&file, &wanted) {
        let again = parse_mapping(&saved.text);
        assert!(
            again
                .as_ref()
                .is_ok_and(|again| in_place::same(again, &wanted)),
            "saved as {:?}: {again:?}",
            saved.text
        );
    }
}

/// A workspace folder: opened, its hosts resolved, and one edited.
pub(crate) fn workspace(data: &[u8], folder: &Path) {
    let root = folder.join("workspace");
    make_root(&root);
    fs::create_dir(root.join("sub")).unwrap();
    let mut script = Script::new(data);
    // What the edit writes.
    let (how, words) = (script.byte(), text(&script.chunk()));
    for _ in 0..FILES.len() {
        if script.done() {
            break;
        }
        let file = FILES[usize::from(script.byte()) % FILES.len()];
        fs::write(root.join(file), script.chunk()).unwrap();
    }
    opened(&root, how, &words);
    fs::remove_dir_all(&root).unwrap();
}

fn hosts(folder: &Folder) -> Vec<Host> {
    let below = folder.folders.iter().flat_map(hosts);
    folder.hosts.iter().cloned().chain(below).collect()
}

fn opened(root: &Path, how: u8, words: &str) {
    let mut workspace = Workspace::open(root).unwrap();
    let hosts = hosts(workspace.tree());
    // A file that is there gives its host or says why not.
    for file in &FILES[..2] {
        let known = hosts.iter().any(|host| host.id.as_str() == *file)
            || workspace
                .problems()
                .iter()
                .any(|problem| problem.file == *file);
        assert_eq!(known, root.join(file).exists(), "{file}");
    }
    for host in &hosts {
        let resolved = workspace.resolve_host(&host.id).unwrap();
        let values = resolved.variables();
        resolved.ssh_target("user".into(), "password".into());
        resolved.telnet_target();
        resolved.serial_target();
        resolved.proxy_route();
        resolved.port_forwards();
        resolved.break_sequence();
        for link in resolved.web_links() {
            let _ = resolved.web_link_url(&link.name);
        }
        workspace.host_role(&host.id);
        workspace.command_guard(&host.id);
        workspace.host_buttons(&host.id);
        for snippet in workspace.snippets() {
            let _ = workspace.expand_snippet(&snippet.name, Some(&host.id), &values);
            let _ = workspace.plan_snippet_steps(&snippet.name, Some(&host.id), &values);
        }
    }
    for filter in workspace.filters() {
        let _ = workspace.apply_filter(filter);
    }
    workspace
        .highlighter()
        .spans("%LINK-3-UPDOWN: Gi0/1 10.0.0.1 down");
    workspace.search(words, 10);

    let Some(shown) = hosts.first() else {
        return;
    };
    let mut wanted = shown.clone();
    match how % 4 {
        0 => wanted.description = Some(words.to_owned()),
        1 => wanted.tags.push(words.to_owned()),
        2 => wanted.custom.push(CustomField::new("rack note", words)),
        _ => wanted.settings.credential_profile = Some(words.to_owned()),
    }
    let saved = match workspace.save_host(shown, &wanted) {
        Err(EditError::LosesComments(lost)) => {
            workspace.letting_comments_go(lost, |workspace| workspace.save_host(shown, &wanted))
        }
        saved => saved,
    };
    // The file, read by nobody who knows of the edit.
    let again = Workspace::open(root).unwrap();
    let mut read = again
        .host(&shown.id)
        .cloned()
        .expect("the save broke the host's file");
    if saved.is_ok() {
        assert_eq!(workspace.host(&shown.id), Some(&read), "taken in otherwise");
        // The value edited, and that one alone.
        let trimmed = words.trim();
        match how % 4 {
            0 => assert_eq!(read.description.as_deref().unwrap_or_default(), trimmed),
            1 => assert!(trimmed.is_empty() || read.tags.iter().any(|tag| tag == trimmed)),
            2 => assert_eq!(read.custom.last().unwrap().value, trimmed),
            _ => {}
        }
    }
    match how % 4 {
        0 => read.description.clone_from(&shown.description),
        1 => read.tags.clone_from(&shown.tags),
        2 => read.custom.clone_from(&shown.custom),
        _ => read
            .settings
            .credential_profile
            .clone_from(&shown.settings.credential_profile),
    }
    read.document.clone_from(&shown.document);
    assert_eq!(&read, shown, "another value changed");
    for other in &hosts[1..] {
        assert_eq!(again.host(&other.id), Some(other), "another host changed");
    }
}
