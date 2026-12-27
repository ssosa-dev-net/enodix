//! What was made for one workspace does nothing to another (#518).
//!
//! Two workspaces can hold the same `core-sw1.yaml`, for another device,
//! and the same profile `admin`. A form or a closed tab left from one can
//! outlive a switch to the other, so a command that names something of a
//! workspace says which one it was made for (`workspace: MadeFor`), and is
//! refused, with both named, when another one is open. The first test holds
//! every command to it, the one somebody adds next year included; the
//! others call them.

use std::collections::BTreeSet;
use std::fs;
use std::path::{Path, PathBuf};

use serde_json::{json, Value};
use syn::{Attribute, FnArg, Item, Signature, Type};
use tempfile::TempDir;

use super::app::TestApp;
use super::layouts::read_and_restore;
use super::workspace_lock::shell_sources;

/// The types of what is not said by the interface, or cannot name anything
/// of a workspace: numbers the app itself gave out, answers and sizes.
const NAMES_NOTHING: [&str; 29] = [
    "State",
    "AppHandle",
    "WebviewWindow",
    "Channel",
    "bool",
    "u8",
    "u64",
    "usize",
    "f64",
    "Size",
    "TabId",
    "WindowId",
    "PlanId",
    "QuestionId",
    "BrowserId",
    "FolderRunId",
    "TransferId",
    "ForwardConnectionId",
    "PasteToken",
    "ProbeId",
    "InputOrigin",
    "HostKeyDecision",
    "AgentForwardingDecision",
    "X11Decision",
    "RemoteForwardDecision",
    "LoginBackupDecision",
    "BreakApproval",
    "FontZoom",
    "Preferences",
];

/// The commands with other arguments that say no workspace, and why each
/// is safe without.
const SAY_NO_WORKSPACE: [(&str, &[&str]); 10] = [
    (
        "their argument says it: `ConnectTarget`, `LayoutEdit`",
        &["session_open", "log_ticket_needed", "layout_edit"],
    ),
    (
        "about workspaces themselves, by their folders",
        &[
            "workspace_folder_kind",
            "workspace_open",
            "workspace_create",
            "workspace_forget",
            "session_windows_live",
            "session_windows_close_workspace",
        ],
    ),
    (
        "about an open session, whose record holds its workspace",
        &[
            "session_reconnect",
            "session_answer",
            "session_decide_remote_forward",
            "session_transfer_start",
            "forward_stop",
            "main_window_request",
            "session_dock",
            "session_dock_all",
            "window_open_session",
        ],
    ),
    (
        "what is typed in open sessions, and its questions",
        &[
            "group_join_check",
            "group_paste_send",
            "paste_plan",
            "paste_plan_group",
            "paste_plan_sessions",
            "paste_wait_line",
        ],
    ),
    (
        "about an open connection, to the device it was opened to",
        &[
            "files_answer",
            "files_close_host",
            "files_delete",
            "files_download",
            "files_drag_out",
            "files_edit_open",
            "files_edit_save",
            "files_fetch",
            "files_list",
            "files_make_folder",
            "files_permissions",
            "files_plan_download_folder",
            "files_plan_sync",
            "files_plan_upload_folder",
            "files_present",
            "files_rename",
            "files_send",
            "files_send_anyway",
            "files_send_in_place",
            "files_set_permissions",
            "files_space",
            "files_list_by_command",
            "files_upload",
            "host_forwards_answer",
            "host_forwards_decide",
            "host_forwards_start",
            "host_forwards_stop",
            "job_jumps_answer",
        ],
    ),
    (
        "a planned job, forgotten when another workspace opens",
        &["job_space_check", "job_start"],
    ),
    (
        "searches: what is typed names nothing yet, and the answer changes nothing",
        &["workspace_search", "snippet_find", "highlight_lines"],
    ),
    (
        "about this computer and the app's own settings, whatever workspace is open",
        &[
            "activity_day",
            "approval_take_back",
            "config_git_outer",
            "config_git_outer_approve",
            "csv_import_read",
            "files_existing_locally",
            "files_list_local",
            "ftp_start",
            "job_runs_older_than",
            "jobs_forget_finished",
            "own_shell_problem",
            "own_shell_remove",
            "own_shell_save",
            "python_plan",
            "python_use_interpreter",
            "scrollback_save",
            "session_import_read",
            "sftp_start",
            "tftp_start",
            "vault_change_password",
            "vault_keep_logins",
            "vault_turn_off",
            "vault_turn_on",
            "vault_unlock",
        ],
    ),
    (
        "checks of what is written in a form, on nothing else",
        &[
            "forward_check",
            "log_file_name_preview",
            "policy_held_settings",
            "saved_job_secret_answers",
            "steps_check",
        ],
    ),
    (
        "about what is typed in the Network tools tab: an address, a network, a text",
        &[
            "probe_start",
            "subnet_describe",
            "subnet_split",
            "mac_look_up",
        ],
    ),
];

