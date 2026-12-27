//! A save or a delete made from what the user was shown never undoes what a
//! `git pull` brought meanwhile (#596): saved jobs, saved filters, the
//! settings, tags and description of a folder, and every delete. Snippets,
//! platforms, highlight rules and hosts are saved so in their own tests
//! (#521).

use std::fs;
use std::path::Path;

use enodix_core::job::{JobStep, JobTarget};
use enodix_core::workspace::{
    Condition, EditError, EntryNow, Folder, FolderContents, FolderDeletion, ForwardSetting, Host,
    HostId, Interval, SavedFilter, SavedJob, Settings, WebLink, Workspace,
};
use tempfile::TempDir;

#[path = "support/as_listed.rs"]
mod as_listed;

use as_listed::AsListed;

/// A workspace of `files`, each a path and its text.
fn workspace(files: &[(&str, &str)]) -> (TempDir, Workspace) {
    let temp = TempDir::new().unwrap();
    for (file, text) in files {
        pull(temp.path(), file, text);
    }
    let workspace = Workspace::open(temp.path()).unwrap();
    (temp, workspace)
}

/// Writes `text` to `file` from outside the app.
fn pull(root: &Path, file: &str, text: &str) {
    let path = root.join(file);
    fs::create_dir_all(path.parent().unwrap()).unwrap();
    fs::write(path, text).unwrap();
}

fn read(root: &Path, file: &str) -> String {
    fs::read_to_string(root.join(file)).unwrap()
}

/// Makes `edit`, whose `shown` was listed before a pull put `after` in place
/// of `before` in `file`: refused, with nothing written, whether or not the
/// app has read the pull by then. Returns the entry it says is there now.
#[track_caller]
fn refused_after_a_pull<T>(
    file: &str,
    [before, after]: [&str; 2],
    shown: impl Fn(&Workspace) -> T,
    edit: impl Fn(&mut Workspace, &T) -> Result<(), EditError>,
) -> Option<EntryNow> {
    let mut answers = Vec::new();
    for reloaded in [false, true] {
        let (temp, mut workspace) = workspace(&[(file, before)]);
        let shown = shown(&workspace);
        pull(temp.path(), file, after);
        if reloaded {
            workspace.refresh().unwrap();
        }
        match edit(&mut workspace, &shown) {
            Err(EditError::ChangedSinceShown { now, .. }) => answers.push(now),
            other => panic!("reloaded {reloaded}: {other:?}"),
        }
        assert_eq!(read(temp.path(), file), after, "reloaded {reloaded}");
    }
    assert_eq!(answers[0], answers[1]);
    answers.pop().unwrap().map(|now| *now)
}

const JOBS: [&str; 2] = [
    "Audit:\n  snippet: Version\n  folder: Paris\n",
    "Audit:\n  snippet: Version\n  folder: Madrid\n",
];

#[test]
fn a_saved_job_a_pull_changed_is_not_saved_over_and_can_be_once_shown() {
    let renamed = |job: &SavedJob| SavedJob {
        name: "Audit all".into(),
        ..job.clone()
    };
    let now = refused_after_a_pull(
        "_jobs.yaml",
        JOBS,
        |workspace| workspace.listed_job("Audit"),
        |workspace, shown| workspace.save_job(Some(shown), &renamed(shown)),
    );
    let Some(EntryNow::Job(now)) = now else {
        panic!("{now:?}");
    };
    assert_eq!(
        now.target,
        JobTarget::Folder {
            path: "Madrid".into()
        }
    );

    let (temp, mut workspace) = workspace(&[("_jobs.yaml", JOBS[1])]);
    workspace.save_job(Some(&now), &renamed(&now)).unwrap();
    assert_eq!(
        read(temp.path(), "_jobs.yaml"),
        "Audit all:\n  snippet: Version\n  folder: Madrid\n"
    );
}

#[test]
fn a_new_entry_never_takes_the_place_of_one_a_pull_brought() {
    let (temp, mut workspace) = workspace(&[]);
    let (job, filter) = (
        "Audit:\n  script: a.py\n  folder: A\n",
        "Core:\n  site: A\n",
    );
    pull(temp.path(), "_jobs.yaml", job);
    pull(temp.path(), "_filters.yaml", filter);

    let step = JobStep::Script {
        path: "b.py".into(),
    };
    let target = JobTarget::Folder { path: "B".into() };
    let saved = workspace.save_job(None, &SavedJob::new("audit", step, target));
    assert!(
        matches!(saved, Err(EditError::AlreadyExists(_))),
        "{saved:?}"
    );
    // The user is shown the filter, and may replace it then.
    let saved = workspace.save_filter(None, &core_filter("core", "B"));
    assert!(
        matches!(
            &saved,
            Err(EditError::ChangedSinceShown { now: Some(now), .. })
                if **now == EntryNow::Filter(core_filter("Core", "A"))
        ),
        "{saved:?}"
    );

    assert_eq!(read(temp.path(), "_jobs.yaml"), job);
    assert_eq!(read(temp.path(), "_filters.yaml"), filter);
}

