//! The credential agent: a running app answers the headless binary's
//! requests for a host's profile and for named secrets over a pipe only the
//! current user can open. Served here from a memory store, an unlocked
//! vault and a locked one, and read back through `Profiles` and `Secrets`
//! over an `AgentStore`, as the binary does.

use std::fs;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::Duration;

use enodix_core::credentials::Profiles;
use enodix_core::credentials::{
    vault_file, ActiveStore, AgentAccess, AgentApproval, AgentEndpoint, AgentError, AgentServer,
    AgentStore, AgentToken, CredentialProfile, CredentialStore, HostCredentials, KdfParams,
    MemoryStore, NamedSecret, ProfileAuth, ProfileError, ScopedProfile, ScopedSecret, SecretValue,
    Secrets, StoreContents, Vault, VaultStatus,
};
use enodix_core::credentials::{
    AgentQuestion, AgentRequestKind, MAX_QUESTIONS, MAX_WAITING, RECENT_REQUESTS,
    REFUSALS_BEFORE_DELAY, REFUSAL_DELAY, REFUSED,
};
use enodix_core::workspace::{HostId, Workspace};
use tempfile::TempDir;

const SCOPE: &str = "agent-test";
const PASSWORD: &str = "correct horse battery";

/// A workspace (id [`SCOPE`]) with `r1` using the profile `lab`, `r2` using
/// `missing` (not stored) and `r3` using none.
fn workspace(temp: &TempDir) -> Workspace {
    let root = temp.path().join("ws");
    fs::create_dir_all(&root).unwrap();
    fs::write(root.join("_workspace.yaml"), format!("id: {SCOPE}\n")).unwrap();
    fs::write(
        root.join("r1.yaml"),
        "address: 192.0.2.1\ncredential_profile: LAB\n",
    )
    .unwrap();
    fs::write(
        root.join("r2.yaml"),
        "address: 192.0.2.2\ncredential_profile: missing\n",
    )
    .unwrap();
    fs::write(root.join("r3.yaml"), "address: 192.0.2.3\n").unwrap();
    Workspace::open(&root).unwrap()
}

fn lab_profile() -> CredentialProfile {
    CredentialProfile {
        name: "lab".into(),
        username: "admin".into(),
        auth: ProfileAuth::Password {
            password: "s3cret-pass".into(),
        },
        enable_secret: Some("en4ble".into()),
    }
}

fn contents() -> StoreContents {
    StoreContents {
        profiles: vec![ScopedProfile {
            scope: SCOPE.into(),
            profile: lab_profile(),
        }],
        secrets: vec![ScopedSecret {
            scope: SCOPE.into(),
            name: "netbox-token".into(),
            value: SecretValue::new("t0ken"),
        }],
    }
}

fn memory_store() -> Arc<MemoryStore> {
    let store = MemoryStore::new();
    store.put(SCOPE, &lab_profile()).unwrap();
    store
        .put_secret(SCOPE, "netbox-token", &SecretValue::new("t0ken"))
        .unwrap();
    Arc::new(store)
}

fn cheap() -> KdfParams {
    KdfParams {
        memory_kib: 8 * 1024,
        iterations: 1,
        parallelism: 1,
    }
}

/// A data folder of its own, so that the agent has its own pipe.
fn data_folder(temp: &TempDir) -> PathBuf {
    let folder = temp.path().join("data");
    fs::create_dir_all(&folder).unwrap();
    folder
}

fn serve(folder: &Path, store: Arc<dyn CredentialStore>) -> AgentServer {
    AgentServer::start(
        AgentEndpoint::for_data_folder(folder),
        store,
        approving(SCOPE),
    )
    .expect("the agent starts")
}

fn client(folder: &Path) -> AgentStore {
    AgentStore::connect(&AgentEndpoint::for_data_folder(folder))
        .unwrap()
        .expect("an agent is listening")
}

fn id(text: &str) -> HostId {
    HostId::new(text)
}

/// Reads `r1`'s profile and the secret through the agent, as the binary
/// does.
fn check_served(agent: &AgentStore, workspace: &Workspace) {
    let profiles = Profiles::new(agent, workspace);
    let profile = profiles.host_profile(&id("r1.yaml")).unwrap();
    assert_eq!(profile, lab_profile());

    let secrets = Secrets::new(agent, workspace);
    assert_eq!(
        secrets
            .get("NETBOX-token")
            .unwrap()
            .map(|v| v.expose().to_owned()),
        Some("t0ken".to_owned())
    );
    assert_eq!(secrets.get("nothing").unwrap(), None);

    assert_eq!(
        profiles.host_profile(&id("r2.yaml")).unwrap_err(),
        ProfileError::NotSetUp("missing".into())
    );
    let none = profiles.host_profile(&id("r3.yaml")).unwrap_err();
    assert!(
        none.to_string().contains("has no credential profile"),
        "{none}"
    );
    assert!(matches!(
        profiles.host_profile(&id("nope.yaml")),
        Err(ProfileError::NotFound(_))
    ));
}

#[test]
fn an_agent_serves_profiles_and_secrets_from_a_memory_store() {
    let temp = TempDir::new().unwrap();
    let workspace = workspace(&temp);
    let folder = data_folder(&temp);
    let _server = serve(&folder, memory_store());

    let agent = client(&folder);
    assert_eq!(agent.status().unwrap(), VaultStatus::Off);
    check_served(&agent, &workspace);
}

#[test]
fn an_agent_serves_from_an_unlocked_vault() {
    let temp = TempDir::new().unwrap();
    let workspace = workspace(&temp);
    let folder = data_folder(&temp);
    let vault = Vault::create_with(&vault_file(&folder), PASSWORD, cheap(), contents()).unwrap();
    let _server = serve(&folder, Arc::new(vault));

    let agent = client(&folder);
    assert_eq!(agent.status().unwrap(), VaultStatus::Unlocked);
    check_served(&agent, &workspace);
}