/// A command of the shell: its name, and what it takes from the interface.
pub struct Command {
    pub name: String,
    /// It takes `workspace: MadeFor`.
    says_workspace: bool,
    /// Another argument could name something of a workspace.
    names: bool,
}

fn is_command(attributes: &[Attribute]) -> bool {
    attributes.iter().any(|attribute| {
        let path = attribute.path();
        path.segments
            .last()
            .is_some_and(|last| last.ident == "command")
    })
}

/// The last name of a type's path, looking into an `Option` or a `Vec`.
fn named(ty: &Type) -> String {
    let Type::Path(path) = ty else {
        return String::new();
    };
    let last = path.path.segments.last().expect("a type has a name");
    if last.ident == "Option" || last.ident == "Vec" {
        if let syn::PathArguments::AngleBracketed(inner) = &last.arguments {
            if let Some(syn::GenericArgument::Type(ty)) = inner.args.first() {
                return named(ty);
            }
        }
    }
    last.ident.to_string()
}

fn command(signature: &Signature) -> Command {
    let mut command = Command {
        name: signature.ident.to_string(),
        says_workspace: false,
        names: false,
    };
    for argument in &signature.inputs {
        let FnArg::Typed(argument) = argument else {
            continue;
        };
        let ty = named(&argument.ty);
        // Never an `Option`: left out, it would say nothing.
        if ty == "MadeFor" && !quoted(&argument.ty).starts_with("Option") {
            command.says_workspace = true;
        } else if !NAMES_NOTHING.contains(&ty.as_str()) {
            command.names = true;
        }
    }
    command
}

fn quoted(ty: &Type) -> String {
    use quote::ToTokens;
    ty.to_token_stream().to_string()
}

/// Every command of `source`.
pub fn commands(source: &str) -> Vec<Command> {
    let file = syn::parse_file(source).expect("the source parses");
    file.items
        .iter()
        .filter_map(|item| match item {
            Item::Fn(function) if is_command(&function.attrs) => Some(command(&function.sig)),
            _ => None,
        })
        .collect()
}

#[test]
fn a_command_that_names_something_of_a_workspace_says_which_one() {
    let excused: BTreeSet<&str> = SAY_NO_WORKSPACE
        .iter()
        .flat_map(|(_, commands)| commands.iter().copied())
        .collect();
    let mut silent = Vec::new();
    let mut needless = excused.clone();
    let mut saying = 0;
    for (_, source) in shell_sources() {
        for command in commands(&source) {
            let name = command.name.as_str();
            if command.says_workspace {
                saying += 1;
            } else if command.names && !needless.remove(name) {
                silent.push(name.to_owned());
            }
        }
    }
    assert!(
        silent.is_empty(),
        "these take something the interface says, which can name a host, a profile or a secret of \
         a workspace that is no longer open: give each `workspace: MadeFor` and reach the \
         workspace through it (or say in SAY_NO_WORKSPACE why it needs none): {silent:?}"
    );
    assert!(
        needless.is_empty(),
        "SAY_NO_WORKSPACE excuses commands that need no excuse: {needless:?}"
    );
    assert!(saying > 80, "the check sees the shell's commands: {saying}");
}

