//! A stored login follows the address the workspace gives its host (#93):
//! where each host's profile last logged in is kept on this computer, a
//! stored password waits for the user's yes before it goes to another
//! address (a jump host's too), a key or agent login goes on and the
//! host-key card says the host moved, a job skips such a host, the
//! automatic reconnect stops when the address changed while it waited, and
//! a workspace identifier seen at a new folder may use the stored profiles
//! only after the user's yes.

mod support;

use std::fs;
use std::path::Path;

use enodix_core::credentials::{
    AuthDraft, CredentialProfile, CredentialStore, FolderAccess, HostLogin, LoginPlace,
    LoginPlaces, MemoryStore, ProfileAuth, ProfileDraft, ProfileError, Profiles, SecretError,
    Secrets,
};
use enodix_core::files::{FileConnection, OpeningEvent};
use enodix_core::job::{self, JobStep, JobTarget, SkipReason};
use enodix_core::known_hosts::KnownHosts;
use enodix_core::session::{
    CloseReason, HostKeyDecision, HostSession, HostWay, OpenError, OpenOptions, ReconnectRefused,
    Reconnection, SessionEvents, SessionId, SessionManager, SessionState, SessionTarget, SshAuth,
    TerminalSize, TypedLogin,
};
use enodix_core::workspace::{HostId, Workspace};
use support::{
    next_host_key_question, next_state, output_ending_with, TestSshServer, PASSWORD, PROMPT,
    USERNAME,
};
use tempfile::TempDir;

const SIZE: TerminalSize = TerminalSize { cols: 80, rows: 24 };
const PROFILE: HostWay = HostWay::Ssh { typed: None };

/// A workspace made of `files`, with a store for its profiles and the
/// places logins went to, both in memory.
struct Lab {
    _temp: TempDir,
    workspace: Workspace,
    store: MemoryStore,
    places: LoginPlaces,
}

impl Lab {
    fn new(files: &[(&str, String)]) -> Self {
        let temp = TempDir::new().unwrap();
        let root = temp.path().join("lab");
        write_all(&root, files);
        let mut workspace = Workspace::open(&root).unwrap();
        workspace.ensure_id().unwrap();
        Self {
            _temp: temp,
            workspace,
            store: MemoryStore::new(),
            places: LoginPlaces::in_memory(),
        }
    }

    fn profiles(&self) -> Profiles<'_> {
        Profiles::new(&self.store, &self.workspace).with_places(self.places.clone())
    }

    fn password_profile(&self, name: &str) {
        self.put(
            name,
            ProfileAuth::Password {
                password: PASSWORD.into(),
            },
            None,
        );
    }

    fn put(&self, name: &str, auth: ProfileAuth, enable_secret: Option<&str>) {
        self.store
            .put(
                &self.workspace.credential_scope(),
                &CredentialProfile {
                    name: name.into(),
                    username: USERNAME.into(),
                    auth,
                    enable_secret: enable_secret.map(str::to_owned),
                },
            )
            .unwrap();
    }

    /// Changes a file outside the app, and reloads (as live reload does).
    fn rewrite(&mut self, path: &str, text: &str) {
        fs::write(self.workspace.root().join(path), text).unwrap();
        assert!(self.workspace.refresh().unwrap());
    }

    /// The user says yes to the changes the app shows for `id` now.
    fn accept(&self, id: &HostId) {
        let shown = self.profiles().address_changes(id).unwrap();
        self.profiles().accept_address(id, &shown).unwrap();
    }

    fn open(&self, manager: &SessionManager, id: &str) -> (SessionId, SessionEvents) {
        let session = self.profiles().host_session(&host_id(id), PROFILE).unwrap();
        manager.open_host(session, SIZE, OpenOptions::default())
    }
}

fn write_all(root: &Path, files: &[(&str, String)]) {
    fs::create_dir_all(root).unwrap();
    for (path, text) in files {
        let file = root.join(path);
        fs::create_dir_all(file.parent().unwrap()).unwrap();
        fs::write(file, text).unwrap();
    }
}

fn host_id(id: &str) -> HostId {
    HostId::new(id)
}

fn host(port: u16, extra: &str) -> String {
    format!("address: 127.0.0.1\nport: {port}\n{extra}")
}

async fn connected(events: &mut SessionEvents) {
    assert_eq!(next_state(events).await, SessionState::Connecting);
    assert_eq!(next_state(events).await, SessionState::Connected);
    output_ending_with(events, PROMPT).await;
}