#[test]
fn an_agent_over_a_locked_vault_gives_nothing_until_it_is_unlocked() {
    let temp = TempDir::new().unwrap();
    let workspace = workspace(&temp);
    let folder = data_folder(&temp);
    drop(Vault::create_with(&vault_file(&folder), PASSWORD, cheap(), contents()).unwrap());
    let store = Arc::new(ActiveStore::new(
        Box::new(MemoryStore::new()),
        vault_file(&folder),
    ));
    let _server = serve(&folder, store.clone());

    let agent = client(&folder);
    assert_eq!(agent.status().unwrap(), VaultStatus::Locked);
    let refused = Profiles::new(&agent, &workspace)
        .host_profile(&id("r1.yaml"))
        .unwrap_err();
    assert!(refused.to_string().contains("locked"), "{refused}");
    let refused = Secrets::new(&agent, &workspace)
        .get("netbox-token")
        .unwrap_err();
    assert!(refused.to_string().contains("locked"), "{refused}");

    // The app unlocks it: the same connection now gets answers.
    store.unlock(PASSWORD).unwrap();
    assert_eq!(agent.status().unwrap(), VaultStatus::Unlocked);
    check_served(&agent, &workspace);
}

#[test]
fn the_agent_only_gives_out_and_never_stores_or_lists() {
    let temp = TempDir::new().unwrap();
    let folder = data_folder(&temp);
    let store = memory_store();
    let _server = serve(&folder, store.clone());
    let agent = client(&folder);

    assert!(agent.list(SCOPE).is_err());
    assert!(agent.secret_names(SCOPE).is_err());
    assert!(agent.contents().is_err());
    let mut changed = lab_profile();
    changed.username = "intruder".into();
    assert!(agent.put(SCOPE, &changed).is_err());
    assert!(agent.delete(SCOPE, "lab").is_err());
    assert!(agent
        .put_secret(SCOPE, "netbox-token", &SecretValue::new("x"))
        .is_err());
    assert!(agent.delete_secret(SCOPE, "netbox-token").is_err());
    assert_eq!(store.get(SCOPE, "lab").unwrap(), Some(lab_profile()));
    assert!(store.get_secret(SCOPE, "netbox-token").unwrap().is_some());
}

#[test]
fn without_a_running_agent_there_is_nobody_to_ask() {
    let temp = TempDir::new().unwrap();
    let folder = data_folder(&temp);
    let endpoint = AgentEndpoint::for_data_folder(&folder);
    assert!(AgentStore::connect(&endpoint).unwrap().is_none());

    let server = serve(&folder, memory_store());
    assert!(AgentStore::connect(&endpoint).unwrap().is_some());
    drop(server);
    assert!(AgentStore::connect(&endpoint).unwrap().is_none());
}

#[test]
fn a_second_agent_for_the_same_data_folder_is_refused() {
    let temp = TempDir::new().unwrap();
    let folder = data_folder(&temp);
    let _first = serve(&folder, memory_store());
    let second = AgentServer::start(
        AgentEndpoint::for_data_folder(&folder),
        memory_store(),
        AgentAccess::new(),
    );
    assert!(matches!(second, Err(AgentError::InUse(_))), "{second:?}");
}

#[test]
fn each_data_folder_has_its_own_endpoint() {
    let temp = TempDir::new().unwrap();
    let one = AgentEndpoint::for_data_folder(&temp.path().join("one"));
    let other = AgentEndpoint::for_data_folder(&temp.path().join("other"));
    assert_ne!(one, other);
    assert_eq!(
        one,
        AgentEndpoint::for_data_folder(&temp.path().join("one"))
    );
}

#[test]
fn several_clients_are_answered_at_once() {
    let temp = TempDir::new().unwrap();
    let workspace = workspace(&temp);
    let folder = data_folder(&temp);
    let _server = serve(&folder, memory_store());
    let first = client(&folder);
    let second = client(&folder);
    check_served(&second, &workspace);
    check_served(&first, &workspace);
}

#[test]
fn what_the_binary_hands_out_is_json_and_its_debug_hides_secrets() {
    let credentials = HostCredentials::new(id("r1.yaml"), lab_profile());
    let json = serde_json::to_value(&credentials).unwrap();
    assert_eq!(
        json,
        serde_json::json!({
            "format": 1,
            "host": "r1.yaml",
            "profile": "lab",
            "username": "admin",
            "auth": { "kind": "password", "password": "s3cret-pass" },
            "enable_secret": "en4ble",
        })
    );
    let key = HostCredentials::new(
        id("r1.yaml"),
        CredentialProfile {
            name: "keys".into(),
            username: "netops".into(),
            auth: ProfileAuth::PrivateKey {
                key_file: "C:/keys/id_ed25519".into(),
                passphrase: Some("phr4se".into()),
            },
            enable_secret: None,
        },
    );
    assert_eq!(
        serde_json::to_value(&key).unwrap()["auth"],
        serde_json::json!({
            "kind": "private_key",
            "key_file": "C:/keys/id_ed25519",
            "passphrase": "phr4se",
        })
    );
    let shown = format!("{credentials:?} {key:?}");
    for secret in ["s3cret-pass", "en4ble", "phr4se"] {
        assert!(!shown.contains(secret), "{shown}");
    }

    let secret = NamedSecret::new("netbox-token", SecretValue::new("t0ken"));
    assert_eq!(
        serde_json::to_value(&secret).unwrap(),
        serde_json::json!({ "format": 1, "name": "netbox-token", "value": "t0ken" })
    );
    assert!(!format!("{secret:?}").contains("t0ken"));
}