fn core_filter(name: &str, site: &str) -> SavedFilter {
    SavedFilter {
        name: name.into(),
        conditions: vec![Condition::new("site", site)],
    }
}

#[test]
fn a_filter_a_pull_changed_is_not_saved_over() {
    let now = refused_after_a_pull(
        "_filters.yaml",
        ["Core:\n  site: Madrid\n", "Core:\n  site: Bilbao\n"],
        |workspace| workspace.listed_filter("Core"),
        |workspace, shown| workspace.save_filter(Some(shown), &core_filter("Core", "Paris")),
    );
    assert_eq!(now, Some(EntryNow::Filter(core_filter("Core", "Bilbao"))));
}

#[test]
fn an_entry_a_pull_broke_is_neither_saved_over_nor_deleted() {
    let (temp, mut workspace) = workspace(&[("_jobs.yaml", JOBS[0])]);
    let shown = workspace.listed_job("Audit");
    let broken = "Audit:\n  snippet: Version\n  folder: [Paris\n";
    let badly = "Audit:\n  snippet: Version\n  fodler: Paris\n";
    for text in [broken, badly] {
        pull(temp.path(), "_jobs.yaml", text);
        for refused in [
            workspace.save_job(Some(&shown), &shown),
            workspace.delete_job(&shown),
        ] {
            assert!(matches!(refused, Err(EditError::Invalid(_))), "{refused:?}");
        }
        assert_eq!(read(temp.path(), "_jobs.yaml"), text);
    }
}

#[test]
fn an_entry_a_pull_changed_is_not_deleted() {
    refused_after_a_pull(
        "_jobs.yaml",
        JOBS,
        |workspace| workspace.listed_job("Audit"),
        |workspace, shown| workspace.delete_job(shown),
    );
    refused_after_a_pull(
        "_filters.yaml",
        ["Core:\n  site: Madrid\n", "Core:\n  site: Bilbao\n"],
        |workspace| workspace.listed_filter("Core"),
        |workspace, shown| workspace.delete_filter(shown),
    );
    refused_after_a_pull(
        "_snippets.yaml",
        ["NTP: ntp server 1\n", "NTP: ntp server 2\n"],
        |workspace| workspace.listed_snippet("NTP"),
        |workspace, shown| workspace.delete_snippet(shown),
    );
    refused_after_a_pull(
        "_highlights.yaml",
        [
            "Down:\n  pattern: down\n  color: red\n",
            "Down:\n  pattern: down|failed\n  color: red\n",
        ],
        |workspace| workspace.listed_rule("Down"),
        |workspace, shown| workspace.delete_highlight_rule(shown),
    );
    refused_after_a_pull(
        "_checks.yaml",
        [
            "NTP:\n  ios: {must_have: ntp server 10.0.0.1}\n",
            "NTP:\n  ios: {must_have: ntp server 10.0.0.2}\n",
        ],
        |workspace| workspace.listed_check("NTP"),
        |workspace, shown| workspace.delete_check_rule(shown),
    );
    // A reset too: it deletes what the workspace changes of a built-in one.
    refused_after_a_pull(
        "_platforms.yaml",
        [
            "eos:\n  show_config: show run\n",
            "eos:\n  show_config: show running-config all\n",
        ],
        |workspace| workspace.listed_definition("eos"),
        |workspace, shown| workspace.delete_platform(shown),
    );
}

/// The settings file of the folder `Madrid`.
const SETTINGS: &str = "Madrid/_folder.yaml";

/// The folder `Madrid` as the user was shown it, with `before` as its
/// settings file, and the workspace once a pull put `after` there.
fn pulled_folder(before: &str, after: &str, reloaded: bool) -> (TempDir, Workspace, Folder) {
    let (temp, mut workspace) = workspace(&[(SETTINGS, before)]);
    let shown = workspace.folder("Madrid").unwrap().clone();
    pull(temp.path(), SETTINGS, after);
    if reloaded {
        workspace.refresh().unwrap();
    }
    (temp, workspace, shown)
}

