//! The headless binary's `netbox` command (#145): the built binary against a
//! fake NetBox served in this test process (no outside network). "The app
//! running" is the core's credential agent serving the workspace's named
//! secret, as in `credentials.rs`; every run gets its own data folder and
//! keychain prefix.

use std::fs;
use std::hash::BuildHasher;
use std::io::{Read, Write};
use std::net::TcpListener;
use std::path::{Path, PathBuf};
use std::process::{Command, Output};
use std::sync::{Arc, Mutex};

use enodix_core::credentials::{
    AgentAccess, AgentEndpoint, AgentServer, CredentialStore, MemoryStore, SecretValue,
};
use serde_json::{json, Value};
use tempfile::TempDir;

const BINARY: &str = env!("CARGO_BIN_EXE_enodix-cli");
const SCOPE: &str = "cli-netbox-test";
const TOKEN: &str = "n3tb0x-t0ken-9876543210";

/// A NetBox that answers every request for devices with the current
/// devices (or the current error status), and keeps the heads it got.
struct FakeNetBox {
    port: u16,
    devices: Arc<Mutex<Vec<Value>>>,
    status: Arc<Mutex<u16>>,
    heads: Arc<Mutex<Vec<String>>>,
}

impl FakeNetBox {
    fn start(devices: Vec<Value>) -> Self {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let port = listener.local_addr().unwrap().port();
        let devices = Arc::new(Mutex::new(devices));
        let status = Arc::new(Mutex::new(200u16));
        let heads = Arc::new(Mutex::new(Vec::new()));
        let (d, s, h) = (devices.clone(), status.clone(), heads.clone());
        std::thread::spawn(move || {
            for stream in listener.incoming() {
                let Ok(mut stream) = stream else { return };
                let mut received = Vec::new();
                let mut buffer = [0u8; 2048];
                while !received.windows(4).any(|w| w == b"\r\n\r\n") {
                    match stream.read(&mut buffer) {
                        Ok(0) | Err(_) => break,
                        Ok(n) => received.extend_from_slice(&buffer[..n]),
                    }
                }
                h.lock()
                    .unwrap()
                    .push(String::from_utf8_lossy(&received).into_owned());
                let code = *s.lock().unwrap();
                let body = if code == 200 {
                    json!({ "count": 0, "next": null, "previous": null, "results": *d.lock().unwrap() })
                } else {
                    json!({ "detail": format!("Invalid token {TOKEN}") })
                }
                .to_string();
                let reply = format!(
                    "HTTP/1.1 {code} Test\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
                    body.len()
                );
                let _ = stream.write_all(reply.as_bytes());
            }
        });
        Self {
            port,
            devices,
            status,
            heads,
        }
    }

    fn url(&self) -> String {
        format!("http://127.0.0.1:{}", self.port)
    }
}

fn device(id: u32, name: &str, site: &str, ip: &str) -> Value {
    json!({
        "id": id,
        "name": name,
        "device_type": { "manufacturer": { "name": "Arista" }, "model": "DCS-7050" },
        "role": { "name": "Core", "slug": "core" },
        "platform": { "slug": "eos" },
        "site": { "name": site, "slug": site.to_lowercase() },
        "primary_ip": { "address": format!("{ip}/24") },
        "tags": [ { "slug": "edge" } ],
        "custom_fields": { "owner": "net-team" },
    })
}

struct Setup {
    _temp: TempDir,
    workspace: PathBuf,
    data: PathBuf,
    keychain_prefix: String,
}

impl Setup {
    fn new() -> Self {
        let temp = TempDir::new().unwrap();
        let workspace = temp.path().join("ws");
        fs::create_dir_all(&workspace).unwrap();
        fs::write(workspace.join("_workspace.yaml"), format!("id: {SCOPE}\n")).unwrap();
        let data = temp.path().join("data");
        fs::create_dir_all(&data).unwrap();
        let random: u64 = std::collections::hash_map::RandomState::new().hash_one(temp.path());
        Self {
            _temp: temp,
            workspace,
            data,
            keychain_prefix: format!("enodix-test-{random:016x}"),
        }
    }