/// The pipe's access list: only the current user, nobody else (not even
/// administrators or SYSTEM), and the entry is not inherited.
#[cfg(windows)]
#[test]
fn only_the_current_user_can_open_the_pipe() {
    use std::os::windows::io::AsRawHandle;

    let temp = TempDir::new().unwrap();
    let folder = data_folder(&temp);
    let server = serve(&folder, memory_store());
    let pipe = fs::OpenOptions::new()
        .read(true)
        .write(true)
        .open(server.endpoint().path())
        .unwrap();
    let access = windows::dacl_of(pipe.as_raw_handle());
    let user = windows::current_user_sid();
    assert_eq!(
        access,
        windows::canonical_dacl(&format!("D:P(A;;FA;;;{user})"))
    );
}

/// Refused: a client that is not the current user cannot open the pipe,
/// not even to read (a pipe's default access list lets everyone read). The
/// other user is played by this user's own token with the user's SID made
/// deny-only, so that only the groups it is in (Everyone, Users, the logon
/// session...) can grant it anything; the current user still gets in.
#[cfg(windows)]
#[test]
fn a_client_that_is_not_the_current_user_cannot_open_the_pipe() {
    let temp = TempDir::new().unwrap();
    let folder = data_folder(&temp);
    let server = serve(&folder, memory_store());
    let path = server.endpoint().path().to_owned();
    // The control: a pipe with the default access list, which that user
    // may read.
    let default = windows::DefaultPipe::new();
    let default_path = default.name.clone();
    let (refused, control) = std::thread::spawn(move || {
        windows::as_another_user(|| {
            let open = |path: &Path, read: bool, write: bool| {
                fs::OpenOptions::new()
                    .read(read)
                    .write(write)
                    .open(path)
                    .map(drop)
                    .map_err(|error| error.kind())
            };
            (
                [(true, true), (true, false)].map(|(read, write)| open(&path, read, write)),
                open(Path::new(&default_path), true, false),
            )
        })
    })
    .join()
    .unwrap();
    assert_eq!(
        control,
        Ok(()),
        "the stand-in user cannot even read a default pipe"
    );
    assert_eq!(
        refused,
        [Err(std::io::ErrorKind::PermissionDenied); 2],
        "the pipe let another user in"
    );
    drop(default);
    assert!(AgentStore::connect(server.endpoint()).unwrap().is_some());
}

#[cfg(windows)]
mod windows {
    use std::ffi::c_void;
    use std::ptr;

    use windows_sys::Win32::Foundation::{CloseHandle, LocalFree, HANDLE};
    use windows_sys::Win32::Security::Authorization::{
        ConvertSecurityDescriptorToStringSecurityDescriptorW, ConvertSidToStringSidW,
        ConvertStringSecurityDescriptorToSecurityDescriptorW, GetSecurityInfo, SDDL_REVISION_1,
        SE_KERNEL_OBJECT,
    };
    use windows_sys::Win32::Security::{
        CreateRestrictedToken, GetTokenInformation, ImpersonateLoggedOnUser, RevertToSelf,
        TokenUser, DACL_SECURITY_INFORMATION, PSECURITY_DESCRIPTOR, SID_AND_ATTRIBUTES,
        TOKEN_ASSIGN_PRIMARY, TOKEN_DUPLICATE, TOKEN_IMPERSONATE, TOKEN_QUERY, TOKEN_USER,
    };
    use windows_sys::Win32::System::Threading::{GetCurrentProcess, OpenProcessToken};

    /// A named pipe made with the system's default access list.
    pub struct DefaultPipe {
        pub name: String,
        handle: HANDLE,
    }

    impl DefaultPipe {
        pub fn new() -> Self {
            use windows_sys::Win32::Foundation::INVALID_HANDLE_VALUE;
            use windows_sys::Win32::Storage::FileSystem::PIPE_ACCESS_DUPLEX;
            use windows_sys::Win32::System::Pipes::{CreateNamedPipeW, PIPE_TYPE_BYTE};

            let suffix: u64 = rand::random();
            let name = format!(r"\\.\pipe\enodix-test-default-{suffix:016x}");
            let wide: Vec<u16> = name.encode_utf16().chain([0]).collect();
            // SAFETY: a valid name; no security attributes (the default).
            let handle = unsafe {
                CreateNamedPipeW(
                    wide.as_ptr(),
                    PIPE_ACCESS_DUPLEX,
                    PIPE_TYPE_BYTE,
                    4,
                    4096,
                    4096,
                    0,
                    ptr::null(),
                )
            };
            assert_ne!(handle, INVALID_HANDLE_VALUE, "CreateNamedPipeW");
            Self { name, handle }
        }
    }

    impl Drop for DefaultPipe {
        fn drop(&mut self) {
            // SAFETY: the pipe's own handle.
            unsafe { CloseHandle(self.handle) };
        }
    }

    /// Runs `work` on this thread as this user's token with the user's own
    /// SID deny-only: as a user who is in the same groups but is not this
    /// one.
    pub fn as_another_user<T>(work: impl FnOnce() -> T) -> T {
        unsafe {
            let mut token: HANDLE = ptr::null_mut();
            assert_ne!(
                OpenProcessToken(
                    GetCurrentProcess(),
                    TOKEN_QUERY | TOKEN_DUPLICATE | TOKEN_IMPERSONATE | TOKEN_ASSIGN_PRIMARY,
                    &mut token,
                ),
                0
            );
            let mut buffer = vec![0u64; 128];
            let mut length = 0;
            assert_ne!(
                GetTokenInformation(
                    token,
                    TokenUser,
                    buffer.as_mut_ptr().cast(),
                    (buffer.len() * 8) as u32,
                    &mut length,
                ),
                0
            );
            let user = &*buffer.as_ptr().cast::<TOKEN_USER>();
            let disabled = [SID_AND_ATTRIBUTES {
                Sid: user.User.Sid,
                Attributes: 0,
            }];
            let mut restricted: HANDLE = ptr::null_mut();
            assert_ne!(
                CreateRestrictedToken(
                    token,
                    0,
                    1,
                    disabled.as_ptr(),
                    0,
                    ptr::null(),
                    0,
                    ptr::null(),
                    &mut restricted,
                ),
                0,
                "CreateRestrictedToken"
            );
            assert_ne!(ImpersonateLoggedOnUser(restricted), 0, "impersonation");
            let result = work();
            assert_ne!(RevertToSelf(), 0);
            CloseHandle(restricted);
            CloseHandle(token);
            result
        }
    }