async fn exit(manager: &SessionManager, id: SessionId, events: &mut SessionEvents) {
    manager.write(id, b"exit\r".to_vec()).unwrap();
    assert!(matches!(
        next_state(events).await,
        SessionState::Closed(CloseReason::RemoteExited { .. })
    ));
}

/// The address changes a refused login names, as the user reads them.
fn said(error: ProfileError) -> String {
    match error {
        ProfileError::AddressChanged(changes) => changes.to_string(),
        other => panic!("expected an address change, got {other:?}"),
    }
}

#[tokio::test]
async fn a_stored_password_waits_for_a_yes_before_it_goes_to_a_new_address() {
    let old = TestSshServer::start().await;
    let new = TestSshServer::start().await;
    let mut lab = Lab::new(&[("r1.yaml", host(old.port(), "credential_profile: lab\n"))]);
    lab.password_profile("lab");
    let manager = support::manager();

    // The first login is kept without a word.
    let (id, mut events) = lab.open(&manager, "r1.yaml");
    connected(&mut events).await;
    exit(&manager, id, &mut events).await;
    assert!(lab
        .profiles()
        .address_changes(&host_id("r1.yaml"))
        .unwrap()
        .is_empty());

    // A pulled change points r1 at another device.
    lab.rewrite("r1.yaml", &host(new.port(), "credential_profile: lab\n"));
    let r1 = host_id("r1.yaml");
    let expected = format!(
        "r1 was 127.0.0.1 port {} and is now 127.0.0.1 port {}",
        old.port(),
        new.port()
    );
    match lab.profiles().login(&r1).unwrap() {
        HostLogin::Moved(changes) => {
            assert_eq!(changes.host, r1);
            assert_eq!(changes.changes.len(), 1);
            assert_eq!(changes.changes[0].to_string(), expected);
            assert_eq!(changes.changes[0].profile, "lab");
            assert!(changes.changes[0].sends_secret);
        }
        other => panic!("expected the move to be said, got {other:?}"),
    }
    let refused = said(lab.profiles().host_session(&r1, PROFILE).unwrap_err());
    assert!(refused.starts_with(&expected), "{refused}");
    assert!(refused.contains("not sent there"), "{refused}");
    assert!(lab.profiles().profile_target(&r1).is_err());
    // Nothing reached the new address.
    assert_eq!(new.connections(), 0);

    // The user says go on: it logs in there, and asks no more.
    lab.accept(&r1);
    assert!(matches!(
        lab.profiles().login(&r1).unwrap(),
        HostLogin::Profile { .. }
    ));
    let (_id, mut events) = lab.open(&manager, "r1.yaml");
    connected(&mut events).await;
    assert_eq!(new.connections(), 1);
    assert_eq!(
        lab.places.last(&lab.workspace.credential_scope(), &r1),
        Some(LoginPlace::new("127.0.0.1", new.port()))
    );
}

#[tokio::test]
async fn a_typed_login_is_not_held_back_by_the_host_s_own_move() {
    let old = TestSshServer::start().await;
    let new = TestSshServer::start().await;
    let mut lab = Lab::new(&[("r1.yaml", host(old.port(), "credential_profile: lab\n"))]);
    lab.password_profile("lab");
    let r1 = host_id("r1.yaml");
    lab.profiles().profile_target(&r1).unwrap();
    lab.rewrite("r1.yaml", &host(new.port(), "credential_profile: lab\n"));

    // The password typed is the user's own choice for where it goes.
    let typed = HostWay::Ssh {
        typed: Some(TypedLogin {
            username: USERNAME.into(),
            password: PASSWORD.into(),
        }),
    };
    let session = lab.profiles().host_session(&r1, typed).unwrap();
    let manager = support::manager();
    let (_id, mut events) = manager.open_host(session, SIZE, OpenOptions::default());
    connected(&mut events).await;
    // The stored one still waits.
    assert!(lab.profiles().profile_target(&r1).is_err());
}

#[tokio::test]
async fn an_enable_secret_waits_too_even_with_a_key_login() {
    let old = TestSshServer::start().await;
    let mut lab = Lab::new(&[("r1.yaml", host(old.port(), "credential_profile: lab\n"))]);
    let key = lab._temp.path().join("id_ed25519");
    old.write_client_key(&key, None);
    lab.put(
        "lab",
        ProfileAuth::PrivateKey {
            key_file: key,
            passphrase: None,
        },
        Some("enable sesame"),
    );
    let r1 = host_id("r1.yaml");
    lab.profiles().profile_target(&r1).unwrap();
    lab.rewrite(
        "r1.yaml",
        &host(old.port() + 1, "credential_profile: lab\n"),
    );

    assert!(matches!(
        lab.profiles().login(&r1).unwrap(),
        HostLogin::Moved(_)
    ));
}