    fn ws(&self) -> &str {
        self.workspace.to_str().unwrap()
    }

    /// The app, serving the token under `netbox-token`.
    fn app(&self) -> AgentServer {
        let store = MemoryStore::new();
        store
            .put_secret(SCOPE, "netbox-token", &SecretValue::new(TOKEN))
            .unwrap();
        AgentServer::start(
            AgentEndpoint::for_data_folder(&self.data),
            Arc::new(store),
            approving(),
        )
        .unwrap()
    }

    fn run(&self, args: &[&str]) -> Output {
        let mut command = Command::new(BINARY);
        command
            .arg("--test-run")
            .args(args)
            .env("ENODIX_DATA_DIR", &self.data)
            .env("ENODIX_KEYCHAIN_PREFIX", &self.keychain_prefix);
        no_terminal(&mut command);
        command.output().expect("the binary starts")
    }

    fn netbox(&self, verb: &str, server: &FakeNetBox, more: &[&str]) -> Output {
        let url = server.url();
        let mut args = vec![
            "netbox",
            verb,
            self.ws(),
            "--url",
            &url,
            "--token-secret",
            "netbox-token",
        ];
        args.extend_from_slice(more);
        self.run(&args)
    }
}

fn approving() -> Arc<AgentAccess> {
    let access = AgentAccess::open_to(SCOPE);
    let answering = Arc::downgrade(&access);
    access.on_question(move |question| {
        if let Some(access) = answering.upgrade() {
            access.answer_question(question.id, true);
        }
        true
    });
    access
}

#[cfg(windows)]
fn no_terminal(command: &mut Command) {
    use std::os::windows::process::CommandExt;
    command.creation_flags(0x0800_0000);
}

#[cfg(unix)]
fn no_terminal(command: &mut Command) {
    use std::os::unix::process::CommandExt;
    // SAFETY: setsid is async-signal-safe.
    unsafe {
        command.pre_exec(|| {
            libc::setsid();
            Ok(())
        });
    }
}

fn stderr(output: &Output) -> String {
    String::from_utf8_lossy(&output.stderr).into_owned()
}

fn json_of(output: &Output) -> Value {
    assert_eq!(output.status.code(), Some(0), "{}", stderr(output));
    serde_json::from_slice(&output.stdout).expect("stdout is JSON")
}

fn files_under(root: &Path) -> Vec<(String, Vec<u8>)> {
    fn walk(dir: &Path, prefix: &str, out: &mut Vec<(String, Vec<u8>)>) {
        for entry in fs::read_dir(dir).unwrap() {
            let entry = entry.unwrap();
            let name = format!("{prefix}{}", entry.file_name().to_string_lossy());
            let kind = entry.file_type().unwrap();
            if kind.is_dir() {
                out.push((format!("{name}/"), Vec::new()));
                walk(&entry.path(), &format!("{name}/"), out);
            } else if kind.is_file() {
                out.push((name, fs::read(entry.path()).unwrap()));
            } else {
                // A socket or pipe (the credential agent's on Linux) cannot
                // be read: listed by name only.
                out.push((name, Vec::new()));
            }
        }
    }
    let mut out = Vec::new();
    walk(root, "", &mut out);
    out.sort();
    out
}

fn no_token_anywhere(setup: &Setup, outputs: &[&Output]) {
    for output in outputs {
        assert!(!String::from_utf8_lossy(&output.stdout).contains(TOKEN));
        assert!(!stderr(output).contains(TOKEN));
    }
    for root in [&setup.workspace, &setup.data] {
        for (name, bytes) in files_under(root) {
            assert!(
                !String::from_utf8_lossy(&bytes).contains(TOKEN),
                "the token is in {name}"
            );
        }
    }
}