#[test]
fn a_folder_setting_saved_keeps_the_others_a_pull_changed() {
    let before = "port: 22\nweb_links:\n  a: http://a\nserial:\n  baud_rate: 9600\n";
    let after = "port: 2222\nweb_links:\n  a: http://b\nserial:\n  baud_rate: 115200\n";
    for reloaded in [false, true] {
        let (temp, mut workspace, shown) = pulled_folder(before, after, reloaded);
        let mut edit = shown.settings.clone();
        edit.keepalive = Some(Interval::Seconds(30));
        edit.serial.data_bits = Some(7);
        workspace
            .save_folder_settings("Madrid", &shown.settings, &edit)
            .unwrap();

        let now = &workspace.folder("Madrid").unwrap().settings;
        assert_eq!(now.port, Some(2222));
        assert_eq!(now.web_links, [WebLink::new("a", "http://b")]);
        assert_eq!(now.keepalive, Some(Interval::Seconds(30)));
        assert_eq!(now.serial.baud_rate, Some(115_200));
        assert_eq!(now.serial.data_bits, Some(7));
        assert!(read(temp.path(), SETTINGS).starts_with("port: 2222\n"));
    }
}

#[test]
fn a_folder_setting_a_pull_changed_too_is_not_saved_over() {
    type Edit = fn(&mut Settings);
    let cases: [(&str, &str, Edit); 5] = [
        ("port: 22\n", "port: 2222\n", |edit| edit.port = Some(23)),
        ("port: 22\n", "keepalive: 5\n", |edit| edit.port = Some(23)),
        (
            "serial:\n  baud_rate: 9600\n",
            "serial:\n  baud_rate: 115200\n",
            |edit| edit.serial.baud_rate = Some(38400),
        ),
        (
            "forwards:\n  web: L 8443:10.0.0.9:443\n",
            "forwards:\n  web: L 8443:10.0.0.8:443\n",
            |edit| edit.forwards.push(ForwardSetting::new("socks", "D 1080")),
        ),
        // Never both in one file.
        ("port: 22\n", "port: 22\nproxy: socks5://p:1\n", |edit| {
            edit.proxy_command = Some("nc %h %p".into())
        }),
    ];
    for (before, after, change) in cases {
        for reloaded in [false, true] {
            let (temp, mut workspace, shown) = pulled_folder(before, after, reloaded);
            let mut edit = shown.settings.clone();
            change(&mut edit);
            let saved = workspace.save_folder_settings("Madrid", &shown.settings, &edit);
            assert!(
                matches!(saved, Err(EditError::ChangedOutside { .. })),
                "{after:?}: {saved:?}"
            );
            assert_eq!(read(temp.path(), SETTINGS), after);
        }
    }
}

#[test]
fn a_folder_setting_changed_alike_on_both_sides_is_no_clash() {
    let (_temp, mut workspace, shown) = pulled_folder("port: 22\n", "port: 23\n", false);
    let mut edit = shown.settings.clone();
    edit.port = Some(23);
    workspace
        .save_folder_settings("Madrid", &shown.settings, &edit)
        .unwrap();
}

#[test]
fn tags_a_pull_left_unreadable_are_not_saved_over() {
    let after = "tags: core, old\n";
    let (temp, mut workspace, shown) = pulled_folder("tags: [core]\n", after, false);
    let tags = ["core".to_string(), "mine".to_string()];
    let saved = workspace.set_folder_tags("Madrid", &shown.tags, &tags);
    assert!(matches!(saved, Err(EditError::Invalid(_))), "{saved:?}");
    assert_eq!(read(temp.path(), SETTINGS), after);
}

#[test]
fn folder_tags_are_added_and_removed_one_by_one() {
    let before = "tags: [core, old, spain]\n";
    let after = "tags: [core, from-the-pull, old]\n";
    for reloaded in [false, true] {
        let (_temp, mut workspace, shown) = pulled_folder(before, after, reloaded);
        let tags = ["core", "spain", "mine"].map(String::from);
        workspace
            .set_folder_tags("Madrid", &shown.tags, &tags)
            .unwrap();
        // `old` removed here, `spain` there; `mine` added here.
        assert_eq!(
            workspace.folder("Madrid").unwrap().tags,
            ["core", "from-the-pull", "mine"]
        );
    }
}

#[test]
fn a_folder_description_a_pull_changed_is_not_saved_over() {
    let now = refused_after_a_pull(
        SETTINGS,
        ["description: Spain\n", "description: Spain, two sites\n"],
        |workspace| workspace.folder("Madrid").unwrap().description.clone(),
        |workspace, shown| {
            workspace.set_folder_description("Madrid", shown.as_deref(), Some("Spain, new"))
        },
    );
    assert_eq!(
        now,
        Some(EntryNow::Description("Spain, two sites".to_string()))
    );
}

fn host(workspace: &Workspace, id: &str) -> Host {
    workspace.host(&HostId::new(id)).unwrap().clone()
}

