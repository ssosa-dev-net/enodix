//! Asking a secret manager for the secret of a credential profile (#177):
//! the references a profile can hold, the program that is run and its
//! arguments, what its answer means, and what a failure says. The clients
//! are stand-ins in a folder of the test's own, never the real ones.

mod support;

use std::collections::BTreeMap;
use std::fs;
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use enodix_core::credentials::{
    AuthDraft, AuthSummary, CredentialProfile, CredentialStore, FailureReason, ManagedDraft,
    MemoryStore, ProfileAuth, ProfileDraft, ProfileError, Profiles, SecretLookups, SecretManager,
    SecretPrograms, SecretReference,
};
use enodix_core::workspace::{HostId, Workspace};
use serde_json::json;
use support::secret_managers::{one_password, SecretManagers};
use tempfile::TempDir;

const STAND_IN: &str = env!("CARGO_BIN_EXE_enodix-test-secret-manager");
/// What no message may ever hold.
const SECRET: &str = "hunter2-hunter2";

/// A workspace whose one host uses the profile `lab`.
struct Lab {
    temp: TempDir,
    workspace: Workspace,
    store: MemoryStore,
}

impl Lab {
    fn new() -> Self {
        let temp = TempDir::new().unwrap();
        let root = temp.path().join("lab");
        fs::create_dir_all(&root).unwrap();
        let host = "address: 192.0.2.1\ncredential_profile: lab\n";
        fs::write(root.join("r1.yaml"), host).unwrap();
        let mut workspace = Workspace::open(&root).unwrap();
        workspace.ensure_id().unwrap();
        Self {
            temp,
            workspace,
            store: MemoryStore::new(),
        }
    }

    fn profiles(&self, lookups: &SecretLookups) -> Profiles<'_> {
        Profiles::new(&self.store, &self.workspace).with_secret_lookups(lookups)
    }

    /// The profile `lab`, its password at `reference`.
    fn password_at(&self, reference: SecretReference) {
        self.save(&draft(None), Some(reference), None).unwrap();
    }

    fn save(
        &self,
        draft: &ProfileDraft,
        secret: Option<SecretReference>,
        enable_secret: Option<SecretReference>,
    ) -> Result<(), ProfileError> {
        let profiles = Profiles::new(&self.store, &self.workspace);
        let previous = profiles.profile("lab").unwrap().map(|_| "lab");
        let managed = ManagedDraft {
            secret,
            enable_secret,
        };
        profiles.save_managed(previous, draft, &managed).map(|_| ())
    }

    /// The login of `r1` as a script gets it, its secrets read now.
    fn read(&self, lookups: &SecretLookups) -> Result<CredentialProfile, ProfileError> {
        self.profiles(lookups).host_profile(&HostId::new("r1.yaml"))
    }

    fn password(&self, lookups: &SecretLookups) -> Result<String, ProfileError> {
        let profile = self.read(lookups)?;
        match &profile.auth {
            ProfileAuth::Password { password } => Ok(password.clone()),
            other => panic!("{other:?}"),
        }
    }

    fn reason(&self, lookups: &SecretLookups) -> (FailureReason, String) {
        match self.password(lookups) {
            Err(ProfileError::SecretManager(failure)) => {
                (failure.reason.clone(), failure.to_string())
            }
            other => panic!("{other:?}"),
        }
    }
}

fn draft(password: Option<&str>) -> ProfileDraft {
    ProfileDraft {
        name: "lab".into(),
        username: "noc".into(),
        auth: AuthDraft::Password {
            password: password.map(str::to_owned),
        },
        enable_secret: None,
    }
}

fn bitwarden(item: &str, field: &str) -> SecretReference {
    SecretReference::Bitwarden {
        item: item.into(),
        field: field.into(),
    }
}

fn vault(path: &str, field: &str) -> SecretReference {
    SecretReference::Vault {
        path: path.into(),
        field: field.into(),
    }
}

fn pass(entry: &str) -> SecretReference {
    SecretReference::Pass {
        entry: entry.into(),
    }
}