    unsafe fn take_string(text: *mut u16) -> String {
        let length = (0..).take_while(|&i| *text.add(i) != 0).count();
        let string = String::from_utf16_lossy(std::slice::from_raw_parts(text, length));
        LocalFree(text.cast());
        string
    }

    pub fn dacl_of(handle: *mut c_void) -> String {
        unsafe {
            let mut descriptor: PSECURITY_DESCRIPTOR = ptr::null_mut();
            let status = GetSecurityInfo(
                handle as HANDLE,
                SE_KERNEL_OBJECT,
                DACL_SECURITY_INFORMATION,
                ptr::null_mut(),
                ptr::null_mut(),
                ptr::null_mut(),
                ptr::null_mut(),
                &mut descriptor,
            );
            assert_eq!(status, 0, "GetSecurityInfo");
            dacl_text(descriptor)
        }
    }

    /// `sddl` as Windows writes it back: a well-known account such as the
    /// built-in Administrator (`…-500`, a CI runner's user) comes out as
    /// its alias (`LA`), the same as in [`dacl_of`].
    pub fn canonical_dacl(sddl: &str) -> String {
        let wide: Vec<u16> = sddl.encode_utf16().chain([0]).collect();
        unsafe {
            let mut descriptor: PSECURITY_DESCRIPTOR = ptr::null_mut();
            assert_ne!(
                ConvertStringSecurityDescriptorToSecurityDescriptorW(
                    wide.as_ptr(),
                    SDDL_REVISION_1,
                    &mut descriptor,
                    ptr::null_mut(),
                ),
                0,
                "{sddl} is not a security descriptor"
            );
            dacl_text(descriptor)
        }
    }

    /// The access list of `descriptor` as SDDL; frees `descriptor`.
    unsafe fn dacl_text(descriptor: PSECURITY_DESCRIPTOR) -> String {
        let mut text = ptr::null_mut();
        let converted = ConvertSecurityDescriptorToStringSecurityDescriptorW(
            descriptor,
            SDDL_REVISION_1,
            DACL_SECURITY_INFORMATION,
            &mut text,
            ptr::null_mut(),
        );
        assert_ne!(converted, 0);
        LocalFree(descriptor);
        take_string(text)
    }

    pub fn current_user_sid() -> String {
        unsafe {
            let mut token: HANDLE = ptr::null_mut();
            assert_ne!(
                OpenProcessToken(GetCurrentProcess(), TOKEN_QUERY, &mut token),
                0
            );
            let mut buffer = vec![0u64; 128];
            let mut length = 0;
            assert_ne!(
                GetTokenInformation(
                    token,
                    TokenUser,
                    buffer.as_mut_ptr().cast(),
                    (buffer.len() * 8) as u32,
                    &mut length,
                ),
                0
            );
            CloseHandle(token);
            let user = &*buffer.as_ptr().cast::<TOKEN_USER>();
            let mut text = ptr::null_mut();
            assert_ne!(ConvertSidToStringSidW(user.User.Sid, &mut text), 0);
            take_string(text)
        }
    }
}

/// The socket is the owner's alone (mode 0600).
#[cfg(unix)]
#[test]
fn only_the_current_user_can_open_the_socket() {
    use std::os::unix::fs::PermissionsExt;

    let temp = TempDir::new().unwrap();
    let folder = data_folder(&temp);
    let server = serve(&folder, memory_store());
    let mode = fs::metadata(server.endpoint().path())
        .unwrap()
        .permissions()
        .mode();
    assert_eq!(mode & 0o777, 0o600);
}

/// Refused: the client asks nothing of a socket others can open, of a path
/// that is not a socket (a file, a link to an agent's socket), as a socket
/// of another user would be refused (which a test cannot play).
#[cfg(unix)]
#[test]
fn a_socket_others_can_open_or_a_path_that_is_no_socket_is_not_asked() {
    use std::os::unix::fs::PermissionsExt;

    fn not_used(endpoint: &AgentEndpoint, expected: &str) {
        match AgentStore::connect(endpoint) {
            Err(AgentError::NotAgent(why)) => assert!(why.contains(expected), "{why}"),
            other => panic!("{other:?}"),
        }
    }

    let temp = TempDir::new().unwrap();
    let folder = data_folder(&temp);
    let server = serve(&folder, memory_store());
    let endpoint = server.endpoint().clone();
    fs::set_permissions(endpoint.path(), fs::Permissions::from_mode(0o666)).unwrap();
    not_used(&endpoint, "can be opened by other users (mode 666)");
    fs::set_permissions(endpoint.path(), fs::Permissions::from_mode(0o600)).unwrap();
    assert!(AgentStore::connect(&endpoint).unwrap().is_some());
    drop(server);

    fs::write(endpoint.path(), "not a socket").unwrap();
    not_used(&endpoint, "is not a socket");
    fs::remove_file(endpoint.path()).unwrap();

    let elsewhere = temp.path().join("elsewhere");
    fs::create_dir_all(&elsewhere).unwrap();
    let other = serve(&elsewhere, memory_store());
    std::os::unix::fs::symlink(other.endpoint().path(), endpoint.path()).unwrap();
    not_used(&endpoint, "is not a socket");
}

// --- What a program outside a job is answered (#95) ---

const ELSEWHERE: &str = "another-workspace";