#[tokio::test]
async fn a_key_login_goes_on_and_the_host_key_card_says_the_host_moved() {
    let old = TestSshServer::start().await;
    let new = TestSshServer::start().await;
    let mut lab = Lab::new(&[("r1.yaml", host(old.port(), "credential_profile: lab\n"))]);
    let key = lab._temp.path().join("id_ed25519");
    new.write_client_key(&key, None);
    lab.put(
        "lab",
        ProfileAuth::PrivateKey {
            key_file: key,
            passphrase: None,
        },
        None,
    );
    let r1 = host_id("r1.yaml");
    lab.profiles().profile_target(&r1).unwrap();
    lab.rewrite("r1.yaml", &host(new.port(), "credential_profile: lab\n"));

    // Not waited on: a key proves the login and gives the device nothing
    // it can use again.
    let changes = lab.profiles().address_changes(&r1).unwrap();
    assert_eq!(changes.len(), 1);
    assert!(!changes[0].sends_secret);
    assert!(matches!(
        lab.profiles().login(&r1).unwrap(),
        HostLogin::Profile { .. }
    ));

    // No key is known there: the card says where r1 was.
    let data = TempDir::new().unwrap();
    let manager = SessionManager::new(KnownHosts::in_data_folder(data.path()));
    let (id, mut events) = lab.open(&manager, "r1.yaml");
    assert_eq!(next_state(&mut events).await, SessionState::Connecting);
    let question = next_host_key_question(&mut events).await;
    assert_eq!(
        question.moved.as_deref(),
        Some(
            format!(
                "r1 was 127.0.0.1 port {} and is now 127.0.0.1 port {}",
                old.port(),
                new.port()
            )
            .as_str()
        )
    );
    manager
        .decide_host_key_question(id, question.id, HostKeyDecision::Cancel)
        .unwrap();
    assert!(matches!(
        next_state(&mut events).await,
        SessionState::Closed(CloseReason::Failed(OpenError::HostKeyNotTrusted))
    ));
    // The new address is kept: the card says it once.
    assert!(lab.profiles().address_changes(&r1).unwrap().is_empty());
}

#[tokio::test]
async fn a_jump_host_s_stored_password_waits_for_a_yes_too() {
    let bastion = TestSshServer::start().await;
    let moved = TestSshServer::start().await;
    let router = TestSshServer::start().await;
    let mut lab = Lab::new(&[
        (
            "bastion.yaml",
            host(bastion.port(), "credential_profile: hop\n"),
        ),
        (
            "router.yaml",
            host(router.port(), "jump_host: bastion.yaml\n"),
        ),
    ]);
    lab.password_profile("hop");
    let router_id = host_id("router.yaml");
    // The router has no profile: its login is typed, the hop's is stored.
    lab.profiles()
        .prompted_target(&router_id, USERNAME.into(), PASSWORD.into())
        .unwrap();
    lab.rewrite(
        "bastion.yaml",
        &host(moved.port(), "credential_profile: hop\n"),
    );

    let expected = format!(
        "the jump host bastion was 127.0.0.1 port {} and is now 127.0.0.1 port {}",
        bastion.port(),
        moved.port()
    );
    match lab.profiles().login(&router_id).unwrap() {
        HostLogin::Moved(changes) => {
            assert_eq!(changes.host, router_id);
            assert_eq!(changes.changes[0].to_string(), expected);
            assert!(changes.changes[0].jump_host);
        }
        other => panic!("expected the jump host's move, got {other:?}"),
    }
    let refused = lab
        .profiles()
        .prompted_target(&router_id, USERNAME.into(), PASSWORD.into())
        .unwrap_err();
    assert!(said(refused).starts_with(&expected));
    // Telnet through it waits as well.
    assert!(lab.profiles().telnet_target(&router_id).is_err());
    assert_eq!(moved.connections(), 0);

    lab.accept(&router_id);
    let target = lab
        .profiles()
        .prompted_target(&router_id, USERNAME.into(), PASSWORD.into())
        .unwrap();
    assert_eq!(target.jump_hosts[0].port, moved.port());
}