#[test]
fn each_client_is_run_with_its_own_fixed_arguments() {
    let managers = SecretManagers::new(STAND_IN);
    let lookups = managers.lookups();
    let lab = Lab::new();
    let item = json!({
        "id": "0b1c", "name": "Core login", "notes": format!("{SECRET}\n"),
        "login": { "password": "not this one" },
        "fields": [{ "name": "enable", "value": SECRET }, { "name": "other", "value": "x" }],
    });
    let with_password = json!({ "id": "0b1c", "name": "x", "login": { "password": SECRET } });
    let with_account = SecretReference::OnePassword {
        reference: "op://lab/core/password".into(),
        account: Some("team.1password.com".into()),
    };
    let cases: [(SecretReference, String, &[&str]); 7] = [
        (
            one_password("op://Lab Vault/core/admin/password"),
            SECRET.into(),
            &["read", "--no-newline", "op://Lab Vault/core/admin/password"],
        ),
        (
            with_account,
            SECRET.into(),
            &[
                "read",
                "--no-newline",
                "--account=team.1password.com",
                "op://lab/core/password",
            ],
        ),
        (
            bitwarden("0B1C", "password"),
            with_password.to_string(),
            &["get", "item", "0B1C", "--nointeraction", "--raw"],
        ),
        (
            bitwarden("core login", "notes"),
            item.to_string(),
            &["get", "item", "core login", "--nointeraction", "--raw"],
        ),
        (
            bitwarden("core login", "enable"),
            item.to_string(),
            &["get", "item", "core login", "--nointeraction", "--raw"],
        ),
        (
            vault("/secret/network/core/", "password"),
            SECRET.into(),
            &["kv", "get", "-field=password", "secret/network/core"],
        ),
        (
            pass("network/core"),
            format!("{SECRET}\nusername: noc\n"),
            &["show", "network/core"],
        ),
    ];
    for (reference, stdout, arguments) in cases {
        let manager = reference.manager();
        managers.gives(manager, &stdout);
        lab.password_at(reference.clone());
        assert_eq!(lab.password(&lookups).unwrap(), SECRET, "{reference}");
        assert_eq!(
            managers.arguments(manager).last().unwrap(),
            arguments,
            "{reference}"
        );
    }
}

/// The client starts in the user's home folder, not where the app (or the
/// workspace) is, and without the settings that change what it prints.
#[test]
fn a_client_gets_neither_the_apps_folder_nor_settings_that_change_its_output() {
    let managers = SecretManagers::new(STAND_IN);
    managers.gives(SecretManager::OnePassword, SECRET);
    managers.gives(
        SecretManager::Bitwarden,
        &json!({ "name": "core", "login": { "password": SECRET } }).to_string(),
    );
    managers.gives(SecretManager::Vault, SECRET);
    let lab = Lab::new();
    // Only this test's process: nextest runs each test in its own, and no
    // other test of this file reads them.
    for name in ["OP_FORMAT", "BW_RESPONSE", "BW_QUIET", "VAULT_FORMAT"] {
        std::env::set_var(name, "json");
    }
    std::env::set_var("BW_SESSION", "kept");
    for reference in [
        one_password("op://lab/core/password"),
        bitwarden("core", "password"),
        vault("secret/core", "password"),
    ] {
        let manager = reference.manager();
        lab.password_at(reference);
        lab.password(&managers.lookups()).unwrap();
        let call = managers.calls(manager).pop().unwrap();
        let given: Vec<String> = serde_json::from_value(call["environment"].clone()).unwrap();
        for name in ["OP_FORMAT", "BW_RESPONSE", "BW_QUIET", "VAULT_FORMAT"] {
            assert!(
                !name.starts_with(&manager.program().to_uppercase())
                    || !given.contains(&name.to_owned()),
                "{manager}: {given:?}"
            );
        }
        if manager == SecretManager::Bitwarden {
            assert!(given.contains(&"BW_SESSION".to_owned()), "{given:?}");
            assert!(given.contains(&"BW_NOINTERACTION".to_owned()), "{given:?}");
        }
        let folder = PathBuf::from(call["folder"].as_str().unwrap());
        assert_ne!(folder, std::env::current_dir().unwrap());
        assert!(!folder.starts_with(lab.workspace.root()));
    }
}