fn two_workspaces() -> Arc<MemoryStore> {
    let store = memory_store();
    store.put(ELSEWHERE, &lab_profile()).unwrap();
    store
        .put_secret(ELSEWHERE, "netbox-token", &SecretValue::new("other"))
        .unwrap();
    store
}

fn serve_with(folder: &Path, access: Arc<AgentAccess>) -> AgentServer {
    AgentServer::start(
        AgentEndpoint::for_data_folder(folder),
        two_workspaces(),
        access,
    )
    .expect("the agent starts")
}

/// What was recorded as the reason of the newest request.
fn last_reason(access: &AgentAccess) -> String {
    access.recent()[0].refused.clone().unwrap_or_default()
}

/// The questions put to the user, kept by the test as its "user" sees
/// them; each is answered with `answer` (`None`: never answered).
fn questioned(
    access: &Arc<AgentAccess>,
    answer: Option<bool>,
) -> Arc<std::sync::Mutex<Vec<AgentQuestion>>> {
    let asked = Arc::new(std::sync::Mutex::new(Vec::new()));
    let keeping = asked.clone();
    let answering = Arc::downgrade(access);
    access.on_question(move |question| {
        keeping.lock().unwrap().push(question.clone());
        if let (Some(allow), Some(access)) = (answer, answering.upgrade()) {
            access.answer_question(question.id, allow);
        }
        true
    });
    asked
}

#[test]
fn without_a_token_nothing_is_given_without_a_yes() {
    let temp = TempDir::new().unwrap();
    let folder = data_folder(&temp);
    // Nobody to ask (the headless binary alone, no window): refused.
    let access = AgentAccess::open_to(SCOPE);
    let _agent = serve_with(&folder, access.clone());
    let agent = client(&folder);
    let error = agent.get(SCOPE, "lab").unwrap_err();
    // The asker is told nothing of why.
    assert!(error.to_string().ends_with(REFUSED), "{error}");
    assert!(last_reason(&access).contains("nobody could be asked"));
    let error = agent.get_secret(SCOPE, "netbox-token").unwrap_err();
    assert!(error.to_string().ends_with(REFUSED), "{error}");
    assert!(access.questions().is_empty());
}

#[test]
fn a_question_nobody_answers_is_refused_after_its_time_and_closes() {
    let temp = TempDir::new().unwrap();
    let folder = data_folder(&temp);
    let access = AgentAccess::open_to(SCOPE);
    access.set_question_timeout(Duration::from_millis(300));
    let asked = questioned(&access, None);
    let closed = Arc::new(std::sync::Mutex::new(Vec::new()));
    let closing = closed.clone();
    access.on_question_closed(move |id| closing.lock().unwrap().push(id));
    let _agent = serve_with(&folder, access.clone());
    let agent = client(&folder);
    let started = std::time::Instant::now();
    let error = agent.get(SCOPE, "lab").unwrap_err();
    assert!(started.elapsed() >= Duration::from_millis(300));
    assert!(error.to_string().ends_with(REFUSED), "{error}");
    assert!(last_reason(&access).contains("did not answer in time"));
    // The question closed and freed its place; the window was told.
    let first = asked.lock().unwrap()[0].id;
    assert!(access.questions().is_empty());
    assert_eq!(*closed.lock().unwrap(), [first]);
    assert!(!access.answer_question(first, true));
    // The next request asks again.
    assert!(agent.get(SCOPE, "lab").is_err());
    assert_eq!(asked.lock().unwrap().len(), 2);
}

/// Timed-out questions do not keep the place of the next program's
/// (review round 4): more programs than `MAX_QUESTIONS` each get their
/// question once the earlier ones have timed out.
#[test]
fn timed_out_questions_leave_room_for_more() {
    let temp = TempDir::new().unwrap();
    let folder = data_folder(&temp);
    let access = AgentAccess::open_to(SCOPE);
    access.set_question_timeout(Duration::from_millis(100));
    let asked = questioned(&access, None);
    let _agent = serve_with(&folder, access.clone());
    for _ in 0..(MAX_QUESTIONS + 2) {
        assert!(client(&folder).get(SCOPE, "lab").is_err());
        assert!(
            !last_reason(&access).contains("too many questions"),
            "{}",
            last_reason(&access)
        );
    }
    assert_eq!(asked.lock().unwrap().len(), MAX_QUESTIONS + 2);
}

#[test]
fn the_question_names_the_program_the_system_says_and_what_is_asked() {
    let temp = TempDir::new().unwrap();
    let folder = data_folder(&temp);
    let access = AgentAccess::open_to(SCOPE);
    let asked = questioned(&access, Some(true));
    let _agent = serve_with(&folder, access.clone());
    let agent = client(&folder);
    assert_eq!(agent.get(SCOPE, "lab").unwrap(), Some(lab_profile()));
    let question = asked.lock().unwrap()[0].clone();
    assert_eq!(question.scope, SCOPE);
    assert_eq!(question.name, "lab");
    assert_eq!(question.kind, AgentRequestKind::Profile);
    assert_eq!(question.process, Some(std::process::id()));
    let this = std::env::current_exe().unwrap();
    assert_eq!(
        Path::new(&question.program).file_name(),
        this.file_name(),
        "{}",
        question.program
    );
}

/// A client that shows `approval`.
fn approved_client(folder: &Path, approval: Option<AgentApproval>) -> AgentStore {
    client(folder).with_approval(approval)
}