#[tokio::test]
async fn a_job_skips_a_host_whose_stored_password_would_go_to_a_new_address() {
    let r1 = TestSshServer::start_device("r1").await;
    let r2 = TestSshServer::start_device("r2").await;
    let elsewhere = TestSshServer::start_device("elsewhere").await;
    let device = |server: &TestSshServer| {
        format!(
            "address: 127.0.0.1\nport: {}\nplatform: frr\ncredential_profile: lab\n",
            server.port()
        )
    };
    let mut lab = Lab::new(&[
        ("r1.yaml", device(&r1)),
        ("r2.yaml", device(&r2)),
        ("_snippets.yaml", "Show: show hostname\n".into()),
    ]);
    lab.password_profile("lab");
    let step = JobStep::Snippet {
        name: "Show".into(),
        answers: Default::default(),
        carry_on: false,
    };
    let target = JobTarget::Folder { path: "".into() };
    // Planned once: both kept where they are.
    let first = job::plan(&lab.workspace, &lab.profiles(), &target, &step).unwrap();
    assert_eq!(first.hosts.len(), 2);

    lab.rewrite("r1.yaml", &device(&elsewhere));
    let planned = job::plan(&lab.workspace, &lab.profiles(), &target, &step).unwrap();

    let ids: Vec<&str> = planned.hosts.iter().map(|h| h.id.as_str()).collect();
    assert_eq!(ids, ["r2.yaml"]);
    assert_eq!(planned.skipped.len(), 1);
    let skipped = &planned.skipped[0];
    assert!(matches!(skipped.reason, SkipReason::AddressChanged { .. }));
    assert!(
        skipped.message.contains(&format!(
            "r1 was 127.0.0.1 port {} and is now 127.0.0.1 port {}",
            r1.port(),
            elsewhere.port()
        )),
        "{}",
        skipped.message
    );
    assert!(
        skipped.message.contains("a job does not send"),
        "{}",
        skipped.message
    );
    assert_eq!(elsewhere.connections(), 0);
}

#[tokio::test]
async fn the_automatic_reconnect_stops_when_the_address_changed_while_it_waited() {
    let old = TestSshServer::start().await;
    let new = TestSshServer::start().await;
    let mut lab = Lab::new(&[("r1.yaml", host(old.port(), "credential_profile: lab\n"))]);
    lab.password_profile("lab");
    let manager = support::manager();
    let (id, mut events) = lab.open(&manager, "r1.yaml");
    connected(&mut events).await;
    exit(&manager, id, &mut events).await;
    let origin = manager.origin(id).unwrap().unwrap();

    // Nothing changed: it reconnects.
    assert!(matches!(
        Reconnection::work_out_automatically(&origin, Some(&lab.profiles())),
        Ok(Reconnection::Again(_))
    ));

    lab.rewrite("r1.yaml", &host(new.port(), "credential_profile: lab\n"));
    let refused = Reconnection::work_out_automatically(&origin, Some(&lab.profiles()))
        .err()
        .unwrap();
    assert!(matches!(refused, ReconnectRefused::AddressChanged { .. }));
    assert_eq!(
        refused.to_string(),
        format!(
            "r1 was 127.0.0.1 port {} and is now 127.0.0.1 port {}: it does not reconnect by itself to a new address",
            old.port(),
            new.port()
        )
    );
    assert!(refused.advice().unwrap().contains("Enter"));

    // By hand: the stored password waits for the yes.
    let by_hand = Reconnection::work_out(&origin, Some(&lab.profiles()))
        .err()
        .unwrap();
    let ReconnectRefused::AddressToConfirm(changes) = by_hand else {
        panic!("expected the address to be confirmed, got {by_hand:?}");
    };
    assert_eq!(changes.host, host_id("r1.yaml"));
    lab.profiles()
        .accept_address(&changes.host, &changes.changes)
        .unwrap();
    let Reconnection::Again(session) =
        Reconnection::work_out(&origin, Some(&lab.profiles())).unwrap()
    else {
        panic!("the workspace is open");
    };
    let mut events = manager
        .reconnect_host(id, session, SIZE, OpenOptions::default())
        .unwrap();
    connected(&mut events).await;
    assert_eq!(new.connections(), 1);
}