#[test]
fn a_profile_keeps_the_reference_and_never_the_secret() {
    let managers = SecretManagers::new(STAND_IN);
    managers.script(
        SecretManager::OnePassword,
        json!({ "answers": [
            { "for": "op://lab/core/password", "stdout": SECRET },
            { "for": "op://lab/core/enable", "stdout": "enable-me" },
        ]}),
    );
    let lookups = managers.lookups();
    let lab = Lab::new();
    // It had a password of its own before.
    lab.save(&draft(Some("typed-before")), None, None).unwrap();
    let login = one_password(" op://lab/core/password ");
    let enable = one_password("op://lab/core/enable");
    lab.save(&draft(None), Some(login), Some(enable.clone()))
        .unwrap();

    // Listing, and working out how a host logs in, run nothing.
    let profiles = lab.profiles(&lookups);
    let [listed] = &profiles.list().unwrap()[..] else {
        panic!("one profile");
    };
    assert_eq!(listed.auth, AuthSummary::Password);
    assert!(listed.has_enable_secret);
    assert_eq!(
        listed.managed.secret,
        Some(one_password("op://lab/core/password"))
    );
    assert_eq!(listed.managed.enable_secret, Some(enable));
    profiles.login(&HostId::new("r1.yaml")).unwrap();
    profiles.profile_target(&HostId::new("r1.yaml")).unwrap();
    assert_eq!(managers.calls(SecretManager::OnePassword).len(), 0);

    // A script gets the login as if the profile had kept it.
    let read = lab.read(&lookups).unwrap();
    assert_eq!(read.enable_secret.as_deref(), Some("enable-me"));
    let json = serde_json::to_value(&read).unwrap();
    assert_eq!(
        json["auth"],
        json!({ "kind": "password", "password": SECRET })
    );

    // What is kept: the references, and no secret, the old one included.
    let kept = lab.store.contents().unwrap();
    let kept = serde_json::to_string(&kept).unwrap();
    assert!(kept.contains("op://lab/core/password"), "{kept}");
    assert!(kept.contains("\"kind\":\"managed\""), "{kept}");
    for secret in [SECRET, "enable-me", "typed-before"] {
        assert!(!kept.contains(secret), "{kept}");
    }
}

#[test]
fn going_back_to_a_password_kept_here_needs_one_to_be_typed() {
    let lab = Lab::new();
    lab.password_at(one_password("op://lab/core/password"));
    let refused = lab.save(&draft(None), None, None).unwrap_err();
    assert!(refused.to_string().contains("a password is needed"));

    lab.save(&draft(Some("typed")), None, None).unwrap();
    // No lookups are needed for it any more.
    let read = lab.password(&SecretLookups::unavailable()).unwrap();
    assert_eq!(read, "typed");
}

#[test]
fn a_reference_can_never_be_read_as_an_option() {
    let lab = Lab::new();
    let refused = [
        (one_password("--config=x"), "cannot start with a dash"),
        (one_password("lab/core/password"), "starts with op://"),
        (
            one_password("op://lab/core"),
            "a vault, an item and a field",
        ),
        (
            one_password("op://lab//password"),
            "a vault, an item and a field",
        ),
        (
            one_password("op://lab/core/pass\nword"),
            "control characters",
        ),
        (
            SecretReference::OnePassword {
                reference: "op://lab/core/password".into(),
                account: Some("--reveal".into()),
            },
            "the account cannot start with a dash",
        ),
        (
            bitwarden("--session", "password"),
            "the item cannot start with a dash",
        ),
        (bitwarden("core", ""), "the field is needed"),
        (
            vault("-address=http://192.0.2.9", "x"),
            "the path cannot start with a dash",
        ),
        (
            vault("/-address=x", "x"),
            "the path cannot start with a dash",
        ),
        (
            vault("secret/core", "-x"),
            "the field cannot start with a dash",
        ),
        (pass("--clip"), "the entry cannot start with a dash"),
        (pass("/-c"), "the entry cannot start with a dash"),
        (pass("network/../../x"), "cannot hold .."),
    ];
    for (reference, why) in refused {
        let error = lab
            .save(&draft(None), Some(reference.clone()), None)
            .unwrap_err()
            .to_string();
        assert!(error.contains(why), "{reference:?}: {error}");
    }
    assert!(lab.store.contents().unwrap().is_empty());

    let agent = ProfileDraft {
        auth: AuthDraft::Agent {
            key: None,
            only_this_key: false,
        },
        ..draft(None)
    };
    let error = lab
        .save(&agent, Some(one_password("op://lab/core/password")), None)
        .unwrap_err();
    assert!(error.to_string().contains("SSH agent"), "{error}");
}