/// The review's round 5 (R5-1): a yes is proven by the approval it handed
/// out, never by who asks. Whoever shows it is answered with no question;
/// another connection without it is asked again, and a no is not kept.
#[test]
fn a_yes_holds_for_whoever_shows_its_approval_and_a_no_is_not_kept() {
    let temp = TempDir::new().unwrap();
    let folder = data_folder(&temp);
    let access = AgentAccess::open_to(SCOPE);
    let asked = questioned(&access, Some(true));
    let _agent = serve_with(&folder, access.clone());
    let first = client(&folder);
    assert_eq!(first.get(SCOPE, "lab").unwrap(), Some(lab_profile()));
    let approval = first
        .received_approval()
        .expect("the yes hands out an approval");
    assert_eq!(approval.as_str().len(), 64);
    // The same connection goes on with it: no new question.
    assert!(first.get_secret(SCOPE, "netbox-token").unwrap().is_some());
    assert_eq!(asked.lock().unwrap().len(), 1);
    // A later run that shows it: no question, and nothing new handed out.
    for _ in 0..3 {
        let later = approved_client(&folder, Some(approval.clone()));
        assert_eq!(later.get(SCOPE, "lab").unwrap(), Some(lab_profile()));
        assert_eq!(later.received_approval(), None);
    }
    assert_eq!(asked.lock().unwrap().len(), 1);
    // One that does not show it (another script): asked, and its own.
    let other = client(&folder);
    assert!(other.get(SCOPE, "lab").unwrap().is_some());
    assert_eq!(asked.lock().unwrap().len(), 2);
    let own = other.received_approval().unwrap();
    assert_ne!(own, approval);
    // Still only for the open workspace, approval or not.
    assert!(approved_client(&folder, Some(approval))
        .get(ELSEWHERE, "lab")
        .is_err());
    assert!(last_reason(&access).contains("only the workspace open"));

    // No: refused, and the next request is asked again.
    let other = TempDir::new().unwrap();
    let folder = data_folder(&other);
    let access = AgentAccess::open_to(SCOPE);
    let asked = questioned(&access, Some(false));
    let _agent = serve_with(&folder, access.clone());
    let agent = client(&folder);
    for _ in 0..3 {
        let error = agent.get(SCOPE, "lab").unwrap_err();
        assert!(error.to_string().ends_with(REFUSED), "{error}");
        assert_eq!(agent.received_approval(), None);
    }
    assert!(last_reason(&access).contains("said no"));
    assert_eq!(asked.lock().unwrap().len(), 3);
    assert!(access.decisions().is_empty());
}

#[test]
fn a_wrong_expired_or_taken_back_approval_asks_again() {
    let temp = TempDir::new().unwrap();
    let folder = data_folder(&temp);
    let access = AgentAccess::open_to(SCOPE);
    let asked = questioned(&access, Some(true));
    let _agent = serve_with(&folder, access.clone());
    let count = || asked.lock().unwrap().len();

    // Made up.
    let forged = approved_client(&folder, Some(AgentApproval::from_text("0".repeat(64))));
    assert!(forged.get(SCOPE, "lab").unwrap().is_some());
    assert_eq!(count(), 1);
    // A job's token is no approval, nor the other way round.
    let grant = access.grant("scripts/x.py", SCOPE, ["lab".to_string()]);
    let token_as_approval = approved_client(
        &folder,
        Some(AgentApproval::from_text(grant.token().as_str())),
    );
    assert!(token_as_approval.get(SCOPE, "lab").unwrap().is_some());
    assert_eq!(count(), 2);
    drop(grant);

    // Taken back.
    let approval = forged.received_approval().unwrap();
    let decisions = access.decisions();
    let decision = decisions
        .iter()
        .find(|decision| decision.id == asked.lock().unwrap()[0].id)
        .expect("the yes is listed")
        .clone();
    assert_eq!(decision.scope, SCOPE);
    assert!(decision.until_ms > decision.at_ms);
    assert!(access.forget_decision(decision.id));
    assert!(!access.forget_decision(decision.id));
    let taken_back = approved_client(&folder, Some(approval));
    assert!(taken_back.get(SCOPE, "lab").unwrap().is_some());
    assert_eq!(count(), 3);

    // Expired.
    access.set_approval_lifetime(Duration::from_millis(200));
    let short = client(&folder);
    assert!(short.get(SCOPE, "lab").unwrap().is_some());
    assert_eq!(count(), 4);
    let approval = short.received_approval().unwrap();
    assert!(approved_client(&folder, Some(approval.clone()))
        .get(SCOPE, "lab")
        .unwrap()
        .is_some());
    assert_eq!(count(), 4);
    std::thread::sleep(Duration::from_millis(300));
    assert!(approved_client(&folder, Some(approval))
        .get(SCOPE, "lab")
        .unwrap()
        .is_some());
    assert_eq!(count(), 5);
    // An expired yes is no longer listed.
    let expired = asked.lock().unwrap()[3].id;
    assert!(access
        .decisions()
        .iter()
        .all(|decision| decision.id != expired));
}

/// The approval goes only to the asker: never into what the app records,
/// shows or lists.
#[test]
fn the_approval_is_in_no_record_question_or_list() {
    let temp = TempDir::new().unwrap();
    let folder = data_folder(&temp);
    let access = AgentAccess::open_to(SCOPE);
    let asked = questioned(&access, Some(true));
    let heard = Arc::new(std::sync::Mutex::new(Vec::new()));
    let hearing = heard.clone();
    access.on_request(move |request| hearing.lock().unwrap().push(request.clone()));
    let _agent = serve_with(&folder, access.clone());
    let agent = client(&folder);
    assert!(agent.get(SCOPE, "lab").unwrap().is_some());
    let approval = agent.received_approval().unwrap();
    assert!(approved_client(&folder, Some(approval.clone()))
        .get_secret(SCOPE, "netbox-token")
        .unwrap()
        .is_some());
    let secret = approval.as_str();
    for text in [
        format!("{:?}", access.recent()),
        format!("{:?}", heard.lock().unwrap()),
        format!("{:?}", asked.lock().unwrap()),
        format!("{:?}", access.decisions()),
        serde_json::to_string(&access.recent()).unwrap(),
        serde_json::to_string(&access.decisions()).unwrap(),
        format!("{approval:?}"),
        format!("{agent:?}"),
    ] {
        assert!(!text.contains(secret), "{text}");
    }
}

