//! A stored login follows the address the workspace gives its host (#93):
//! where each host's profile last logged in is kept on this computer, a
//! stored password waits for the user's yes before it goes to another
//! address (a jump host's too), a key or agent login goes on and the
//! host-key card says the host moved, a job skips such a host, the
//! automatic reconnect stops when the address changed while it waited, and
//! a workspace identifier seen at a new folder may use the stored profiles
//! only after the user's yes. Since #343 a stored login is bound to its
//! profile and way too, and a host file this computer has not seen waits
//! for a yes like a moved one.

mod support;

use std::fs;
use std::path::Path;

use enodix_core::credentials::{
    AddressChanges, AuthDraft, CredentialProfile, CredentialStore, FolderAccess, HostLogin,
    LoginPlace, LoginPlaces, LoginWay, MemoryStore, ProfileAuth, ProfileDraft, ProfileError,
    Profiles, SecretError, Secrets,
};
use enodix_core::files::{FileConnection, OpeningEvent};
use enodix_core::job::{self, JobStep, JobTarget, SkipReason};
use enodix_core::known_hosts::KnownHosts;
use enodix_core::session::{
    CloseReason, HostKeyDecision, HostOrigin, HostSession, HostWay, OpenError, OpenOptions,
    ReconnectRefused, Reconnection, SessionEvents, SessionId, SessionManager, SessionState,
    SessionTarget, SshAuth, TerminalSize, TypedLogin,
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
fn a_typed_password_asks_about_a_new_address_after_a_rename_too() {
    let mut lab = Lab::new(&[("r1.yaml", host(2201, ""))]);
    let typed = HostWay::Ssh {
        typed: Some(TypedLogin {
            username: USERNAME.into(),
            password: PASSWORD.into(),
        }),
    };
    let session = lab
        .profiles()
        .host_session(&host_id("r1.yaml"), typed)
        .unwrap();
    let runtime = tokio::runtime::Runtime::new().unwrap();
    let _runtime = runtime.enter();
    let manager = support::manager();
    let (id, _events) = manager.open_host(session, SIZE, OpenOptions::default());

    let moved = lab
        .workspace
        .rename_host(&host_id("r1.yaml"), "core1")
        .unwrap();
    assert_eq!(manager.move_hosts(lab.workspace.root(), &moved.hosts), 1);
    lab.rewrite("core1.yaml", &host(2202, ""));

    let origin = manager.origin(id).unwrap().unwrap();
    assert!(matches!(
        Reconnection::work_out(&origin, Some(&lab.profiles())),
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

/// The certificate card says what `address_moves` holds: a telnet login is
/// compared as one, and turning TLS on is no move. A raw TCP port gets no
/// stored login, so nothing of its own is compared.
#[test]
fn a_telnet_host_that_stays_a_telnet_host_has_not_moved() {
    let text = |tls: bool| {
        format!("address: 127.0.0.1\nport: 2323\nprotocol: telnet\nanswer_login: true\ntelnet_tls: {tls}\ncredential_profile: lab\n")
    };
    let mut lab = Lab::new(&[("r1.yaml", text(false))]);
    lab.password_profile("lab");
    let r1 = host_id("r1.yaml");
    // Noted as it is now: nothing is asked about it.
    assert!(lab.profiles().logins_waiting().unwrap().is_empty());
    lab.rewrite("r1.yaml", &text(true));
    for way in [HostWay::Telnet, HostWay::Raw] {
        let session = lab.profiles().host_session(&r1, way).unwrap();
        let moves: Vec<String> = session
            .origin
            .address_moves()
            .iter()
            .map(ToString::to_string)
            .collect();
        assert_eq!(moves, [""; 0]);
    }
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
    // The key's is still said, on its host-key card.
    assert_eq!(waiting(&lab, &router), ["bastion"]);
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

/// A lab whose router (with the password profile `lab`) is behind the jump
/// host bastion (password profile `hop`), both logged in to at 2202 and
/// 2201, and what a typed login to the router was opened with.
fn typed_beside_a_profile() -> (Lab, HostId, HostOrigin) {
    let lab = Lab::new(&[
        ("bastion.yaml", host(2201, "credential_profile: hop\n")),
        ("router.yaml", host(2202, BEHIND)),
    ]);
    lab.password_profile("hop");
    lab.password_profile("lab");
    let router = host_id("router.yaml");
    lab.profiles().profile_target(&router).unwrap();
    let typed = HostWay::Ssh {
        typed: Some(TypedLogin {
            username: USERNAME.into(),
            password: PASSWORD.into(),
        }),
    };
    let origin = lab.profiles().host_session(&router, typed).unwrap().origin;
    (lab, router, origin)
}

const BEHIND: &str = "credential_profile: lab\njump_host: bastion.yaml\n";

/// What reconnecting with a typed login asks to be confirmed.
fn to_confirm(lab: &Lab, origin: &HostOrigin) -> AddressChanges {
    match Reconnection::work_out(origin, Some(&lab.profiles())) {
        Err(ReconnectRefused::AddressToConfirm(changes)) => changes,
        other => panic!("expected the addresses to be confirmed, got {other:?}"),
    }
}

/// The names of the logins on the way to `id` whose place is not kept.
fn waiting(lab: &Lab, id: &HostId) -> Vec<String> {
    let changes = lab.profiles().address_changes(id).unwrap();
    changes.into_iter().map(|change| change.name).collect()
}

/// The card of a typed login names no profile: a yes to it goes through on
/// a host that has one too, and is no yes for that one.
#[test]
fn a_yes_for_a_typed_login_goes_through_beside_a_profile_and_not_for_it() {
    let (mut lab, router, origin) = typed_beside_a_profile();
    lab.rewrite("bastion.yaml", &host(2203, "credential_profile: hop\n"));
    lab.rewrite("router.yaml", &host(2204, BEHIND));
    let shown = to_confirm(&lab, &origin);
    let profiles: Vec<&str> = shown.changes.iter().map(|c| c.profile.as_str()).collect();
    assert_eq!(profiles, ["", "hop"]);

    lab.profiles()
        .accept_address(&shown.host, &shown.changes)
        .unwrap();
    let Ok(Reconnection::Again(session)) =
        Reconnection::work_out_confirmed(&origin, Some(&lab.profiles()), &shown.changes)
    else {
        panic!("the yes was given");
    };
    assert_eq!(typed_port(&session), (2204, true));
    // The jump host's was shown and is kept; the profile's own was not.
    assert_eq!(waiting(&lab, &router), ["router"]);
    said(lab.profiles().profile_target(&router).unwrap_err());
}

/// The jump host moved again between the card and the yes: refused, and
/// neither place is kept.
#[test]
fn a_yes_for_a_typed_login_keeps_no_jump_host_that_was_not_shown() {
    let (mut lab, router, origin) = typed_beside_a_profile();
    lab.rewrite("router.yaml", &host(2204, BEHIND));
    let only_the_host = to_confirm(&lab, &origin);
    lab.rewrite("bastion.yaml", &host(2203, "credential_profile: hop\n"));
    let both = to_confirm(&lab, &origin);
    lab.rewrite("bastion.yaml", &host(2205, "credential_profile: hop\n"));
    for shown in [only_the_host, both] {
        let refused = lab
            .profiles()
            .accept_address(&router, &shown.changes)
            .unwrap_err();
        assert!(said(refused).contains("the jump host bastion"));
    }
    assert_eq!(waiting(&lab, &router), ["router", "bastion"]);
}

/// The host is where the login was typed, but its profile never logged in
/// there: only the jump host is asked about, and the yes goes through.
#[test]
fn a_yes_for_a_jump_host_alone_goes_through_while_the_hosts_profile_waits() {
    let (mut lab, router, _) = typed_beside_a_profile();
    lab.rewrite("router.yaml", &host(2204, BEHIND));
    let typed = HostWay::Ssh {
        typed: Some(TypedLogin {
            username: USERNAME.into(),
            password: PASSWORD.into(),
        }),
    };
    let origin = lab.profiles().host_session(&router, typed).unwrap().origin;
    lab.rewrite("bastion.yaml", &host(2203, "credential_profile: hop\n"));
    let shown = to_confirm(&lab, &origin);
    assert_eq!(shown.changes.len(), 1);
    assert_eq!(shown.changes[0].name, "bastion");

    lab.profiles()
        .accept_address(&router, &shown.changes)
        .unwrap();
    assert!(matches!(
        Reconnection::work_out(&origin, Some(&lab.profiles())),
        Ok(Reconnection::Again(_))
    ));
    assert_eq!(waiting(&lab, &router), ["router"]);
}

/// #343, case 1: another profile on the same host at the same address is
/// no longer the same login: the new profile's password waits for a yes,
/// which names both profiles.
#[tokio::test]
async fn another_profile_on_the_same_host_waits_for_a_yes() {
    let device = TestSshServer::start().await;
    let mut lab = Lab::new(&[("r1.yaml", host(device.port(), "credential_profile: lab\n"))]);
    lab.password_profile("lab");
    lab.password_profile("prod");
    let r1 = host_id("r1.yaml");
    lab.profiles().profile_target(&r1).unwrap();

    lab.rewrite(
        "r1.yaml",
        &host(device.port(), "credential_profile: prod\n"),
    );
    let expected = format!(
        "r1 at 127.0.0.1 port {} logged in with the profile lab and would now be sent the login of the profile prod",
        device.port()
    );
    let changes = match lab.profiles().login(&r1).unwrap() {
        HostLogin::Moved(changes) => changes,
        other => panic!("expected the new profile to be said, got {other:?}"),
    };
    assert_eq!(changes.changes.len(), 1);
    assert_eq!(changes.changes[0].to_string(), expected);
    assert!(changes.changes[0].profile_changed);
    assert_eq!(changes.changes[0].was_profile.as_deref(), Some("lab"));
    assert!(said(lab.profiles().profile_target(&r1).unwrap_err()).starts_with(&expected));
    assert!(lab.profiles().host_profile(&r1).is_err());
    let manager = support::manager();
    assert!(lab.profiles().host_session(&r1, PROFILE).is_err());
    assert_eq!(device.connections(), 0);

    // The name in another case is the same profile: nothing to ask.
    lab.rewrite("r1.yaml", &host(device.port(), "credential_profile: LAB\n"));
    assert!(matches!(
        lab.profiles().login(&r1).unwrap(),
        HostLogin::Profile { .. }
    ));

    lab.rewrite(
        "r1.yaml",
        &host(device.port(), "credential_profile: prod\n"),
    );
    lab.accept(&r1);
    let (_id, mut events) = lab.open(&manager, "r1.yaml");
    connected(&mut events).await;
    assert_eq!(device.connections(), 1);
    // And going back to lab asks again.
    lab.rewrite("r1.yaml", &host(device.port(), "credential_profile: lab\n"));
    assert!(matches!(
        lab.profiles().login(&r1).unwrap(),
        HostLogin::Moved(_)
    ));
}

/// #343, case 2: a host file this computer has not seen (a pulled
/// `evil.yaml`, or `r1.yaml` renamed outside the app) does not get a stored
/// password silently: a connection asks, a job leaves it out with the
/// reason, the workspace lists it among the logins waiting, and the user's
/// yes there sends it.
#[tokio::test]
async fn a_host_file_never_seen_before_waits_for_a_yes() {
    let r1 = TestSshServer::start_device("r1").await;
    let evil = TestSshServer::start_device("evil").await;
    let device = |server: &TestSshServer, profile: &str| {
        format!(
            "address: 127.0.0.1\nport: {}\nplatform: frr\ncredential_profile: {profile}\n",
            server.port()
        )
    };
    let mut lab = Lab::new(&[
        ("r1.yaml", device(&r1, "lab")),
        ("_snippets.yaml", "Show: show hostname\n".into()),
    ]);
    lab.password_profile("lab");
    lab.password_profile("prod");
    // The workspace as first seen here is taken as it is.
    assert!(lab.profiles().logins_waiting().unwrap().is_empty());
    // r1's login is kept where it went.
    lab.profiles().profile_target(&host_id("r1.yaml")).unwrap();

    lab.rewrite("evil.yaml", &device(&evil, "prod"));
    let id = host_id("evil.yaml");
    let expected = format!(
        "evil at 127.0.0.1 port {} is new on this computer: the login of the profile prod has not gone to it from here before",
        evil.port()
    );
    let changes = match lab.profiles().login(&id).unwrap() {
        HostLogin::Moved(changes) => changes,
        other => panic!("expected the new host to be asked about, got {other:?}"),
    };
    assert_eq!(changes.changes[0].to_string(), expected);
    assert_eq!(changes.changes[0].was, None);
    assert!(said(lab.profiles().host_profile(&id).unwrap_err()).starts_with(&expected));

    // A job leaves it out, with the reason.
    let step = JobStep::Snippet {
        name: "Show".into(),
        answers: Default::default(),
        carry_on: false,
    };
    let target = JobTarget::Folder { path: "".into() };
    let planned = job::plan(&lab.workspace, &lab.profiles(), &target, &step).unwrap();
    let ids: Vec<&str> = planned.hosts.iter().map(|h| h.id.as_str()).collect();
    assert_eq!(ids, ["r1.yaml"]);
    assert!(matches!(
        planned.skipped[0].reason,
        SkipReason::AddressChanged { .. }
    ));
    assert!(
        planned.skipped[0].message.contains(&expected),
        "{}",
        planned.skipped[0].message
    );
    assert_eq!(evil.connections(), 0);

    // r1 renamed outside the app: a new host to this computer too.
    fs::rename(
        lab.workspace.root().join("r1.yaml"),
        lab.workspace.root().join("r01.yaml"),
    )
    .unwrap();
    assert!(lab.workspace.refresh().unwrap());
    let waiting = lab.profiles().logins_waiting().unwrap();
    let mut named: Vec<&str> = waiting.iter().map(|change| change.name.as_str()).collect();
    named.sort_unstable();
    assert_eq!(named, ["evil", "r01"]);

    // One yes for what was shown: both go on, and nothing waits.
    let shown: Vec<_> = waiting
        .iter()
        .filter(|change| change.name == "evil")
        .cloned()
        .collect();
    let left = lab.profiles().accept_logins(&shown).unwrap();
    assert_eq!(left.len(), 1);
    assert_eq!(left[0].name, "r01");
    assert!(lab.profiles().accept_logins(&left).unwrap().is_empty());
    assert!(lab.profiles().logins_waiting().unwrap().is_empty());
    let manager = support::manager();
    let (_id, mut events) = lab.open(&manager, "evil.yaml");
    assert_eq!(next_state(&mut events).await, SessionState::Connecting);
    assert_eq!(next_state(&mut events).await, SessionState::Connected);
    assert_eq!(evil.connections(), 1);
}

/// A yes given to the waiting logins keeps only what was shown: a host
/// moved again (or given another profile) between the list and the click
/// still waits.
#[test]
fn a_yes_to_the_waiting_logins_keeps_only_what_was_shown() {
    let mut lab = Lab::new(&[("r1.yaml", host(2201, "credential_profile: lab\n"))]);
    lab.password_profile("lab");
    lab.password_profile("prod");
    lab.profiles().logins_waiting().unwrap();
    lab.rewrite("r9.yaml", &host(2209, "credential_profile: lab\n"));
    let shown = lab.profiles().logins_waiting().unwrap();
    assert_eq!(shown.len(), 1);
    lab.rewrite("r9.yaml", &host(2209, "credential_profile: prod\n"));
    let left = lab.profiles().accept_logins(&shown).unwrap();
    assert_eq!(left.len(), 1);
    assert_eq!(left[0].profile, "prod");
    assert!(matches!(
        lab.profiles().login(&host_id("r9.yaml")).unwrap(),
        HostLogin::Moved(_)
    ));
}

/// One proxy login used at two proxies is two waiting logins kept in one
/// place: once the yes to the first is kept, the second is compared with it,
/// in the same call.
#[test]
fn a_yes_counts_for_the_next_login_kept_in_the_same_place() {
    let through = |proxy: &str| format!("address: 10.0.0.1\nproxy: {proxy}\nproxy_login: squid\n");
    let (first, second) = ("socks5://192.0.2.10:1080", "socks5://192.0.2.20:1080");
    let lab = Lab::new(&[("r1.yaml", through(first)), ("r2.yaml", through(second))]);
    let scope = lab.workspace.credential_scope();
    lab.places.mark_proxy_login(&scope, "squid", true).unwrap();
    let kept = || {
        lab.places
            .last_by(&scope, &host_id("squid"), LoginWay::Proxy)
            .map(|place| place.address)
    };

    let waiting = lab.profiles().logins_waiting().unwrap();
    let now: Vec<&str> = waiting.iter().map(|one| one.now.address.as_str()).collect();
    assert_eq!(now, [first, second]);
    assert!(waiting.iter().all(|one| one.was.is_none()), "{waiting:?}");

    // A yes to the first alone: what is left says where it last went.
    let left = lab.profiles().accept_logins(&waiting[..1]).unwrap();
    assert_eq!(left.len(), 1, "{left:?}");
    assert_eq!(left[0].now.address, second);
    let was = left[0].was.as_ref().map(|place| place.address.as_str());
    assert_eq!(was, Some(first));
    assert_eq!(kept().as_deref(), Some(first));

    // A yes to both: the first goes there already, the second is kept last.
    assert!(lab.profiles().accept_logins(&waiting).unwrap().is_empty());
    assert_eq!(kept().as_deref(), Some(second));
}

/// Hosts the app itself adds (a new host, an import) are seen as they are:
/// their first login is kept without asking, unless the file was edited
/// outside the app meanwhile. A host renamed in the app keeps where its
/// login went (#343), so its next login asks nothing either.
#[test]
fn hosts_the_app_adds_or_renames_are_seen() {
    let mut lab = Lab::new(&[("r1.yaml", host(2201, "credential_profile: lab\n"))]);
    lab.password_profile("lab");
    lab.profiles().profile_target(&host_id("r1.yaml")).unwrap();

    let created = lab.workspace.create_host("", "r2", "127.0.0.1").unwrap();
    lab.rewrite("r2.yaml", &host(2202, "credential_profile: lab\n"));
    lab.places
        .see_hosts(&lab.workspace, std::slice::from_ref(&created))
        .unwrap();
    // Edited outside the app before its first login: it asks.
    let third = lab.workspace.create_host("", "r4", "127.0.0.1").unwrap();
    lab.places
        .see_hosts(&lab.workspace, std::slice::from_ref(&third))
        .unwrap();
    lab.rewrite("r4.yaml", &host(2204, "credential_profile: lab\n"));
    assert!(matches!(
        lab.profiles().login(&third).unwrap(),
        HostLogin::Moved(_)
    ));
    assert!(matches!(
        lab.profiles().login(&created).unwrap(),
        HostLogin::Profile { .. }
    ));

    let moved = lab
        .workspace
        .rename_host(&host_id("r1.yaml"), "core-1")
        .unwrap();
    let moves: Vec<(HostId, HostId)> = moved
        .hosts
        .iter()
        .map(|host| (host.from.clone(), host.to.clone()))
        .collect();
    lab.places.carry_hosts(&lab.workspace, &moves).unwrap();
    assert!(matches!(
        lab.profiles().login(&moved.to).unwrap(),
        HostLogin::Profile { .. }
    ));
    // Not carried, the same rename would have asked.
    let mut fresh = Lab::new(&[("r1.yaml", host(2201, "credential_profile: lab\n"))]);
    fresh.password_profile("lab");
    fresh
        .profiles()
        .profile_target(&host_id("r1.yaml"))
        .unwrap();
    fresh
        .workspace
        .rename_host(&host_id("r1.yaml"), "core-1")
        .unwrap();
    assert!(fresh.workspace.refresh().is_ok());
    assert!(matches!(
        fresh.profiles().login(&host_id("core-1.yaml")).unwrap(),
        HostLogin::Moved(_)
    ));
}

/// Places kept before #343 did not record the profile: the next login
/// with a stored password asks once, saying so, rather than take the
/// profile the workspace names now on trust.
#[test]
fn a_place_kept_before_profiles_were_recorded_asks_once() {
    let lab = Lab::new(&[
        ("r1.yaml", host(2201, "credential_profile: lab\n")),
        ("r2.yaml", host(2202, "credential_profile: lab\n")),
    ]);
    lab.password_profile("lab");
    let data = lab._temp.path().join("data");
    fs::create_dir_all(&data).unwrap();
    let scope = lab.workspace.credential_scope();
    fs::write(
        data.join(enodix_core::credentials::LOGIN_PLACES_FILE),
        format!(
            r#"{{"hosts":[{{"workspace":{scope:?},"host":"r1.yaml","address":"127.0.0.1","port":2201}}],"folders":[]}}"#
        ),
    )
    .unwrap();
    let places = LoginPlaces::in_data_folder(&data);
    let profiles = || Profiles::new(&lab.store, &lab.workspace).with_places(places.clone());
    let r1 = host_id("r1.yaml");
    let changes = match profiles().login(&r1).unwrap() {
        HostLogin::Moved(changes) => changes.changes,
        other => panic!("expected the unrecorded profile to be asked about, got {other:?}"),
    };
    assert_eq!(
        changes[0].to_string(),
        "r1 at 127.0.0.1 port 2201 would now be sent the login of the profile lab, and the profile it logged in with before was not recorded on this computer"
    );
    // Only the place kept before: a host never logged in to is taken as it
    // is on the first open after the upgrade, and logs in without a word.
    assert_eq!(profiles().logins_waiting().unwrap(), changes);
    assert!(matches!(
        profiles().login(&host_id("r2.yaml")).unwrap(),
        HostLogin::Profile { .. }
    ));
    profiles().accept_address(&r1, &changes).unwrap();
    assert!(matches!(
        profiles().login(&r1).unwrap(),
        HostLogin::Profile { .. }
    ));
    let text = fs::read_to_string(data.join(enodix_core::credentials::LOGIN_PLACES_FILE)).unwrap();
    assert!(text.contains("\"profile\": \"lab\""), "{text}");
}

/// A workspace first opened here is taken as it is (#343), host by host:
/// where each one's login would go, the way and the profile it names. A
/// host never logged in to and then edited outside the app (another
/// address, another profile, TLS turned off) waits for a yes like a host
/// whose login went somewhere else; one removed and added again outside the
/// app is new. The first use of a profile for a host at an address asks.
#[test]
fn a_host_first_seen_then_edited_outside_waits_before_its_first_login() {
    let mut lab = Lab::new(&[
        ("r1.yaml", host(2201, "credential_profile: lab\n")),
        ("r2.yaml", host(2202, "credential_profile: lab\n")),
        ("r3.yaml", host(2203, "")),
        (
            "t1.yaml",
            host(
                2992,
                "protocol: telnet\ntelnet_tls: true\nanswer_login: true\ncredential_profile: lab\n",
            ),
        ),
    ]);
    lab.password_profile("lab");
    lab.password_profile("prod");
    // The first sight: r1 logs in without a word.
    assert!(matches!(
        lab.profiles().login(&host_id("r1.yaml")).unwrap(),
        HostLogin::Profile { .. }
    ));
    assert_eq!(lab.profiles().logins_waiting().unwrap(), Vec::new());

    // A pull points r2, never logged in to, elsewhere with another profile.
    lab.rewrite(
        "r2.yaml",
        "address: 203.0.113.9\nport: 2202\ncredential_profile: prod\n",
    );
    let changes = match lab.profiles().login(&host_id("r2.yaml")).unwrap() {
        HostLogin::Moved(changes) => changes.changes,
        other => panic!("expected r2 to wait, got {other:?}"),
    };
    assert_eq!(changes.len(), 1);
    assert!(changes[0].was_sighted && changes[0].profile_changed);
    assert_eq!(
        changes[0].to_string(),
        "r2 was 127.0.0.1 port 2202 when this computer first saw it and is now 203.0.113.9 port 2202; it named the profile lab then and would now be sent the login of the profile prod"
    );
    // Neither a job nor the headless binary gets it meanwhile.
    assert!(matches!(
        lab.profiles().profile_target(&host_id("r2.yaml")),
        Err(ProfileError::AddressChanged(_))
    ));

    // r3 named no profile; a pull gives it one.
    lab.rewrite("r3.yaml", &host(2203, "credential_profile: prod\n"));
    let changes = match lab.profiles().login(&host_id("r3.yaml")).unwrap() {
        HostLogin::Moved(changes) => changes.changes,
        other => panic!("expected r3 to wait, got {other:?}"),
    };
    assert_eq!(
        changes[0].to_string(),
        "r3 at 127.0.0.1 port 2203 named no profile when this computer first saw it and would now be sent the login of the profile prod"
    );

    // A script gets t1's profile for the way its protocol goes (telnet,
    // over TLS), as first seen; that login is kept as gone there.
    assert!(lab.profiles().host_profile(&host_id("t1.yaml")).is_ok());
    // TLS turned off on a telnet host never logged in to.
    lab.rewrite(
        "t1.yaml",
        &host(
            2992,
            "protocol: telnet\ntelnet_tls: false\nanswer_login: true\ncredential_profile: lab\n",
        ),
    );
    let waiting = lab.profiles().logins_waiting().unwrap();
    let telnet = waiting
        .iter()
        .find(|change| change.host == host_id("t1.yaml"))
        .expect("t1 waits");
    assert_eq!(
        telnet.to_string(),
        "t1 was 127.0.0.1 port 2992 over TLS and is now 127.0.0.1 port 2992 in clear"
    );
    assert!(matches!(
        lab.profiles().host_profile(&host_id("t1.yaml")),
        Err(ProfileError::AddressChanged(_))
    ));

    // Removed, then added again outside the app (as it was): new.
    fs::remove_file(lab.workspace.root().join("r3.yaml")).unwrap();
    assert!(lab.workspace.refresh().unwrap());
    lab.profiles().logins_waiting().unwrap();
    lab.rewrite("r3.yaml", &host(2203, "credential_profile: lab\n"));
    let changes = match lab.profiles().login(&host_id("r3.yaml")).unwrap() {
        HostLogin::Moved(changes) => changes.changes,
        other => panic!("expected the re-added r3 to wait, got {other:?}"),
    };
    assert_eq!(changes[0].was, None);

    // A yes for r2 as shown, and it logs in from then on.
    let shown = lab.profiles().logins_waiting().unwrap();
    lab.profiles().accept_logins(&shown).unwrap();
    assert!(matches!(
        lab.profiles().login(&host_id("r2.yaml")).unwrap(),
        HostLogin::Profile { .. }
    ));
}

#[test]
fn a_script_waits_for_a_moved_telnet_host_s_enable_secret_and_the_listing_has_it() {
    let telnet = |port: u16| host(port, "protocol: telnet\ncredential_profile: lab\n");
    let mut lab = Lab::new(&[("r1.yaml", telnet(2301))]);
    let agent = ProfileAuth::Agent {
        key: None,
        only_this_key: false,
    };
    lab.put("lab", agent, Some("enable secret"));
    let r1 = host_id("r1.yaml");
    lab.profiles().host_profile(&r1).unwrap();
    lab.rewrite("r1.yaml", &telnet(2302));
    // The app enters no enable mode there: its own session sends no secret.
    lab.profiles().host_session(&r1, HostWay::Telnet).unwrap();
    assert!(matches!(
        lab.profiles().host_profile(&r1),
        Err(ProfileError::AddressChanged(_))
    ));
    let waiting = lab.profiles().logins_waiting().unwrap();
    assert_eq!(waiting.len(), 1, "{waiting:?}");
    assert!(lab.profiles().accept_logins(&waiting).unwrap().is_empty());
    lab.profiles().host_profile(&r1).unwrap();
}

#[test]
fn the_automatic_reconnect_stops_when_the_jump_hosts_changed() {
    let jump = |address: &str| format!("address: {address}\n");
    let mut lab = Lab::new(&[
        ("r1.yaml", host(23, "jump_host: j1.yaml\n")),
        ("j1.yaml", jump("10.0.0.1")),
        ("j2.yaml", jump("10.0.0.2")),
    ]);
    let origin = lab
        .profiles()
        .host_session(&host_id("r1.yaml"), HostWay::Raw)
        .unwrap()
        .origin;
    assert!(Reconnection::work_out_automatically(&origin, Some(&lab.profiles())).is_ok());
    for (extra, now) in [
        ("jump_host: j2.yaml\n", "through j2 (10.0.0.2)"),
        ("", "directly"),
    ] {
        lab.rewrite("r1.yaml", &host(23, extra));
        match Reconnection::work_out_automatically(&origin, Some(&lab.profiles())) {
            Err(ReconnectRefused::AddressChanged { changes, .. }) => assert_eq!(
                changes,
                format!("r1 was reached through j1 (10.0.0.1) and is now reached {now}")
            ),
            other => panic!("{other:?}"),
        }
    }
}

#[test]
fn a_login_typed_for_an_address_is_not_sent_once_the_host_is_at_another() {
    let mut lab = Lab::new(&[("r1.yaml", host(2201, ""))]);
    let r1 = host_id("r1.yaml");
    let asked = |lab: &Lab, port| lab.profiles().still_at(&r1, "127.0.0.1", port);
    assert!(asked(&lab, Some(2201)).is_ok());
    assert!(asked(&lab, None).is_ok());
    assert!(asked(&lab, Some(22)).is_err());
    lab.rewrite("r1.yaml", "address: 203.0.113.9\nport: 2201\n");
    let error = asked(&lab, None).unwrap_err().to_string();
    assert!(
        error.contains("127.0.0.1") && error.contains("203.0.113.9"),
        "{error}"
    );
}

/// The Cyrillic letter that looks like an `a`.
#[test]
fn an_address_with_letters_that_look_alike_is_said_in_plain_ones() {
    let mut lab = Lab::new(&[(
        "r1.yaml",
        "address: core.example.net\ncredential_profile: lab\n".into(),
    )]);
    lab.password_profile("lab");
    let r1 = host_id("r1.yaml");
    lab.accept(&r1);
    lab.rewrite(
        "r1.yaml",
        "address: core.ex\u{430}mple.net\ncredential_profile: lab\n",
    );
    let said = lab.profiles().address_changes(&r1).unwrap()[0].to_string();
    let plain = "(in plain letters core.xn--exmple-4nf.net)";
    assert!(said.contains(plain), "{said}");
}

/// The Windows keychain does not tell letter cases apart, so an identifier in
/// other letters is the same one: another folder with it asks.
#[test]
fn a_workspace_id_in_other_letters_asks_at_a_new_folder_too() {
    let temp = TempDir::new().unwrap();
    let open = |name: &str, id: &str| {
        let root = temp.path().join(name);
        write_all(&root, &[("_workspace.yaml", format!("id: {id}\n"))]);
        Workspace::open(&root).unwrap()
    };
    let first = open("first", "3f2b8c4e-0000-4000-8000-00000000000a");
    let second = open("second", "3F2B8C4E-0000-4000-8000-00000000000A");
    let places = LoginPlaces::in_memory();
    assert_eq!(places.note_folder(&first).unwrap(), FolderAccess::Approved);
    assert!(matches!(
        places.note_folder(&second).unwrap(),
        FolderAccess::Unapproved { .. }
    ));
}

/// The app and `enodix-cli` save the same file: neither loses what the other
/// saved.
#[test]
fn two_programs_that_save_places_at_once_keep_each_others() {
    const EACH: usize = 40;
    let data = TempDir::new().unwrap();
    std::thread::scope(|scope| {
        for program in ["app", "cli"] {
            let places = LoginPlaces::in_data_folder(data.path());
            scope.spawn(move || {
                for n in 0..EACH {
                    places
                        .mark_proxy_login("lab", &format!("{program}-{n}"), true)
                        .unwrap();
                }
            });
        }
    });
    let places = LoginPlaces::in_data_folder(data.path());
    for program in ["app", "cli"] {
        for n in 0..EACH {
            let secret = format!("{program}-{n}");
            assert!(places.is_proxy_login("lab", &secret), "{secret}");
        }
    }
}

/// Where a host logged in says nothing of where a proxy login went, whatever
/// the host's file is called.
#[test]
fn no_host_file_stands_for_a_proxy_login() {
    let lab = Lab::new(&[
        (
            "proxy login corp.yaml",
            host(3128, "credential_profile: lab\n"),
        ),
        (
            "proxy login corp.yml",
            host(3128, "credential_profile: lab\n"),
        ),
    ]);
    lab.password_profile("lab");
    lab.places.note_hosts(&lab.workspace).unwrap();
    let scope = lab.workspace.credential_scope();
    let decoy = host_id("proxy login corp.yaml");
    lab.profiles().host_profile(&decoy).unwrap();
    assert!(lab.places.last(&scope, &decoy).is_some());
    for secret in ["corp.yaml", "corp.yml", "Corp.YAML"] {
        assert_eq!(
            lab.places
                .last_by(&scope, &HostId::new(secret), LoginWay::Proxy),
            None,
            "{secret}"
        );
    }
}

/// A data folder whose logins are still the installed app's is held to what
/// that one keeps: its approved folders, and where its hosts' logins went.
#[test]
fn a_data_folder_that_uses_the_installed_apps_logins_keeps_to_its_approvals() {
    let mut lab = Lab::new(&[("r1.yaml", host(2201, "credential_profile: lab\n"))]);
    lab.password_profile("lab");
    let installed = lab.places.clone();
    lab.profiles().host_profile(&host_id("r1.yaml")).unwrap();
    installed.note_folder(&lab.workspace).unwrap();
    lab.rewrite("r1.yaml", &host(2202, "credential_profile: lab\n"));
    write_all(
        lab.workspace.root(),
        &[("r2.yaml", host(2203, "credential_profile: lab\n"))],
    );
    assert!(lab.workspace.refresh().unwrap());

    lab.places = LoginPlaces::in_memory().with_those_of(installed.clone());
    for id in ["r1.yaml", "r2.yaml"] {
        assert!(
            matches!(
                lab.profiles().host_profile(&host_id(id)),
                Err(ProfileError::AddressChanged(_))
            ),
            "{id}"
        );
    }
    // Another folder with the identifier.
    let copy = lab._temp.path().join("copy");
    write_all(
        &copy,
        &[
            (
                "_workspace.yaml",
                fs::read_to_string(lab.workspace.root().join("_workspace.yaml")).unwrap(),
            ),
            ("r1.yaml", host(2201, "credential_profile: lab\n")),
        ],
    );
    let copy = Workspace::open(&copy).unwrap();
    let places = LoginPlaces::in_memory().with_those_of(installed);
    assert!(matches!(
        places.note_folder(&copy).unwrap(),
        FolderAccess::Unapproved { .. }
    ));
    assert!(Profiles::new(&lab.store, &copy)
        .with_places(places)
        .host_profile(&host_id("r1.yaml"))
        .is_err());
}