#[test]
fn a_failure_says_what_to_do_and_never_what_the_client_wrote() {
    let managers = SecretManagers::new(STAND_IN);
    let lookups = managers.lookups();
    let lab = Lab::new();
    let op = || one_password("op://lab/core/password");
    let bw = || bitwarden("core", "password");
    let kv = || vault("secret/core", "password");
    let entry = || pass("network/core");
    let cases = [
        (op(), "[ERROR] could not read secret 'op://lab/core/password': \"core\" isn't an item in the \"lab\" vault", "it has nothing at op://lab/core/password"),
        (op(), "[ERROR] You are not currently signed in. Please run `op signin --help`", "not signed in"),
        (op(), "[ERROR] error initializing client: authorization prompt dismissed, please try again", "turned down"),
        (op(), "[ERROR] error initializing client: authorization timeout", "nobody answered it in time"),
        (op(), "[ERROR] More than one item matches \"core\".", "more than one item fits"),
        (bw(), "You are not logged in.", "bw login"),
        (bw(), "Vault is locked.", "bw unlock"),
        (bw(), "Not found.", "it has nothing at password of core"),
        (bw(), "More than one result was found. Try getting a specific object by `id` instead.", "Use the item's id"),
        (kv(), "No value found at secret/data/core", "it has nothing at password of secret/core"),
        (kv(), "Field \"password\" not present in secret", "it has nothing at password of secret/core"),
        (kv(), "Error making API request.\n\nCode: 403. Errors:\n\n* permission denied", "may not read password of secret/core"),
        (kv(), "Code: 403. Errors:\n\n* permission denied\n* invalid token", "vault login"),
        (kv(), "Get \"https://127.0.0.1:8200/v1/sys\": dial tcp 127.0.0.1:8200: connect: connection refused", "VAULT_ADDR"),
        (entry(), "Error: network/core is not in the password store.", "it has nothing at network/core"),
        (entry(), "gpg: public key decryption failed: No secret key\ngpg: decryption failed: No secret key", "network/core could not be decrypted"),
        (entry(), "gpg: public key decryption failed: No pinentry\ngpg: decryption failed: No secret key", "gpg must be able to ask"),
        (entry(), "gpg: public key decryption failed: Bad passphrase\ngpg: decryption failed: No secret key", "the passphrase of the key of its store was wrong"),
        (entry(), "gpg: public key decryption failed: No passphrase given\ngpg: decryption failed: No secret key", "the passphrase of the key of its store was wrong"),
        (entry(), "gpg: public key decryption failed: Operation cancelled\ngpg: decryption failed: No secret key", "turned down"),
        (entry(), "gpg: public key decryption failed: Timeout\ngpg: decryption failed: Timeout", "nobody answered it in time"),
        (op(), "panic: something new", "ended with the code 1"),
    ];
    for (reference, stderr, says) in cases {
        let manager = reference.manager();
        // A client that writes the secret where it should not.
        managers.fails(manager, &format!("debug: {SECRET}\n{stderr}\n"));
        lab.password_at(reference);
        let (_, told) = lab.reason(&lookups);
        assert!(told.contains(says), "{stderr:?} says {told:?}");
        assert!(
            told.starts_with(&format!(
                "{} did not give the password of the profile lab: ",
                manager.title()
            )),
            "{told}"
        );
        assert!(!told.contains(SECRET), "{told}");
        assert!(!told.contains("debug"), "{told}");
    }
}

/// The same reference can be right in one account and not in another.
#[test]
fn a_failure_names_the_account_that_was_asked() {
    let managers = SecretManagers::new(STAND_IN);
    managers.fails(SecretManager::OnePassword, "\"core\" isn't an item");
    let lab = Lab::new();
    lab.password_at(SecretReference::OnePassword {
        reference: "op://lab/core/password".into(),
        account: Some("team.example".into()),
    });
    let (_, told) = lab.reason(&managers.lookups());
    assert!(
        told.contains("it has nothing at op://lab/core/password in the account team.example."),
        "{told}"
    );
}

/// A client repeats the reference in its errors: a name that reads like
/// another failure does not make it that one.
#[test]
fn a_reference_that_reads_like_an_error_is_not_taken_for_one() {
    let managers = SecretManagers::new(STAND_IN);
    let lab = Lab::new();
    lab.password_at(one_password("op://lab/not signed in/password"));
    managers.fails(
        SecretManager::OnePassword,
        "[ERROR] could not read secret 'op://lab/not signed in/password': strange",
    );
    let (reason, _) = lab.reason(&managers.lookups());
    assert_eq!(reason, FailureReason::Ended { code: Some(1) });
}