#[test]
fn preview_prints_what_apply_would_do_and_writes_nothing() {
    let setup = Setup::new();
    let _app = setup.app();
    let netbox = FakeNetBox::start(vec![
        device(1, "r1", "Site A", "10.0.0.1"),
        device(2, "r2", "Site B", "10.0.0.2"),
    ]);
    let before = files_under(&setup.workspace);
    let output = setup.netbox("preview", &netbox, &["--site", "site-a", "--tag=edge"]);
    let answer = json_of(&output);
    assert_eq!(answer["format"], 1);
    assert_eq!(answer["devices"], 2);
    let hosts = answer["preview"]["hosts"].as_array().unwrap();
    assert_eq!(hosts.len(), 2);
    assert_eq!(hosts[0]["name"], "r1");
    assert_eq!(hosts[0]["outcome"]["kind"], "create");
    assert_eq!(hosts[0]["outcome"]["id"], "Site A/r1.yaml");
    assert_eq!(hosts[0]["host"]["address"], "10.0.0.1");
    assert_eq!(hosts[0]["synced"], false);
    assert_eq!(answer["preview"]["newFolders"], json!(["Site A", "Site B"]));
    assert!(
        stderr(&output).contains("2 to create"),
        "{}",
        stderr(&output)
    );
    assert_eq!(files_under(&setup.workspace), before);
    // The token went in the header, the filters in the query.
    let head = netbox.heads.lock().unwrap()[0].clone();
    assert!(head.contains(&format!("Token {TOKEN}")) || head.contains(&format!("token {TOKEN}")));
    assert!(
        head.contains("site=site-a") && head.contains("tag=edge"),
        "{head}"
    );
    no_token_anywhere(&setup, &[&output]);
}

#[test]
fn apply_writes_the_hosts_and_a_later_run_lists_what_is_gone_and_deletes_nothing() {
    let setup = Setup::new();
    let _app = setup.app();
    let netbox = FakeNetBox::start(vec![
        device(1, "r1", "Site A", "10.0.0.1"),
        device(2, "r2", "Site B", "10.0.0.2"),
    ]);
    let first = setup.netbox("apply", &netbox, &[]);
    let answer = json_of(&first);
    assert_eq!(answer["report"]["created"].as_array().unwrap().len(), 2);
    let r1 = fs::read_to_string(setup.workspace.join("Site A/r1.yaml")).unwrap();
    assert!(
        r1.contains("address: 10.0.0.1") && r1.contains("netbox_id"),
        "{r1}"
    );

    // r2 leaves NetBox, r1 changes its address.
    *netbox.devices.lock().unwrap() = vec![device(1, "r1", "Site A", "10.0.0.9")];
    let preview = json_of(&setup.netbox("preview", &netbox, &[]));
    assert_eq!(
        preview["preview"]["noLongerInNetbox"][0]["id"],
        "Site B/r2.yaml"
    );
    let before = files_under(&setup.workspace);
    // Apply without --update touches no existing host.
    let second = setup.netbox("apply", &netbox, &[]);
    let answer = json_of(&second);
    assert_eq!(answer["no_longer_in_netbox"][0]["id"], "Site B/r2.yaml");
    assert_eq!(files_under(&setup.workspace), before);

    let third = setup.netbox("apply", &netbox, &["--update"]);
    let answer = json_of(&third);
    assert_eq!(answer["report"]["updated"].as_array().unwrap().len(), 1);
    assert!(fs::read_to_string(setup.workspace.join("Site A/r1.yaml"))
        .unwrap()
        .contains("10.0.0.9"));
    assert!(setup.workspace.join("Site B/r2.yaml").is_file());
    no_token_anywhere(&setup, &[&first, &second, &third]);
}

#[test]
fn the_secret_must_exist_and_the_system_must_accept_it() {
    let setup = Setup::new();
    let _app = setup.app();
    let netbox = FakeNetBox::start(vec![]);
    let url = netbox.url();
    let output = setup.run(&[
        "netbox",
        "preview",
        setup.ws(),
        "--url",
        &url,
        "--token-secret",
        "nothing",
    ]);
    assert_eq!(output.status.code(), Some(1));
    assert!(stderr(&output).contains("there is no secret called nothing"));
    assert!(output.stdout.is_empty());

    *netbox.status.lock().unwrap() = 401;
    let output = setup.netbox("preview", &netbox, &[]);
    assert_eq!(output.status.code(), Some(1));
    assert!(output.stdout.is_empty());
    assert!(
        stderr(&output).contains("refused the token (HTTP 401)"),
        "{}",
        stderr(&output)
    );
    no_token_anywhere(&setup, &[&output]);
}