#[test]
fn the_automatic_reconnect_stops_for_a_moved_jump_host_whatever_the_login() {
    let mut lab = Lab::new(&[
        ("bastion.yaml", host(2201, "")),
        (
            "router.yaml",
            host(
                2202,
                "jump_host: bastion.yaml
",
            ),
        ),
    ]);
    let typed = HostWay::Ssh {
        typed: Some(TypedLogin {
            username: USERNAME.into(),
            password: PASSWORD.into(),
        }),
    };
    let origin = lab
        .profiles()
        .host_session(&host_id("router.yaml"), typed)
        .unwrap()
        .origin;

    // No profile anywhere, and still: the jump host moved.
    lab.rewrite("bastion.yaml", &host(2203, ""));
    let refused = Reconnection::work_out_automatically(&origin, Some(&lab.profiles()))
        .err()
        .unwrap();
    assert_eq!(
        refused.to_string(),
        "the jump host bastion was 127.0.0.1 port 2201 and is now 127.0.0.1 port 2203: it does not reconnect by itself to a new address"
    );
}

#[test]
fn a_workspace_id_seen_at_a_new_folder_asks_before_it_uses_the_stored_profiles() {
    let temp = TempDir::new().unwrap();
    let files = [(
        "r1.yaml",
        "address: 10.0.0.1\ncredential_profile: lab\n".to_string(),
    )];
    let first = temp.path().join("first");
    write_all(&first, &files);
    let mut original = Workspace::open(&first).unwrap();
    original.ensure_id().unwrap();
    // Another folder declaring the same identifier (a copy, or a workspace
    // from elsewhere).
    let second = temp.path().join("second");
    write_all(&second, &files);
    fs::copy(
        first.join("_workspace.yaml"),
        second.join("_workspace.yaml"),
    )
    .unwrap();
    let copy = Workspace::open(&second).unwrap();
    assert_eq!(copy.id(), original.id());

    let store = MemoryStore::new();
    store
        .put(
            &original.credential_scope(),
            &CredentialProfile {
                name: "lab".into(),
                username: USERNAME.into(),
                auth: ProfileAuth::Password {
                    password: PASSWORD.into(),
                },
                enable_secret: None,
            },
        )
        .unwrap();
    let data = TempDir::new().unwrap();
    let places = LoginPlaces::in_data_folder(data.path());

    // The first folder it is seen at is approved by itself.
    assert_eq!(
        places.note_folder(&original).unwrap(),
        FolderAccess::Approved
    );
    let access = places.note_folder(&copy).unwrap();
    let FolderAccess::Unapproved { id, approved } = &access else {
        panic!("expected the second folder to ask, got {access:?}");
    };
    assert_eq!(Some(id.as_str()), original.id());
    assert_eq!(approved.len(), 1);
    // Kept on this computer: another handle (another window) sees it.
    assert!(!LoginPlaces::in_data_folder(data.path())
        .folder_access(&copy)
        .approved());

    // Without a yes: as if no profile were stored.
    let r1 = host_id("r1.yaml");
    let profiles = Profiles::new(&store, &copy).with_places(places.clone());
    assert!(!profiles.folder_approved());
    assert_eq!(
        profiles.login(&r1).unwrap(),
        HostLogin::NotSetUp {
            profile: "lab".into()
        }
    );
    assert!(matches!(
        profiles.profile_target(&r1),
        Err(ProfileError::NotSetUp(_))
    ));
    assert!(matches!(
        profiles.host_profile(&r1),
        Err(ProfileError::NotSetUp(_))
    ));
    let draft = ProfileDraft {
        name: "lab".into(),
        username: "someone".into(),
        auth: AuthDraft::Password {
            password: Some("other".into()),
        },
        enable_secret: None,
    };
    assert!(matches!(
        profiles.save(Some("lab"), &draft),
        Err(ProfileError::FolderNotApproved(_))
    ));
    assert!(matches!(
        profiles.delete("lab"),
        Err(ProfileError::FolderNotApproved(_))
    ));
    // Its named secrets wait for the yes as well (#93).
    Secrets::new(&store, &original)
        .with_places(&places, &original)
        .add("token", "s3cret")
        .unwrap();
    let secrets = Secrets::new(&store, &copy).with_places(&places, &copy);
    assert!(matches!(
        secrets.get("token"),
        Err(SecretError::FolderNotApproved(_))
    ));
    assert!(matches!(
        secrets.add("other", "x"),
        Err(SecretError::FolderNotApproved(_))
    ));
    assert!(matches!(
        secrets.replace("token", "x"),
        Err(SecretError::FolderNotApproved(_))
    ));
    assert!(matches!(
        secrets.delete("token"),
        Err(SecretError::FolderNotApproved(_))
    ));
    // The first folder goes on as before.
    let at_first = Profiles::new(&store, &original).with_places(places.clone());
    assert!(matches!(
        at_first.login(&r1).unwrap(),
        HostLogin::Profile { .. }
    ));

    places.approve_folder(&copy).unwrap();
    assert_eq!(places.note_folder(&copy).unwrap(), FolderAccess::Approved);
    assert_eq!(
        Secrets::new(&store, &copy)
            .with_places(&places, &copy)
            .get("token")
            .unwrap()
            .unwrap()
            .expose(),
        "s3cret"
    );
    let profiles = Profiles::new(&store, &copy).with_places(places);
    assert!(matches!(
        profiles.login(&r1).unwrap(),
        HostLogin::Profile { .. }
    ));
}