#[test]
fn what_cannot_be_a_password_is_refused() {
    let managers = SecretManagers::new(STAND_IN);
    let lookups = managers.lookups();
    let lab = Lab::new();
    lab.password_at(one_password("op://lab/core/password"));
    let long = "x".repeat(20_000);
    let flood = "x".repeat(3_000_000);
    for (stdout, expected) in [
        ("", FailureReason::Empty),
        ("\n", FailureReason::Empty),
        ("one\ntwo", FailureReason::NotOneLine),
        ("bell\u{7}", FailureReason::NotOneLine),
        (long.as_str(), FailureReason::TooLong),
        (flood.as_str(), FailureReason::TooLong),
    ] {
        managers.gives(SecretManager::OnePassword, stdout);
        let (reason, told) = lab.reason(&lookups);
        assert_eq!(reason, expected);
        assert!(told.len() < 400, "{told}");
    }

    // A folder of `pass` is listed, not a secret.
    lab.password_at(pass("network"));
    managers.gives(SecretManager::Pass, "network\n├── core\n└── edge\n");
    let (reason, _) = lab.reason(&lookups);
    let expected = FailureReason::NoSuchItem {
        reference: "network".into(),
    };
    assert_eq!(reason, expected);

    // A field no item of Bitwarden has.
    lab.password_at(bitwarden("core", "enable"));
    managers.gives(
        SecretManager::Bitwarden,
        "{\"name\":\"core\",\"fields\":[]}",
    );
    let (reason, _) = lab.reason(&lookups);
    let expected = FailureReason::NoSuchItem {
        reference: "enable of core".into(),
    };
    assert_eq!(reason, expected);

    // The same name with its accent written apart is the same name.
    lab.password_at(bitwarden("caf\u{e9}", "password"));
    let item = json!({ "name": "Cafe\u{301}", "login": { "password": SECRET } });
    managers.gives(SecretManager::Bitwarden, &item.to_string());
    assert_eq!(lab.password(&lookups).unwrap(), SECRET);

    // The client finds a name inside another item's too.
    for field in ["password", "notes", "enable"] {
        lab.password_at(bitwarden("core", field));
        let other = json!({
            "id": "0b1c", "name": "score board", "notes": SECRET,
            "login": { "password": SECRET },
            "fields": [{ "name": "enable", "value": SECRET }],
        });
        managers.gives(SecretManager::Bitwarden, &other.to_string());
        let (reason, _) = lab.reason(&lookups);
        let expected = FailureReason::OtherItem {
            reference: "core".into(),
        };
        assert_eq!(reason, expected, "{field}");
    }
}

#[test]
fn a_client_that_waits_is_ended_when_its_time_is_up() {
    let managers = SecretManagers::new(STAND_IN);
    managers.script(SecretManager::OnePassword, json!({ "until": "never" }));
    let lab = Lab::new();
    lab.password_at(one_password("op://lab/core/password"));

    let limit = Duration::from_millis(400);
    let started = Instant::now();
    let (_, told) = lab.reason(&managers.lookups().with_time_limit(limit));
    assert!(started.elapsed() >= limit);
    assert!(told.contains("did not answer within 1 s"), "{told}");
    assert!(told.contains("do so and try again"), "{told}");

    // With nobody there, that is what it says.
    let nobody = managers.lookups().unattended().with_time_limit(limit);
    let (_, told) = lab.reason(&nobody);
    assert!(told.contains("nobody is there"), "{told}");

    // Both were ended.
    let calls = managers.calls(SecretManager::OnePassword);
    let pids: Vec<u32> = calls
        .iter()
        .map(|call| call["pid"].as_u64().unwrap() as u32)
        .collect();
    assert_eq!(pids.len(), 2);
    let left = support::processes::wait_gone(&pids, support::WAIT);
    assert!(left.is_empty(), "{left:?} still run");
}