#[test]
fn a_plain_http_address_that_is_not_this_computer_is_refused() {
    let setup = Setup::new();
    let _app = setup.app();
    let output = setup.run(&[
        "netbox",
        "preview",
        setup.ws(),
        "--url",
        "http://netbox.example.com",
        "--token-secret",
        "netbox-token",
    ]);
    assert_eq!(output.status.code(), Some(1));
    assert!(
        stderr(&output).contains("must be https"),
        "{}",
        stderr(&output)
    );
    no_token_anywhere(&setup, &[&output]);
}

#[test]
fn a_command_line_it_does_not_understand() {
    let setup = Setup::new();
    let ws = setup.ws();
    for args in [
        vec!["netbox"],
        vec!["netbox", "sync", ws],
        vec!["netbox", "preview", ws, "--token-secret", "t"],
        vec!["netbox", "preview", ws, "--url", "https://x"],
        vec![
            "netbox",
            "preview",
            "--url",
            "https://x",
            "--token-secret",
            "t",
        ],
        vec![
            "netbox",
            "preview",
            ws,
            "--url",
            "https://x",
            "--token-secret",
            "t",
            "--update",
        ],
        vec![
            "netbox",
            "preview",
            ws,
            "--url",
            "https://x",
            "--token-secret",
            "t",
            "--bogus",
        ],
        vec![
            "netbox",
            "apply",
            ws,
            "--url",
            "https://x",
            "--url",
            "https://y",
            "--token-secret",
            "t",
        ],
        vec![
            "netbox",
            "apply",
            ws,
            "--url",
            "https://x",
            "--token-secret",
            "t",
            "--site",
        ],
        vec![
            "netbox",
            "apply",
            ws,
            "--url",
            "https://x",
            "--token-secret",
            "t",
            "--nautobot=yes",
        ],
        vec![
            "netbox",
            "apply",
            ws,
            "--url",
            "https://x",
            "--token-secret",
            "t",
            "--rename",
        ],
        vec![
            "netbox",
            "preview",
            ws,
            "--url",
            "https://x",
            "--token-secret",
            "t",
            "--expect-digest",
            "abc",
        ],
    ] {
        let output = setup.run(&args);
        assert_eq!(
            output.status.code(),
            Some(2),
            "{args:?}: {}",
            stderr(&output)
        );
        assert!(output.stdout.is_empty(), "{args:?}");
    }
}

#[test]
fn apply_with_the_previewed_digest_refuses_what_the_system_answers_since() {
    let setup = Setup::new();
    let _app = setup.app();
    let netbox = FakeNetBox::start(vec![device(1, "r1", "Site A", "10.0.0.1")]);
    json_of(&setup.netbox("apply", &netbox, &[]));
    *netbox.devices.lock().unwrap() = vec![device(1, "r1", "Site A", "10.0.0.2")];
    let preview = setup.netbox("preview", &netbox, &[]);
    let digest = json_of(&preview)["preview"]["digest"]
        .as_str()
        .unwrap()
        .to_string();
    assert!(stderr(&preview).contains(&digest), "{}", stderr(&preview));

    // NetBox changes again before the scheduled apply.
    *netbox.devices.lock().unwrap() = vec![device(1, "r1", "Site A", "10.6.6.6")];
    let before = files_under(&setup.workspace);
    let refused = setup.netbox("apply", &netbox, &["--update", "--expect-digest", &digest]);
    assert_eq!(refused.status.code(), Some(1), "{}", stderr(&refused));
    assert!(
        stderr(&refused).contains("preview again"),
        "{}",
        stderr(&refused)
    );
    assert!(refused.stdout.is_empty());
    assert_eq!(files_under(&setup.workspace), before);

    *netbox.devices.lock().unwrap() = vec![device(1, "r1", "Site A", "10.0.0.2")];
    let applied = setup.netbox("apply", &netbox, &["--update", "--expect-digest", &digest]);
    let answer = json_of(&applied);
    assert_eq!(answer["report"]["updated"].as_array().unwrap().len(), 1);
    assert_eq!(answer["digest"], digest.as_str());
    assert!(fs::read_to_string(setup.workspace.join("Site A/r1.yaml"))
        .unwrap()
        .contains("10.0.0.2"));
}