/// An approval holds in the workspace it was given in, not in another one
/// opened since.
#[test]
fn an_approval_holds_only_in_its_own_workspace() {
    let temp = TempDir::new().unwrap();
    let folder = data_folder(&temp);
    let access = AgentAccess::new();
    access.set_open_scopes([SCOPE.to_string(), ELSEWHERE.to_string()]);
    let asked = questioned(&access, Some(true));
    let _agent = serve_with(&folder, access.clone());
    let agent = client(&folder);
    assert!(agent.get(SCOPE, "lab").unwrap().is_some());
    let approval = agent.received_approval().unwrap();
    assert!(approved_client(&folder, Some(approval.clone()))
        .get(ELSEWHERE, "lab")
        .unwrap()
        .is_some());
    assert_eq!(asked.lock().unwrap().len(), 2);
    // Its workspace closed: nothing, approval or not.
    access.set_open_scopes([ELSEWHERE.to_string()]);
    assert!(approved_client(&folder, Some(approval))
        .get(SCOPE, "lab")
        .is_err());
    assert!(last_reason(&access).contains("only the workspace open"));
}

#[test]
fn a_flood_of_requests_makes_a_few_questions_and_ties_up_no_more_than_a_few() {
    let temp = TempDir::new().unwrap();
    let folder = data_folder(&temp);
    let access = AgentAccess::open_to(SCOPE);
    access.set_question_timeout(Duration::from_millis(500));
    let asked = questioned(&access, None);
    let _agent = serve_with(&folder, access.clone());
    let askers: Vec<_> = (0..(MAX_WAITING + 8))
        .map(|_| {
            let folder = folder.clone();
            std::thread::spawn(move || client(&folder).get(SCOPE, "lab").is_err())
        })
        .collect();
    for asker in askers {
        assert!(asker.join().unwrap(), "something was given without a yes");
    }
    assert!(asked.lock().unwrap().len() <= MAX_QUESTIONS);
    assert!(access.recent().iter().any(|request| request
        .refused
        .as_deref()
        .is_some_and(|why| why.contains("too many"))));
}

#[test]
fn another_workspace_opened_moves_what_is_answered() {
    let temp = TempDir::new().unwrap();
    let folder = data_folder(&temp);
    let access = AgentAccess::new();
    questioned(&access, Some(true));
    let _agent = serve_with(&folder, access.clone());
    let agent = client(&folder);
    // Nothing open: nothing answered, nobody asked.
    assert!(agent.get(SCOPE, "lab").is_err());
    access.set_open_scopes([ELSEWHERE.to_string()]);
    assert!(agent.get(SCOPE, "lab").is_err());
    assert_eq!(agent.get(ELSEWHERE, "lab").unwrap(), Some(lab_profile()));
}

#[test]
fn a_token_no_job_was_given_is_refused_even_for_the_open_workspace() {
    let temp = TempDir::new().unwrap();
    let folder = data_folder(&temp);
    let access = approving(SCOPE);
    let _agent = serve_with(&folder, access.clone());
    let forged = AgentStore::connect_with(
        &AgentEndpoint::for_data_folder(&folder),
        Some(AgentToken::from_text("0123456789abcdef0123456789abcdef")),
    )
    .unwrap()
    .unwrap();
    assert!(forged.get(SCOPE, "lab").is_err());
    assert!(last_reason(&access).contains("not known"));
    assert!(forged.get_secret(SCOPE, "netbox-token").is_err());
    assert!(last_reason(&access).contains("not known"));
}

#[test]
fn a_grant_answers_nothing_before_its_job_runs_nor_once_dropped() {
    let temp = TempDir::new().unwrap();
    let folder = data_folder(&temp);
    let access = AgentAccess::new();
    let _agent = serve_with(&folder, access.clone());
    let grant = access.grant("scripts/x.py", SCOPE, ["lab".to_string()]);
    let asking = AgentStore::connect_with(
        &AgentEndpoint::for_data_folder(&folder),
        Some(grant.token().clone()),
    )
    .unwrap()
    .unwrap();
    let error = asking.get(SCOPE, "lab").unwrap_err();
    assert!(error.to_string().contains("has not started"), "{error}");
    drop(grant);
    assert!(asking.get(SCOPE, "lab").is_err());
    assert!(last_reason(&access).contains("not known"));
}

// --- The record cannot be wiped by the asker (#95, the review's B2) ---

#[test]
fn a_flood_of_refusals_leaves_what_was_given_on_record_and_is_slowed_down() {
    let temp = TempDir::new().unwrap();
    let folder = data_folder(&temp);
    let access = approving(SCOPE);
    let heard = Arc::new(std::sync::Mutex::new(0usize));
    let hearing = heard.clone();
    access.on_request(move |_| *hearing.lock().unwrap() += 1);
    let _agent = serve_with(&folder, access.clone());
    let endpoint = AgentEndpoint::for_data_folder(&folder);
    let taker = AgentStore::connect_with(&endpoint, None).unwrap().unwrap();
    assert!(taker.get(SCOPE, "lab").unwrap().is_some());

    // The same refusal again and again: one entry, counted; heard once.
    let guesser = AgentStore::connect_with(&endpoint, Some(AgentToken::from_text("0".repeat(64))))
        .unwrap()
        .unwrap();
    let tries = REFUSALS_BEFORE_DELAY + 10;
    let started = std::time::Instant::now();
    for _ in 0..tries {
        assert!(guesser.get(SCOPE, "lab").is_err());
    }
    // The refusals after the first few each waited.
    assert!(
        started.elapsed() >= REFUSAL_DELAY * 10,
        "{:?}",
        started.elapsed()
    );
    let recent = access.recent();
    assert_eq!(recent.len(), 2, "{recent:?}");
    assert_eq!(recent[0].count, tries);
    assert_eq!(recent[1].refused, None);
    assert_eq!(*heard.lock().unwrap(), 2);

    // Refusals that differ each time fill only the refused half.
    for round in 0..(RECENT_REQUESTS + 20) {
        let other = AgentStore::connect_with(&endpoint, None).unwrap().unwrap();
        assert!(other.get(ELSEWHERE, &format!("guess-{round}")).is_err());
    }
    let recent = access.recent();
    let given: Vec<_> = recent.iter().filter(|r| r.found).collect();
    assert_eq!(given.len(), 1, "the given request was pushed out");
    assert_eq!(given[0].name, "lab");
    assert_eq!(
        recent.iter().filter(|r| r.refused.is_some()).count(),
        RECENT_REQUESTS
    );
}