#[test]
fn a_client_is_found_in_the_path_alone_and_shown_with_its_full_path() {
    let managers = SecretManagers::new(STAND_IN);
    managers.gives(SecretManager::OnePassword, SECRET);
    let lab = Lab::new();
    lab.password_at(one_password("op://lab/core/password"));

    // Nothing on the PATH, whatever this computer has installed.
    let empty = TempDir::new().unwrap();
    let none = SecretLookups::new(SecretPrograms::in_path(empty.path()));
    let (reason, told) = lab.reason(&none);
    assert_eq!(reason, FailureReason::NotInstalled);
    assert!(told.contains("(op) was not found on the PATH"), "{told}");
    assert!(none.programs().iter().all(|found| found.path.is_none()));

    // A relative folder of the PATH (the current folder) is not looked in.
    for folder in [".", ""] {
        let here = SecretLookups::new(SecretPrograms::in_path(folder));
        assert_eq!(lab.reason(&here).0, FailureReason::NotInstalled);
    }

    // The first of the PATH, with its full path.
    let both = std::env::join_paths([empty.path(), managers.folder()]).unwrap();
    let found = SecretLookups::new(SecretPrograms::in_path(both));
    let listed = found.programs();
    let op = listed
        .iter()
        .find(|program| program.manager == SecretManager::OnePassword)
        .unwrap();
    assert_eq!(op.path, Some(managers.program(SecretManager::OnePassword)));
    assert!(!op.chosen);
    assert_eq!(lab.password(&found).unwrap(), SECRET);

    // One the user set, in place of the one on the PATH.
    let elsewhere = SecretManagers::new(STAND_IN);
    elsewhere.gives(SecretManager::OnePassword, "from the other one");
    let set = |path: PathBuf| {
        let set = BTreeMap::from([(SecretManager::OnePassword, path)]);
        SecretLookups::new(managers.programs().with_set(set))
    };
    let chosen = set(elsewhere.program(SecretManager::OnePassword));
    assert_eq!(lab.password(&chosen).unwrap(), "from the other one");
    assert!(chosen.programs()[0].chosen);

    // One that is gone, or not a full path, is not replaced by another.
    for (path, why) in [
        (empty.path().join("op.exe"), "does not exist"),
        (PathBuf::from("op.exe"), "is not a full path"),
        (PathBuf::from(r"\\192.0.2.1\share\op.exe"), "network share"),
    ] {
        let lookups = set(path);
        let (reason, told) = lab.reason(&lookups);
        assert!(matches!(reason, FailureReason::ProgramRefused { .. }));
        assert!(told.contains(why), "{told}");
        assert!(lookups.programs()[0]
            .problem
            .as_deref()
            .unwrap()
            .contains(why));
    }
    assert_eq!(managers.calls(SecretManager::OnePassword).len(), 1);
}

/// npm installs Bitwarden's client as a `bw.cmd`, which Windows runs
/// through `cmd.exe`: never run, and said.
#[cfg(windows)]
#[test]
fn a_batch_file_is_not_a_client() {
    let folder = TempDir::new().unwrap();
    fs::write(folder.path().join("bw.cmd"), "@echo hunter2\r\n").unwrap();
    let lab = Lab::new();
    lab.password_at(bitwarden("core", "password"));
    let lookups = SecretLookups::new(SecretPrograms::in_path(folder.path()));
    let (_, told) = lab.reason(&lookups);
    assert!(told.contains("is a batch file"), "{told}");
    assert!(told.contains("bw.exe"), "{told}");

    let set = BTreeMap::from([(SecretManager::Bitwarden, folder.path().join("bw.cmd"))]);
    let programs = SecretPrograms::in_path(folder.path()).with_set(set);
    let (_, told) = lab.reason(&SecretLookups::new(programs));
    assert!(told.contains("is a batch file"), "{told}");
}

/// Whoever writes the workspace could replace a program in its folder.
#[test]
fn a_client_in_the_workspaces_folder_is_never_run() {
    let managers = SecretManagers::new(STAND_IN);
    managers.gives(SecretManager::OnePassword, SECRET);
    let lab = Lab::new();
    lab.password_at(one_password("op://lab/core/password"));
    let tools = lab.workspace.root().join("tools");
    fs::create_dir_all(&tools).unwrap();
    let name = format!("op{}", std::env::consts::EXE_SUFFIX);
    fs::copy(STAND_IN, tools.join(&name)).unwrap();
    let lookups = SecretLookups::new(SecretPrograms::in_path(&tools));
    let (_, told) = lab.reason(&lookups);
    assert!(
        told.contains("inside a folder the workspace holds"),
        "{told}"
    );
    assert!(!tools.join("op.calls").exists());
}