#[test]
fn the_places_are_kept_in_the_data_folder_and_an_unreadable_file_is_left_alone() {
    let data = TempDir::new().unwrap();
    let places = LoginPlaces::in_data_folder(data.path());
    let r1 = host_id("r1.yaml");
    places
        .remember("workspace", &r1, &LoginPlace::new("10.0.0.1", 22))
        .unwrap();
    assert_eq!(
        LoginPlaces::in_data_folder(data.path()).last("workspace", &r1),
        Some(LoginPlace::new("10.0.0.1", 22))
    );
    // Another workspace's host of the same id is another host.
    assert_eq!(places.last("other", &r1), None);

    let file = data
        .path()
        .join(enodix_core::credentials::LOGIN_PLACES_FILE);
    fs::write(&file, "not json").unwrap();
    assert_eq!(places.last("workspace", &r1), None);
    assert!(places
        .remember("workspace", &r1, &LoginPlace::new("10.0.0.2", 22))
        .is_err());
    assert_eq!(fs::read_to_string(&file).unwrap(), "not json");
}

#[test]
fn without_places_nothing_is_checked() {
    let temp = TempDir::new().unwrap();
    let root = temp.path().join("lab");
    write_all(
        &root,
        &[(
            "r1.yaml",
            "address: 10.0.0.1\ncredential_profile: lab\n".into(),
        )],
    );
    let workspace = Workspace::open(&root).unwrap();
    let store = MemoryStore::new();
    store
        .put(
            &workspace.credential_scope(),
            &CredentialProfile {
                name: "lab".into(),
                username: USERNAME.into(),
                auth: ProfileAuth::Password {
                    password: PASSWORD.into(),
                },
                enable_secret: None,
            },
        )
        .unwrap();
    let profiles = Profiles::new(&store, &workspace);
    assert!(profiles.folder_approved());
    assert!(profiles
        .address_changes(&host_id("r1.yaml"))
        .unwrap()
        .is_empty());
}

#[test]
fn a_yes_keeps_only_the_address_that_was_shown() {
    let mut lab = Lab::new(&[("r1.yaml", host(2201, "credential_profile: lab\n"))]);
    lab.password_profile("lab");
    let r1 = host_id("r1.yaml");
    let scope = lab.workspace.credential_scope();
    lab.profiles().profile_target(&r1).unwrap();
    lab.rewrite("r1.yaml", &host(2202, "credential_profile: lab\n"));
    let shown = lab.profiles().address_changes(&r1).unwrap();
    assert_eq!(shown[0].now, LoginPlace::new("127.0.0.1", 2202));

    // A reload between the question and the yes moves r1 again: the yes
    // was not given for where it is now.
    lab.rewrite("r1.yaml", &host(2203, "credential_profile: lab\n"));
    let refused = said(lab.profiles().accept_address(&r1, &shown).unwrap_err());
    assert!(
        refused.starts_with("r1 was 127.0.0.1 port 2201 and is now 127.0.0.1 port 2203"),
        "{refused}"
    );
    assert_eq!(
        lab.places.last(&scope, &r1),
        Some(LoginPlace::new("127.0.0.1", 2201))
    );
    // No change shown is no yes either.
    assert!(lab.profiles().accept_address(&r1, &[]).is_err());
    assert!(lab.profiles().profile_target(&r1).is_err());

    // The yes to what is shown now counts.
    lab.accept(&r1);
    assert_eq!(
        lab.places.last(&scope, &r1),
        Some(LoginPlace::new("127.0.0.1", 2203))
    );
    assert!(lab.profiles().profile_target(&r1).is_ok());
}

/// The port a reconnect goes to, and whether it logs in with the typed
/// password.
fn typed_port(session: &HostSession) -> (u16, bool) {
    match &session.target {
        SessionTarget::Ssh(target) => (
            target.port,
            matches!(&target.auth, SshAuth::Password(password) if password == PASSWORD),
        ),
        other => panic!("expected SSH, got {other:?}"),
    }
}