#[test]
fn the_preview_says_what_an_update_would_clear() {
    let setup = Setup::new();
    let _app = setup.app();
    let netbox = FakeNetBox::start(vec![device(1, "r1", "Site A", "10.0.0.1")]);
    json_of(&setup.netbox("apply", &netbox, &[]));
    let mut now = device(1, "r1", "Site A", "10.0.0.1");
    now["tags"] = json!([]);
    now["custom_fields"] = json!({});
    *netbox.devices.lock().unwrap() = vec![now];
    let preview = setup.netbox("preview", &netbox, &[]);
    let answer = json_of(&preview);
    let clears = &answer["preview"]["hosts"][0]["clearsOnUpdate"];
    assert_eq!(clears["tags"], json!(["edge"]));
    assert_eq!(clears["custom"], json!(["owner"]));
    assert!(
        stderr(&preview).contains("apply --update would clear tag edge, custom field owner"),
        "{}",
        stderr(&preview)
    );
    json_of(&setup.netbox("apply", &netbox, &["--update"]));
    let r1 = fs::read_to_string(setup.workspace.join("Site A/r1.yaml")).unwrap();
    assert!(!r1.contains("edge") && !r1.contains("net-team"), "{r1}");
}

#[test]
fn a_sync_without_rename_lists_the_hosts_it_would_rename() {
    let setup = Setup::new();
    let _app = setup.app();
    let netbox = FakeNetBox::start(vec![device(1, "r1", "Site A", "10.0.0.1")]);
    // With nothing renamed, neither summary speaks of renames.
    let preview = setup.netbox("preview", &netbox, &[]);
    json_of(&preview);
    let first = setup.netbox("apply", &netbox, &[]);
    json_of(&first);
    for said in [stderr(&preview), stderr(&first)] {
        assert!(!said.contains("renamed"), "{said}");
    }
    *netbox.devices.lock().unwrap() = vec![device(1, "r1-new", "Site A", "10.0.0.1")];
    let host = || fs::read_to_string(setup.workspace.join("Site A/r1.yaml")).unwrap();

    let preview = setup.netbox("preview", &netbox, &[]);
    let answer = json_of(&preview);
    assert_eq!(
        answer["preview"]["hosts"][0]["rename"],
        json!({ "from": "r1", "to": "r1-new", "refused": null })
    );
    let said = stderr(&preview);
    assert!(
        said.contains("r1 would be renamed r1-new (apply --update --rename follows it)")
            && said.contains("1 would be renamed"),
        "{said}"
    );

    // Renames stay opt-in: each apply that does not follow them says which
    // hosts it left and what would follow them.
    for (more, hint) in [
        (&[][..], "(run with --update --rename)"),
        (&["--update"][..], "(run with --rename)"),
    ] {
        let apply = setup.netbox("apply", &netbox, more);
        let answer = json_of(&apply);
        assert_eq!(
            answer["would_rename"],
            json!([{ "from": "r1", "to": "r1-new" }]),
            "{more:?}"
        );
        let said = stderr(&apply);
        assert!(
            said.contains(&format!("r1 would be renamed r1-new {hint}"))
                && said.contains(&format!(", 1 would be renamed {hint}")),
            "{more:?}: {said}"
        );
        assert!(
            host().contains("name: r1\n") || !host().contains("name:"),
            "{}",
            host()
        );
    }

    let apply = setup.netbox("apply", &netbox, &["--update", "--rename"]);
    let answer = json_of(&apply);
    assert_eq!(answer["would_rename"], json!([]));
    // It follows the rename: no "would be renamed", no count of 0, and no
    // switch it was already given.
    let said = stderr(&apply);
    assert!(
        !said.contains("renamed") && !said.contains("--rename"),
        "{said}"
    );
    assert!(host().contains("name: r1-new"), "{}", host());
}