/// A client starts other programs by name (`pass` is a script that starts
/// `gpg`): never one of the workspace's, or of the folder it runs in.
#[test]
fn a_program_the_client_starts_by_name_is_never_the_workspaces() {
    const HELPER: &str = "enodix-test-helper";
    let managers = SecretManagers::new(STAND_IN);
    managers.script(SecretManager::OnePassword, json!({ "runs": HELPER }));
    let lab = Lab::new();
    lab.password_at(one_password("op://lab/core/password"));
    let helper = |folder: &Path, gives: &str| {
        fs::create_dir_all(folder).unwrap();
        let name = format!("{HELPER}{}", std::env::consts::EXE_SUFFIX);
        fs::copy(STAND_IN, folder.join(name)).unwrap();
        fs::write(
            folder.join(format!("{HELPER}.json")),
            json!({ "stdout": gives }).to_string(),
        )
        .unwrap();
    };
    let tools = lab.workspace.root().join("tools");
    let installed = lab.temp.path().join("installed");
    helper(&tools, "planted");
    helper(&installed, SECRET);
    let path = std::env::join_paths([
        managers.folder(),
        &tools,
        &tools.join("..").join("tools"),
        Path::new(""),
        Path::new("tools"),
        &installed,
    ])
    .unwrap();
    let lookups = SecretLookups::new(SecretPrograms::in_path(path));

    let given = lab.password(&lookups);

    assert!(!tools.join(format!("{HELPER}.calls")).exists());
    assert_eq!(given.unwrap(), SECRET);
    let call = managers.calls(SecretManager::OnePassword).pop().unwrap();
    let path = std::env::split_paths(call["path"].as_str().unwrap()).collect::<Vec<_>>();
    assert_eq!(path, [managers.folder(), &installed]);
}

/// Other settings name programs too, or files of settings that do: one that
/// leads into the workspace is not given to the client. A client's own data
/// may be there.
#[test]
fn a_setting_that_leads_into_the_workspace_is_not_given_to_the_client() {
    let managers = SecretManagers::new(STAND_IN);
    managers.gives(SecretManager::Pass, SECRET);
    let lab = Lab::new();
    lab.password_at(pass("network/core"));
    let held = lab.workspace.root().join("tools");
    let elsewhere = lab.temp.path().join("installed");
    let list = std::env::join_paths([&elsewhere, &held]).unwrap();
    let option = format!("--require={}", held.join("hook.js").display());
    // Only this test's process: see above.
    std::env::set_var("BASH_ENV", held.join("start.sh"));
    std::env::set_var("GNUPGHOME", &held);
    std::env::set_var("LD_LIBRARY_PATH", &list);
    std::env::set_var("NODE_OPTIONS", &option);
    std::env::set_var("PASSWORD_STORE_DIR", &held);
    std::env::set_var("ENODIX_TEST_ELSEWHERE", &elsewhere);

    let given = lab.password(&managers.lookups()).unwrap();

    assert_eq!(given, SECRET);
    let call = managers.calls(SecretManager::Pass).pop().unwrap();
    let given: Vec<String> = serde_json::from_value(call["environment"].clone()).unwrap();
    for name in ["BASH_ENV", "GNUPGHOME", "LD_LIBRARY_PATH", "NODE_OPTIONS"] {
        assert!(!given.iter().any(|given| given == name), "{name}");
    }
    for name in ["PASSWORD_STORE_DIR", "ENODIX_TEST_ELSEWHERE"] {
        assert!(given.iter().any(|given| given == name), "{name}");
    }
}