#[test]
fn a_host_a_pull_changed_is_not_deleted_nor_are_those_selected_with_it() {
    for reloaded in [false, true] {
        let files = [
            ("r1.yaml", "address: 10.0.0.1\n"),
            ("r2.yaml", "address: 10.0.0.2\n"),
        ];
        let (temp, mut workspace) = workspace(&files);
        let shown = ["r1.yaml", "r2.yaml"].map(|id| host(&workspace, id));
        pull(temp.path(), "r2.yaml", "address: 10.0.0.22\n");
        if reloaded {
            workspace.refresh().unwrap();
        }
        let one = workspace.delete_host(&shown[1]).unwrap_err();
        let all = workspace.delete_hosts(&shown).unwrap_err();
        for refused in [one, all] {
            assert!(
                matches!(&refused, EditError::ChangedOutside { file, .. } if file == "r2.yaml"),
                "{refused}"
            );
        }
        assert!(temp.path().join("r1.yaml").exists());
        assert_eq!(read(temp.path(), "r2.yaml"), "address: 10.0.0.22\n");

        // Seen as it is now, it goes.
        workspace.refresh().unwrap();
        let shown = host(&workspace, "r2.yaml");
        workspace.delete_host(&shown).unwrap();
        assert!(!temp.path().join("r2.yaml").exists());
    }
}

#[test]
fn a_folder_a_pull_changed_is_not_deleted() {
    let before = [
        ("Madrid/_folder.yaml", "port: 22\n"),
        ("Madrid/r1.yaml", "address: 10.0.0.1\n"),
        ("Madrid/Floor 1/_folder.yaml", "tags: [floor]\n"),
    ];
    let pulls = [
        ("Madrid/_folder.yaml", "port: 2222\n"),
        ("Madrid/r1.yaml", "address: 10.0.0.9\n"),
        ("Madrid/r1.yaml", "address: 10.0.0.1\nowner: Kim\n"),
        ("Madrid/r2.yaml", "address: 10.0.0.2\n"),
        ("Madrid/Floor 1/_folder.yaml", "tags: [floor, new]\n"),
    ];
    for (file, text) in pulls {
        let (temp, mut workspace) = workspace(&before);
        let shown = workspace.folder("Madrid").unwrap().clone();
        let asked = workspace.delete_folder(&shown, FolderDeletion::IfEmpty);
        let Err(EditError::FolderNotEmpty { contents, .. }) = asked else {
            panic!("{asked:?}");
        };
        pull(temp.path(), file, text);
        for deletion in [
            FolderDeletion::IfEmpty,
            FolderDeletion::WithContents(contents),
        ] {
            let refused = workspace.delete_folder(&shown, deletion).unwrap_err();
            assert!(
                matches!(&refused, EditError::ChangedOutside { file, .. } if file == "Madrid"),
                "{file}: {refused}"
            );
        }
        assert_eq!(read(temp.path(), file), text);
    }
}

/// An empty folder goes without a question: its settings are all there is to
/// lose.
#[test]
fn an_empty_folder_whose_settings_a_pull_changed_is_not_deleted() {
    let (temp, mut workspace, shown) = pulled_folder("port: 22\n", "port: 2222\n", false);
    let refused = workspace.delete_folder(&shown, FolderDeletion::IfEmpty);
    assert!(
        matches!(refused, Err(EditError::ChangedOutside { .. })),
        "{refused:?}"
    );
    assert!(temp.path().join(SETTINGS).exists());
}

/// Files the app does not show are counted in the question: more of them than
/// it said are asked about again.
#[test]
fn a_folder_that_holds_more_than_the_question_said_is_asked_about_again() {
    let (temp, mut workspace) = workspace(&[("Madrid/plan.txt", "")]);
    let shown = workspace.folder("Madrid").unwrap().clone();
    let ask = |workspace: &mut Workspace, deletion| -> FolderContents {
        match workspace.delete_folder(&shown, deletion) {
            Err(EditError::FolderNotEmpty { contents, .. }) => contents,
            other => panic!("{other:?}"),
        }
    };
    let told = ask(&mut workspace, FolderDeletion::IfEmpty);
    pull(temp.path(), "Madrid/notes.txt", "");
    let told = ask(&mut workspace, FolderDeletion::WithContents(told));
    assert_eq!(told.files, 2);
    // As many, but others.
    pull(temp.path(), "Madrid/notes.txt", "from a colleague");
    let told = ask(&mut workspace, FolderDeletion::WithContents(told));
    fs::rename(
        temp.path().join("Madrid/notes.txt"),
        temp.path().join("Madrid/other.txt"),
    )
    .unwrap();
    let told = ask(&mut workspace, FolderDeletion::WithContents(told));
    workspace
        .delete_folder(&shown, FolderDeletion::WithContents(told))
        .unwrap();
    assert!(!temp.path().join("Madrid").exists());
}