#[test]
fn a_preview_with_several_renames_says_the_switches_follow_them() {
    let setup = Setup::new();
    let _app = setup.app();
    let netbox = FakeNetBox::start(vec![
        device(1, "r1", "Site A", "10.0.0.1"),
        device(2, "r2", "Site A", "10.0.0.2"),
    ]);
    json_of(&setup.netbox("apply", &netbox, &[]));
    *netbox.devices.lock().unwrap() = vec![
        device(1, "r1-new", "Site A", "10.0.0.1"),
        device(2, "r2-new", "Site A", "10.0.0.2"),
    ];
    let preview = setup.netbox("preview", &netbox, &[]);
    json_of(&preview);
    let said = stderr(&preview);
    assert!(
        said.contains("r1 would be renamed r1-new (apply --update --rename follows it)")
            && said.contains("r2 would be renamed r2-new (apply --update --rename follows it)")
            && said.contains(", 2 would be renamed (apply --update --rename follows them)"),
        "{said}"
    );
}

#[test]
fn it_does_not_run_from_a_script_job() {
    let setup = Setup::new();
    let _app = setup.app();
    let netbox = FakeNetBox::start(vec![]);
    let url = netbox.url();
    let mut command = Command::new(BINARY);
    command
        .args([
            "netbox",
            "preview",
            setup.ws(),
            "--url",
            &url,
            "--token-secret",
            "netbox-token",
        ])
        .env("ENODIX_DATA_DIR", &setup.data)
        .env("ENODIX_JOB_TARGETS", setup.data.join("targets.json"));
    no_terminal(&mut command);
    let output = command.output().unwrap();
    assert_eq!(output.status.code(), Some(1));
    assert!(
        stderr(&output).contains("cannot run from a script job"),
        "{}",
        stderr(&output)
    );
}

#[test]
fn names_and_server_texts_are_printed_with_controls_escaped() {
    let setup = Setup::new();
    let _app = setup.app();
    let netbox = FakeNetBox::start(vec![
        device(1, "r1", "Site A", "10.0.0.1"),
        device(2, "r\u{1b}[31m2\u{202e}", "Site A", "10.0.0.2"),
    ]);
    let output = setup.netbox("preview", &netbox, &[]);
    let text = stderr(&output);
    assert!(
        !text.contains('\u{1b}') && !text.contains('\u{202e}'),
        "{text:?}"
    );
    assert!(text.contains("\\u{1b}"), "{text}");
    assert!(text.contains("1 skipped"), "{text}");
}

#[test]
fn a_copied_host_file_is_named_and_neither_host_is_updated() {
    let setup = Setup::new();
    let _app = setup.app();
    let netbox = FakeNetBox::start(vec![device(1, "r1", "Site B", "10.0.0.1")]);
    json_of(&setup.netbox("apply", &netbox, &[]));
    let original = fs::read_to_string(setup.workspace.join("Site B/r1.yaml")).unwrap();
    fs::create_dir_all(setup.workspace.join("Branch")).unwrap();
    fs::write(
        setup.workspace.join("Branch/b1.yaml"),
        original.replace("10.0.0.1", "10.9.9.9"),
    )
    .unwrap();
    let before = files_under(&setup.workspace);
    let expected =
        "`netbox_id` 1 is in `Branch/b1.yaml` and `Site B/r1.yaml`: remove it from one of them";

    let preview = setup.netbox("preview", &netbox, &[]);
    let answer = json_of(&preview);
    assert_eq!(answer["preview"]["hosts"][0]["outcome"]["kind"], "fail");
    assert_eq!(answer["preview"]["hosts"][0]["outcome"]["reason"], expected);
    assert!(stderr(&preview).contains(expected), "{}", stderr(&preview));

    let apply = setup.netbox("apply", &netbox, &["--update"]);
    assert_eq!(json_of(&apply)["report"]["failed"][0]["reason"], expected);
    assert!(stderr(&apply).contains(expected), "{}", stderr(&apply));
    assert_eq!(files_under(&setup.workspace), before);
}