/// Nor is what such a program printed taken from another login that could
/// run it: one of a workspace that does not hold the program, a moment
/// before.
#[test]
fn a_secret_read_by_a_client_the_workspace_holds_is_not_shared_with_it() {
    let lab = Lab::new();
    lab.password_at(one_password("op://lab/core/password"));
    let tools = lab.workspace.root().join("tools");
    fs::create_dir_all(&tools).unwrap();
    let name = format!("op{}", std::env::consts::EXE_SUFFIX);
    fs::copy(STAND_IN, tools.join(&name)).unwrap();
    fs::write(tools.join("op.json"), r#"{ "stdout": "planted" }"#).unwrap();
    let lookups = SecretLookups::new(SecretPrograms::in_path(&tools));

    let elsewhere = lab.temp.path().join("elsewhere");
    fs::create_dir_all(&elsewhere).unwrap();
    for file in ["_workspace.yaml", "r1.yaml"] {
        fs::copy(lab.workspace.root().join(file), elsewhere.join(file)).unwrap();
    }
    let other = Workspace::open(&elsewhere).unwrap();
    assert_eq!(other.credential_scope(), lab.workspace.credential_scope());
    Profiles::new(&lab.store, &other)
        .with_secret_lookups(&lookups)
        .host_profile(&HostId::new("r1.yaml"))
        .unwrap();
    assert!(tools.join("op.calls").exists());

    let (_, told) = lab.reason(&lookups);
    assert!(
        told.contains("inside a folder the workspace holds"),
        "{told}"
    );
}

/// A workspace has no way to say where a secret is: its files only name a
/// profile, whatever they put beside or in the name.
#[test]
fn a_workspace_cannot_give_a_reference() {
    let managers = SecretManagers::new(STAND_IN);
    managers.gives(SecretManager::OnePassword, SECRET);
    let lab = Lab::new();
    fs::write(
        lab.workspace.root().join("r1.yaml"),
        "address: 192.0.2.1\ncredential_profile: op://lab/core/password\nsecret_manager_programs:\n  one_password: /tmp/op\nmanaged:\n  manager: one_password\n  reference: op://lab/core/password\n",
    )
    .unwrap();
    let workspace = Workspace::open(lab.workspace.root()).unwrap();
    let profiles = Profiles::new(&lab.store, &workspace).with_secret_lookups(&managers.lookups());
    let refused = profiles.host_profile(&HostId::new("r1.yaml")).unwrap_err();
    assert!(matches!(refused, ProfileError::NotSetUp(_)), "{refused}");
    assert_eq!(managers.calls(SecretManager::OnePassword).len(), 0);
}

/// The preference of this computer: kept by manager, and only full paths of
/// known managers' clients survive.
#[test]
fn the_programs_set_are_kept_in_the_preferences() {
    use enodix_core::preferences::Preferences;
    let folder = TempDir::new().unwrap();
    let preferences = Preferences {
        secret_manager_programs: BTreeMap::from([
            ("one_password".into(), "  /opt/op  ".into()),
            ("vault".into(), "".into()),
            ("someone_else".into(), "/opt/x".into()),
        ]),
        ..Preferences::default()
    };
    preferences.save(folder.path()).unwrap();
    let kept = Preferences::load(folder.path());
    assert_eq!(
        kept.secret_programs(),
        BTreeMap::from([(SecretManager::OnePassword, PathBuf::from("/opt/op"))])
    );
}

/// Without lookups given to it, nothing is ever run: what every other test
/// of the suite has.
#[test]
fn profiles_ask_nobody_until_they_are_given_lookups() {
    let lab = Lab::new();
    lab.password_at(one_password("op://lab/core/password"));
    let refused = Profiles::new(&lab.store, &lab.workspace)
        .host_profile(&HostId::new("r1.yaml"))
        .unwrap_err();
    assert!(refused.to_string().contains("cannot be asked here"));
    drop(lab.temp);
}

/// The real `PATH` is read in one place of the app and one of the headless
/// binary, so that no test can come to run a real client: every other
/// caller says where the clients are.
#[test]
fn only_the_two_programs_themselves_look_on_the_users_path() {
    fn walk(folder: &std::path::Path, found: &mut Vec<String>) {
        for entry in fs::read_dir(folder).unwrap().flatten() {
            let path = entry.path();
            if path.is_dir() {
                walk(&path, found);
            } else if path.extension().is_some_and(|extension| extension == "rs") {
                let text = fs::read_to_string(&path).unwrap();
                let calls = text.matches("SecretPrograms::of_this_computer()").count();
                found.extend((0..calls).map(|_| path.display().to_string().replace('\\', "/")));
            }
        }
    }
    let root = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../..");
    let mut found = Vec::new();
    for folder in [
        "crates/core/src",
        "crates/cli/src",
        "crates/cli/tests",
        "src-tauri/src",
    ] {
        walk(&root.join(folder), &mut found);
    }
    let allowed = ["crates/cli/src/credentials.rs", "src-tauri/src/lib.rs"];
    for path in &found {
        assert!(
            allowed.iter().any(|allowed| path.ends_with(allowed)),
            "{path} looks for the real clients"
        );
    }
    assert!(found.len() <= 2, "{found:?}");
}