#[test]
fn a_command_that_does_not_say_its_workspace_is_seen() {
    let seen = commands(
        r#"
        #[tauri::command]
        fn told(shell: State<'_, Shell>, workspace: MadeFor, id: HostId) {}
        #[tauri::command]
        async fn silent(shell: State<'_, Shell>, ids: Vec<HostId>) {}
        #[tauri::command]
        fn may_leave_it_out(workspace: Option<MadeFor>, name: String) {}
        #[tauri::command]
        fn harmless(id: u64, tab: Option<TabId>) {}
        fn no_command(name: String) {}
        "#,
    );
    let seen: Vec<_> = seen
        .iter()
        .map(|command| (command.name.as_str(), command.says_workspace, command.names))
        .collect();
    assert_eq!(
        seen,
        [
            ("told", true, true),
            ("silent", false, true),
            ("may_leave_it_out", false, true),
            ("harmless", false, false),
        ]
    );
}

/// Two workspaces with the same names in them: a host `core-sw1`, for
/// another device in each, a jump host, a folder, a snippet and a profile
/// `admin`.
struct Twins {
    app: TestApp,
    /// The one opened first, and left.
    left: String,
    /// The one open now.
    open: String,
    folder: PathBuf,
    _temp: TempDir,
}

fn write(root: &Path, address: &str) {
    fs::create_dir_all(root.join("Site")).unwrap();
    let host = format!("address: {address}\ncredential_profile: admin\n");
    fs::write(root.join("core-sw1.yaml"), host).unwrap();
    fs::write(root.join("jump.yaml"), "address: 127.0.0.9\n").unwrap();
}

fn admin(password: &str) -> Value {
    json!({
        "previous": null,
        "draft": {
            "name": "admin",
            "username": format!("user of {password}"),
            "auth": { "kind": "password", "password": password },
        },
    })
}

/// The text of a refusal, which some commands answer in an object with the
/// kind of it.
fn said(refused: &Value) -> String {
    match refused {
        Value::String(text) => text.clone(),
        Value::Object(fields) => fields.values().map(said).collect(),
        _ => String::new(),
    }
}

impl Twins {
    fn new() -> Self {
        let temp = TempDir::new().unwrap();
        let app = TestApp::start();
        let mut roots = Vec::new();
        for (name, address) in [("left", "127.0.0.1"), ("open", "127.0.0.2")] {
            let folder = temp.path().join(name);
            write(&folder, address);
            let view = app.open_workspace(&folder);
            roots.push(view["root"].as_str().unwrap().to_owned());
            app.call("profile_save", admin(name));
            app.call(
                "secret_save",
                json!({ "name": "token", "value": name, "replace": false }),
            );
        }
        let folder = temp.path().join("open");
        Self {
            app,
            left: roots[0].clone(),
            open: roots[1].clone(),
            folder,
            _temp: temp,
        }
    }

    /// Everything in the folder of the workspace open now.
    fn files(&self) -> Vec<(PathBuf, String)> {
        fn walk(folder: &Path, files: &mut Vec<(PathBuf, String)>) {
            for entry in fs::read_dir(folder).unwrap() {
                let path = entry.unwrap().path();
                if path.is_dir() {
                    files.push((path.clone(), String::new()));
                    walk(&path, files);
                } else {
                    files.push((path.clone(), fs::read_to_string(&path).unwrap()));
                }
            }
        }
        let mut files = Vec::new();
        walk(&self.folder, &mut files);
        files.sort();
        files
    }

    /// `refused` names the workspace it was made for and the one open.
    fn says_why(&self, what: &str, refused: Result<Value, Value>) {
        let refused = said(&refused.expect_err(what));
        assert!(
            refused.contains(&self.left) && refused.contains(&self.open),
            "{what} says which workspace to open: {refused}"
        );
    }

    /// Calls `command` as something left of the first workspace does, and
    /// expects to be refused.
    fn refuses(&self, command: &str, mut args: Value) {
        args["workspace"] = json!(self.left);
        self.says_why(command, self.app.invoke(command, args));
    }
}

#[test]
fn a_host_id_of_another_workspace_opens_no_session() {
    let twins = Twins::new();
    let typed = json!({ "username": "admin", "password": "for the other device" });
    let quick = |kind: &str| {
        json!({
            "kind": kind, "host": "127.0.0.1", "port": 22, "username": "admin",
            "login": { "kind": "password", "password": "x" },
            "jumpHost": "jump.yaml", "legacyCrypto": false, "terminalType": "xterm-256color",
        })
    };
    for mut target in [
        // The login form still showing the first one's core-sw1.
        json!({ "kind": "host", "id": "core-sw1.yaml", "credentials": typed }),
        json!({ "kind": "host", "id": "core-sw1.yaml", "credentials": null }),
        json!({ "kind": "telnet", "id": "core-sw1.yaml" }),
        json!({ "kind": "raw", "id": "core-sw1.yaml" }),
        json!({ "kind": "serial", "id": "core-sw1.yaml" }),
        json!({ "kind": "systemSsh", "id": "core-sw1.yaml" }),
        quick("quick"),
        quick("quickTelnet"),
    ] {
        target["workspace"] = json!(twins.left);
        let tab = twins.app.open_tab();
        let refused = twins.app.try_open_session_in(target.clone(), tab);
        twins.says_why(&target.to_string(), refused);
    }
    twins.app.workspace_answers();
}

#[test]
fn a_quick_connection_through_a_jump_host_says_which_workspace_has_it() {
    let twins = Twins::new();
    let tab = twins.app.open_tab();
    let refused = twins
        .app
        .try_open_session_in(
            json!({
                "kind": "quickTelnet", "host": "127.0.0.1", "port": 23, "jumpHost": "jump.yaml",
                "terminalType": "xterm-256color", "workspace": null,
            }),
            tab,
        )
        .expect_err("which jump.yaml?");
    let refused = said(&refused);
    assert!(refused.contains("workspace"), "{refused}");
}

#[test]
fn nothing_made_for_another_workspace_connects_or_changes_this_one() {
    let twins = Twins::new();
    let before = twins.files();
    let profiles = twins.app.call("profiles_list", json!({}));
    let host = "core-sw1.yaml";
    let change = json!({
        "host": host, "name": "core-sw1", "profile": "admin", "was": null,
        "now": { "address": "127.0.0.1", "port": 22 }, "sendsSecret": true, "jumpHost": false,
    });
    let (on_event, _events) = twins.app.channel();
    let typed = json!({ "username": "admin", "password": "for the other device" });

    // The login forms, and a host's files and forwards.
    twins.refuses("host_login", json!({ "id": host, "protocol": null }));
    twins.refuses(
        "files_open",
        json!({ "host": host, "credentials": typed, "onEvent": on_event }),
    );
    twins.refuses("host_forwards_planned", json!({ "host": host }));
    twins.refuses(
        "host_forwards_open",
        json!({ "host": host, "credentials": typed, "onEvent": on_event }),
    );
    twins.refuses(
        "login_address_accept",
        json!({ "id": host, "changes": [change] }),
    );
    twins.refuses("logins_accept", json!({ "changes": [change] }));

    // The open forms of Credentials.
    let mut edited = admin("of the other workspace");
    edited["previous"] = json!("admin");
    twins.refuses("profile_save", edited);
    twins.refuses("profile_delete", json!({ "name": "admin" }));
    twins.refuses(
        "secret_save",
        json!({ "name": "token", "value": "of the other workspace", "replace": true }),
    );
    twins.refuses("secret_delete", json!({ "name": "token" }));

    // The forms and questions about hosts and folders.
    twins.refuses("host_rename", json!({ "id": host, "name": "gone" }));
    twins.refuses("host_move", json!({ "id": host, "folder": "Site" }));
    let tree = twins.app.workspace_answers()["tree"].clone();
    twins.refuses("host_delete", json!({ "shown": tree["hosts"][0] }));
    twins.refuses("hosts_delete", json!({ "shown": tree["hosts"] }));
    twins.refuses(
        "folder_delete",
        json!({ "shown": tree["folders"][0], "deletion": "ifEmpty" }),
    );
    twins.refuses("hosts_move", json!({ "ids": [host], "folder": "Site" }));
    twins.refuses(
        "host_create",
        json!({ "folder": "", "name": "new", "address": "127.0.0.3" }),
    );
    twins.refuses("folder_create", json!({ "parent": "", "name": "New" }));
    twins.refuses(
        "folder_rename",
        json!({ "path": "Site", "name": "Elsewhere" }),
    );

    // The forms for snippets, highlights, checks and platforms.
    twins.refuses(
        "snippet_save",
        json!({ "shown": null, "snippet": { "name": "Reload", "text": "reload" } }),
    );
    // A snippet with steps, picked for a session still open from before.
    let steps = json!({ "id": 1, "name": "Reload", "answers": {} });
    twins.refuses("steps_preview", steps.clone());
    let mut shown = steps;
    shown["previewed"] = json!("the digest of what the first one's does");
    shown["confirmed"] = json!(true);
    shown["onEvent"] = on_event;
    twins.refuses("steps_start", shown);
    twins.refuses(
        "highlight_rule_save",
        json!({ "shown": null, "rule": {
            "name": "Down", "pattern": "down", "color": "red", "enabled": true,
        } }),
    );
    twins.refuses(
        "check_rule_save",
        json!({ "shown": null, "rule": {
            "name": "No telnet", "enabled": true,
            "parts": [{ "platforms": ["ios"], "mustNotHave": ["transport input telnet"] }],
        } }),
    );
    twins.refuses("checks_run", json!({ "rules": null }));
    twins.refuses(
        "platform_save",
        json!({ "opened": null, "shown": null, "definition": {
            "name": "ios", "otherNames": [], "prompt": "#$",
        } }),
    );

    // Jobs, and what is kept of a host.
    twins.refuses(
        "job_plan",
        json!({
            "target": { "kind": "folder", "path": "" },
            "step": { "kind": "configBackup" },
        }),
    );
    twins.refuses("config_versions", json!({ "host": host }));
    twins.refuses(
        "job_run_table",
        json!({ "run": "2026-12-27_10-00-00", "command": null }),
    );

    assert_eq!(twins.files(), before, "the open workspace is as it was");
    assert_eq!(twins.app.call("profiles_list", json!({})), profiles);
    twins.app.workspace_answers();
}

#[test]
fn what_was_made_for_a_workspace_goes_on_once_it_is_open_again() {
    let twins = Twins::new();
    twins.refuses(
        "host_login",
        json!({ "id": "core-sw1.yaml", "protocol": null }),
    );
    twins.app.open_workspace(Path::new(&twins.left));
    let login = twins.app.call(
        "host_login",
        json!({ "id": "core-sw1.yaml", "protocol": null, "workspace": twins.left }),
    );
    assert!(login.to_string().contains("user of left"), "{login}");
}

/// A session tab described as the interface describes it.
fn host_tab(name: &str) -> Value {
    json!({ "kind": "host", "host": "core-sw1.yaml", "protocol": "own", "name": name })
}

#[test]
fn a_closed_tab_of_another_workspace_is_neither_connected_nor_kept_for_this_one() {
    let twins = Twins::new();
    let app = &twins.app;
    // The first one's layout, restored with its tabs closed, then the switch.
    app.open_workspace(Path::new(&twins.left));
    let open_tab = |workspace: &str, name: &str| {
        app.call(
            "layout_edit",
            json!({ "edit": {
                "kind": "openTab", "saved": host_tab(name), "workspace": workspace,
            } }),
        );
    };
    open_tab(&twins.left, "of the workspace left");
    app.call("layout_save_named", json!({ "name": "One" }));
    let restored = read_and_restore(app, json!({ "kind": "named", "name": "One" }));
    let tab = restored["tabs"][0]["tab"].clone();
    app.open_workspace(Path::new(&twins.open));

    // "Connect all", and the tab's own button.
    for named in [Value::Null, json!({ "tab": tab, "production": true })] {
        twins.refuses(
            "layout_connect_restored",
            json!({ "restored": [tab], "named": named }),
        );
    }

    // What this workspace keeps of the window has only its own tab.
    open_tab(&twins.open, "of the open one");
    app.call("layout_save_named", json!({ "name": "Two" }));
    let kept = read_and_restore(app, json!({ "kind": "named", "name": "Two" }));
    let names: Vec<_> = kept["tabs"]
        .as_array()
        .unwrap()
        .iter()
        .map(|tab| tab["saved"]["name"].as_str().unwrap())
        .collect();
    assert_eq!(names, ["of the open one"]);
}