#[test]
fn a_reconnect_by_hand_asks_before_a_typed_password_goes_to_a_new_address() {
    let mut lab = Lab::new(&[("r1.yaml", host(2201, ""))]);
    let r1 = host_id("r1.yaml");
    let typed = HostWay::Ssh {
        typed: Some(TypedLogin {
            username: USERNAME.into(),
            password: PASSWORD.into(),
        }),
    };
    let origin = lab.profiles().host_session(&r1, typed).unwrap().origin;

    // Where it was: it goes on with the typed login.
    let Reconnection::Again(session) =
        Reconnection::work_out(&origin, Some(&lab.profiles())).unwrap()
    else {
        panic!("the workspace is open");
    };
    assert_eq!(typed_port(&session), (2201, true));

    lab.rewrite("r1.yaml", &host(2202, ""));
    let refused = Reconnection::work_out(&origin, Some(&lab.profiles()))
        .err()
        .unwrap();
    let ReconnectRefused::AddressToConfirm(changes) = refused else {
        panic!("expected the address to be confirmed, got {refused:?}");
    };
    assert_eq!(changes.host, r1);
    assert_eq!(
        changes.changes[0].to_string(),
        "r1 was 127.0.0.1 port 2201 and is now 127.0.0.1 port 2202"
    );

    // Confirmed: the kept login goes there.
    let Reconnection::Again(session) =
        Reconnection::work_out_confirmed(&origin, Some(&lab.profiles()), &changes.changes).unwrap()
    else {
        panic!("the workspace is open");
    };
    assert_eq!(typed_port(&session), (2202, true));

    // A yes to another place is no yes for this one.
    lab.rewrite("r1.yaml", &host(2203, ""));
    assert!(matches!(
        Reconnection::work_out_confirmed(&origin, Some(&lab.profiles()), &changes.changes),
        Err(ReconnectRefused::AddressToConfirm(_))
    ));
}

#[test]
fn a_host_only_scripts_reach_is_guarded_too() {
    let mut lab = Lab::new(&[("r1.yaml", host(2201, "credential_profile: lab\n"))]);
    lab.password_profile("lab");
    let r1 = host_id("r1.yaml");
    // The first handing out (the headless binary's `credentials`) keeps
    // the place.
    lab.profiles().host_profile(&r1).unwrap();
    assert_eq!(
        lab.places.last(&lab.workspace.credential_scope(), &r1),
        Some(LoginPlace::new("127.0.0.1", 2201))
    );
    lab.rewrite("r1.yaml", &host(2202, "credential_profile: lab\n"));
    let refused = said(lab.profiles().host_profile(&r1).unwrap_err());
    assert!(
        refused.starts_with("r1 was 127.0.0.1 port 2201 and is now 127.0.0.1 port 2202"),
        "{refused}"
    );
}

#[test]
fn an_unreadable_places_file_approves_no_folder() {
    let temp = TempDir::new().unwrap();
    let root = temp.path().join("lab");
    write_all(&root, &[("r1.yaml", "address: 10.0.0.1\n".to_string())]);
    let mut workspace = Workspace::open(&root).unwrap();
    workspace.ensure_id().unwrap();
    let data = TempDir::new().unwrap();
    let file = data
        .path()
        .join(enodix_core::credentials::LOGIN_PLACES_FILE);
    fs::write(&file, "not json").unwrap();
    let places = LoginPlaces::in_data_folder(data.path());

    let unapproved = FolderAccess::Unapproved {
        id: workspace.id().unwrap().to_owned(),
        approved: Vec::new(),
    };
    assert_eq!(places.folder_access(&workspace), unapproved);
    assert_eq!(places.note_folder(&workspace).unwrap(), unapproved);
    // The yes cannot be kept, and the file is left as it was.
    assert!(places.approve_folder(&workspace).is_err());
    assert_eq!(fs::read_to_string(&file).unwrap(), "not json");
    let store = MemoryStore::new();
    assert!(!Profiles::new(&store, &workspace)
        .with_places(places)
        .folder_approved());
}