/// The review's round 2 (R2-1): asking for names that are not there is
/// answered with nothing, and such answers never push out what was handed
/// out, are folded and slowed like refusals, and are not called given.
#[test]
fn answers_of_nothing_never_push_out_what_was_handed_out() {
    let temp = TempDir::new().unwrap();
    let folder = data_folder(&temp);
    let access = approving(SCOPE);
    let _agent = serve_with(&folder, access.clone());
    let endpoint = AgentEndpoint::for_data_folder(&folder);
    let taker = AgentStore::connect_with(&endpoint, None).unwrap().unwrap();
    assert!(taker.get(SCOPE, "lab").unwrap().is_some());
    for index in 0..(RECENT_REQUESTS + 50) {
        // A fresh connection each time, as a flood would.
        let asker = AgentStore::connect_with(&endpoint, None).unwrap().unwrap();
        assert!(asker
            .get(SCOPE, &format!("nothing-{index}"))
            .unwrap()
            .is_none());
    }
    let recent = access.recent();
    let given: Vec<_> = recent.iter().filter(|r| r.found).collect();
    assert_eq!(given.len(), 1, "what was handed out was pushed out");
    assert_eq!(given[0].name, "lab");
    let empty: Vec<_> = recent.iter().filter(|r| !r.found).collect();
    assert_eq!(empty.len(), RECENT_REQUESTS);
    assert!(empty.iter().all(|r| r.refused.is_none()));

    // The same empty answer again: one entry, counted.
    for _ in 0..5 {
        assert!(taker.get_secret(SCOPE, "not-there").unwrap().is_none());
    }
    let recent = access.recent();
    assert_eq!(recent[0].name, "not-there");
    assert_eq!(recent[0].count, 5);
    assert!(!recent[0].found);

    // Slowed like refusals on one connection.
    let started = std::time::Instant::now();
    for index in 0..(REFUSALS_BEFORE_DELAY + 10) {
        assert!(taker
            .get(SCOPE, &format!("slow-{index}"))
            .unwrap()
            .is_none());
    }
    assert!(
        started.elapsed() >= REFUSAL_DELAY * 10,
        "{:?}",
        started.elapsed()
    );
}

#[test]
fn what_was_handed_out_stays_listed_however_often_another_is_asked_for() {
    let temp = TempDir::new().unwrap();
    let folder = data_folder(&temp);
    let access = approving(SCOPE);
    let heard = Arc::new(std::sync::Mutex::new(0usize));
    let hearing = heard.clone();
    access.on_request(move |_| *hearing.lock().unwrap() += 1);
    let _agent = serve_with(&folder, access.clone());
    let taker = client(&folder);
    assert!(taker.get_secret(SCOPE, "netbox-token").unwrap().is_some());
    for round in 0..(RECENT_REQUESTS + 5) {
        let name = if round % 2 == 0 { "lab" } else { "LAB" };
        assert!(taker.get(SCOPE, name).unwrap().is_some());
    }
    let recent = access.recent();
    assert_eq!(recent.len(), 2, "{recent:?}");
    assert_eq!(recent[0].count as usize, RECENT_REQUESTS + 5);
    assert_eq!(recent[1].name, "netbox-token");
    // Each is still told as it comes.
    assert_eq!(*heard.lock().unwrap(), RECENT_REQUESTS + 6);
}

#[test]
fn a_question_closes_when_its_workspace_does() {
    let temp = TempDir::new().unwrap();
    let folder = data_folder(&temp);
    let access = AgentAccess::open_to(SCOPE);
    let closed = Arc::new(std::sync::Mutex::new(Vec::new()));
    let closing = closed.clone();
    access.on_question_closed(move |id| closing.lock().unwrap().push(id));
    let (asked, asks) = std::sync::mpsc::channel();
    access.on_question(move |question| asked.send(question.id).is_ok());
    let _agent = serve_with(&folder, access.clone());
    let asker = {
        let folder = folder.clone();
        std::thread::spawn(move || client(&folder).get(SCOPE, "lab").is_err())
    };
    let id = asks.recv_timeout(Duration::from_secs(10)).unwrap();
    // The same workspace read again: it still waits.
    access.set_open_scopes([SCOPE.to_string()]);
    assert_eq!(access.questions().len(), 1);
    access.set_open_scopes([ELSEWHERE.to_string()]);
    assert!(!access.answer_question(id, true));
    assert!(asker.join().unwrap());
    assert_eq!(*closed.lock().unwrap(), [id]);
}

/// What the agent answers a program outside a job (this test) once the
/// user has said yes: here, the user always says yes at once (#95).
fn approving(scope: &str) -> std::sync::Arc<AgentAccess> {
    let access = AgentAccess::open_to(scope);
    let answering = std::sync::Arc::downgrade(&access);
    access.on_question(move |question| {
        if let Some(access) = answering.upgrade() {
            access.answer_question(question.id, true);
        }
        true
    });
    access
}