#[tokio::test]
async fn a_file_connection_s_host_key_card_says_the_host_moved_too() {
    let old = TestSshServer::start().await;
    let new = TestSshServer::start().await;
    let mut lab = Lab::new(&[("r1.yaml", host(old.port(), "credential_profile: lab\n"))]);
    let key = lab._temp.path().join("id_ed25519");
    new.write_client_key(&key, None);
    lab.put(
        "lab",
        ProfileAuth::PrivateKey {
            key_file: key,
            passphrase: None,
        },
        None,
    );
    let r1 = host_id("r1.yaml");
    lab.profiles().profile_target(&r1).unwrap();
    lab.rewrite("r1.yaml", &host(new.port(), "credential_profile: lab\n"));

    // As the Files tab does: the changes before the target.
    let moves = lab.profiles().address_changes(&r1).unwrap();
    let target = lab.profiles().profile_target(&r1).unwrap();
    let data = TempDir::new().unwrap();
    let mut opening =
        FileConnection::open_moved(target, KnownHosts::in_data_folder(data.path()), moves);
    let question = match opening.next().await {
        Some(OpeningEvent::HostKey(question)) => question,
        other => panic!("expected the host-key question, got {other:?}"),
    };
    assert_eq!(
        question.moved.as_deref(),
        Some(
            format!(
                "r1 was 127.0.0.1 port {} and is now 127.0.0.1 port {}",
                old.port(),
                new.port()
            )
            .as_str()
        )
    );
    opening.decide_host_key(HostKeyDecision::Cancel);
}

#[test]
fn a_yes_goes_through_when_a_key_jump_host_moved_too() {
    let mut lab = Lab::new(&[
        ("bastion.yaml", host(2201, "credential_profile: hop\n")),
        (
            "router.yaml",
            host(2202, "credential_profile: lab\njump_host: bastion.yaml\n"),
        ),
    ]);
    lab.put(
        "hop",
        ProfileAuth::PrivateKey {
            key_file: lab._temp.path().join("id_ed25519"),
            passphrase: None,
        },
        None,
    );
    lab.password_profile("lab");
    let router = host_id("router.yaml");
    lab.profiles().profile_target(&router).unwrap();
    lab.rewrite("bastion.yaml", &host(2203, "credential_profile: hop\n"));
    lab.rewrite(
        "router.yaml",
        &host(2204, "credential_profile: lab\njump_host: bastion.yaml\n"),
    );

    // The card shows the password's move only; the key's is not asked.
    let HostLogin::Moved(shown) = lab.profiles().login(&router).unwrap() else {
        panic!("expected the router's move to be asked");
    };
    assert_eq!(shown.changes.len(), 1);
    assert_eq!(shown.changes[0].host, router);
    // That yes is enough.
    lab.profiles()
        .accept_address(&router, &shown.changes)
        .unwrap();
    let target = lab.profiles().profile_target(&router).unwrap();
    assert_eq!(target.port, 2204);
    assert_eq!(target.jump_hosts[0].port, 2203);
}

#[test]
fn a_typed_reconnect_asks_once_for_the_host_and_a_moved_password_jump_host() {
    let mut lab = Lab::new(&[
        ("bastion.yaml", host(2201, "credential_profile: hop\n")),
        ("router.yaml", host(2202, "jump_host: bastion.yaml\n")),
    ]);
    lab.password_profile("hop");
    let router = host_id("router.yaml");
    let typed = HostWay::Ssh {
        typed: Some(TypedLogin {
            username: USERNAME.into(),
            password: PASSWORD.into(),
        }),
    };
    let origin = lab.profiles().host_session(&router, typed).unwrap().origin;
    lab.rewrite("bastion.yaml", &host(2203, "credential_profile: hop\n"));
    lab.rewrite("router.yaml", &host(2204, "jump_host: bastion.yaml\n"));

    let refused = Reconnection::work_out(&origin, Some(&lab.profiles()))
        .err()
        .unwrap();
    let ReconnectRefused::AddressToConfirm(changes) = refused else {
        panic!("expected the addresses to be confirmed, got {refused:?}");
    };
    let said: Vec<String> = changes.changes.iter().map(ToString::to_string).collect();
    assert_eq!(
        said,
        [
            "router was 127.0.0.1 port 2202 and is now 127.0.0.1 port 2204",
            "the jump host bastion was 127.0.0.1 port 2201 and is now 127.0.0.1 port 2203",
        ]
    );
    // One yes, and the reconnect goes on.
    lab.profiles()
        .accept_address(&changes.host, &changes.changes)
        .unwrap();
    let Reconnection::Again(session) =
        Reconnection::work_out_confirmed(&origin, Some(&lab.profiles()), &changes.changes).unwrap()
    else {
        panic!("the workspace is open");
    };
    let SessionTarget::Ssh(target) = &session.target else {
        panic!("expected SSH");
    };
    assert_eq!(target.port, 2204);
    assert_eq!(target.jump_hosts[0].port, 2203);
}
