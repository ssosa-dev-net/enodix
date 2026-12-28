//! The system ssh fallback (#27): the command it starts for a device the SSH
//! library cannot negotiate with. On Unix a stand-in script prints the
//! arguments it gets, so that what the real client would be told is observed
//! through a real local session. Where an `ssh` is installed, the real client
//! also reads the arguments (`-G`), which is what catches an option it refuses.

#[cfg(unix)]
mod support;

use std::path::{Path, PathBuf};

use enodix_core::session::{
    ask_client_algorithms, filter_known_algorithms, host_key_alias, legacy_options,
    system_ssh_target, ClientAlgorithms, LocalTarget, SystemSshHost, SystemSshTarget,
    FALLBACK_HOST_KEY_ALIAS, KNOWN_HOSTS_FILE, NO_IDENTITY_FILE, SCANNED_FILE, SYSTEM_SSH_PROGRAM,
};

const OLD_CIPHERS: &str = "3des-cbc\nblowfish-cbc\ncast128-cbc\narcfour\narcfour128\narcfour256\naes128-cbc\naes192-cbc\naes256-cbc\nrijndael-cbc@lysator.liu.se\naes128-ctr\naes192-ctr\naes256-ctr\naes128-gcm@openssh.com\naes256-gcm@openssh.com\nchacha20-poly1305@openssh.com\n";
const CURRENT_CIPHERS: &str = "3des-cbc\naes128-cbc\naes192-cbc\naes256-cbc\naes128-ctr\naes192-ctr\naes256-ctr\naes128-gcm@openssh.com\naes256-gcm@openssh.com\nchacha20-poly1305@openssh.com\n";

/// `ssh -Q cipher|mac|kex|key` of OpenSSH 7.4 (the release of CentOS 7),
/// written from that release's lists (no such client was at hand): the old
/// algorithms are all there.
fn old_client() -> ClientAlgorithms {
    ClientAlgorithms {
        cipher: Some(OLD_CIPHERS.into()),
        mac: Some("hmac-sha1\nhmac-sha1-96\nhmac-sha2-256\nhmac-sha2-512\nhmac-md5\nhmac-md5-96\nhmac-ripemd160\numac-64@openssh.com\n".into()),
        kex: Some("diffie-hellman-group1-sha1\ndiffie-hellman-group14-sha1\ndiffie-hellman-group-exchange-sha1\ndiffie-hellman-group-exchange-sha256\ncurve25519-sha256@libssh.org\n".into()),
        key: Some("ssh-ed25519\necdsa-sha2-nistp256\nssh-dss\nssh-rsa\n".into()),
        unasked: None,
    }
}

/// The same four queries as `OpenSSH_for_Windows_9.5p2` printed them
/// (abridged to the algorithms that matter here): no Blowfish, CAST, RC4 or
/// RIPEMD any more.
fn current_client() -> ClientAlgorithms {
    ClientAlgorithms {
        cipher: Some(CURRENT_CIPHERS.into()),
        mac: Some("hmac-sha1\nhmac-sha1-96\nhmac-sha2-256\nhmac-sha2-512\nhmac-md5\nhmac-md5-96\numac-64@openssh.com\n".into()),
        kex: Some("diffie-hellman-group1-sha1\ndiffie-hellman-group14-sha1\ndiffie-hellman-group14-sha256\ndiffie-hellman-group-exchange-sha1\ndiffie-hellman-group-exchange-sha256\ncurve25519-sha256\n".into()),
        key: Some("ssh-ed25519\necdsa-sha2-nistp256\nssh-dss\nssh-rsa\n".into()),
        unasked: None,
    }
}

/// `OpenSSH_10.6p1`: DSA is gone from the key types.
fn newest_client() -> ClientAlgorithms {
    ClientAlgorithms {
        key: Some("ssh-ed25519\necdsa-sha2-nistp256\nssh-rsa\n".into()),
        ..current_client()
    }
}

fn host(username: Option<&str>) -> SystemSshHost {
    SystemSshHost {
        host: "10.0.0.7".into(),
        port: 2222,
        username: username.map(Into::into),
        identity_file: None,
        agent_key: None,
        jumps: None,
    }
}

/// A private folder with a space in its name.
const PRIVATE: &str = "/private folder";

/// The session's command, to start in [`PRIVATE`].
fn command(target: &SystemSshTarget) -> LocalTarget {
    target.command(Path::new(PRIVATE))
}

fn value<'a>(options: &'a [(&str, String)], name: &str) -> Option<&'a str> {
    options
        .iter()
        .find(|(option, _)| *option == name)
        .map(|(_, value)| value.as_str())
}

#[test]
fn an_old_client_is_allowed_everything_it_knows() {
    let options = legacy_options(&old_client());
    assert_eq!(options.len(), 5);
    assert_eq!(
        value(&options, "KexAlgorithms"),
        Some("+diffie-hellman-group1-sha1,diffie-hellman-group14-sha1,diffie-hellman-group-exchange-sha1")
    );
    assert_eq!(value(&options, "PubkeyAcceptedKeyTypes"), Some("+ssh-rsa"));
    assert_eq!(
        value(&options, "Ciphers"),
        Some("+aes128-cbc,aes192-cbc,aes256-cbc,3des-cbc,blowfish-cbc,cast128-cbc,arcfour,arcfour128,arcfour256")
    );
    assert_eq!(
        value(&options, "MACs"),
        Some("+hmac-sha1,hmac-sha1-96,hmac-md5,hmac-md5-96,hmac-ripemd160")
    );
    assert_eq!(
        value(&options, "HostKeyAlgorithms"),
        Some("+ssh-rsa,ssh-dss")
    );
}

#[test]
fn a_current_client_is_told_only_what_it_lists() {
    let options = legacy_options(&current_client());
    assert_eq!(
        value(&options, "Ciphers"),
        Some("+aes128-cbc,aes192-cbc,aes256-cbc,3des-cbc")
    );
    assert_eq!(
        value(&options, "MACs"),
        Some("+hmac-sha1,hmac-sha1-96,hmac-md5,hmac-md5-96")
    );
    let newest = legacy_options(&newest_client());
    assert_eq!(value(&newest, "HostKeyAlgorithms"), Some("+ssh-rsa"));
}

#[test]
fn an_option_with_nothing_left_is_left_out() {
    let client = ClientAlgorithms {
        cipher: Some("aes128-ctr\nchacha20-poly1305@openssh.com\n".into()),
        ..current_client()
    };
    let options = legacy_options(&client);
    assert!(value(&options, "Ciphers").is_none());
    assert!(value(&options, "MACs").is_some());
    assert_eq!(filter_known_algorithms("arcfour", "aes128-ctr\n"), None);
}

#[test]
fn a_client_that_could_not_be_asked_gets_no_legacy_option() {
    assert!(legacy_options(&ClientAlgorithms::default()).is_empty());
    let target = command(&system_ssh_target(
        None,
        &host(Some("admin")),
        Vec::new(),
        &ClientAlgorithms::default(),
    ));
    assert!(!target.args.iter().any(|arg| arg.contains("Algorithms=")
        || arg.starts_with("Ciphers=")
        || arg.starts_with("MACs=")));
    assert_eq!(&target.args[target.args.len() - 2..], ["--", "10.0.0.7"]);
}

#[tokio::test]
async fn a_program_that_is_not_there_gives_no_answers() {
    let answers = ask_client_algorithms(Some("enodix-no-such-ssh-client-program")).await;
    assert_eq!(
        answers,
        ClientAlgorithms {
            unasked: Some(
                "\"enodix-no-such-ssh-client-program\" is in no folder of the PATH".into()
            ),
            ..ClientAlgorithms::default()
        }
    );
}

/// A program file named `name` in `folder` (executable on Unix).
fn program_file(folder: &Path, name: &str) -> PathBuf {
    let path = folder.join(name);
    std::fs::write(&path, "#!/bin/sh\n").unwrap();
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o755)).unwrap();
    }
    path
}

/// The client is started by the full path found in an absolute folder of
/// the `PATH`, never from the current folder (#356): an empty or relative
/// entry of the `PATH`, which would name it, is passed over.
#[test]
fn the_client_is_found_on_the_path_by_its_full_path_never_in_the_current_folder() {
    use enodix_core::session::find_program_in;

    let installed = tempfile::TempDir::new().unwrap();
    let name = if cfg!(windows) { "ssh.exe" } else { "ssh" };
    let program = program_file(installed.path(), name);
    let path = std::env::join_paths([installed.path()]).unwrap();
    assert_eq!(find_program_in("ssh", Some(&path)), Some(program.clone()));

    // A planted `ssh` where relative entries of the `PATH` point (the
    // current folder of the test is the crate's; a relative folder of its
    // own here) is never taken.
    let planted = tempfile::TempDir::new_in(".").unwrap();
    program_file(planted.path(), name);
    let relative = planted.path().file_name().unwrap().to_owned();
    let separator = if cfg!(windows) { ";" } else { ":" };
    let unsafe_path = format!("{separator}.{separator}{}", relative.to_string_lossy());
    assert_eq!(
        find_program_in("ssh", Some(std::ffi::OsStr::new(&unsafe_path))),
        None
    );
    let both = format!(
        "{}{separator}{}",
        relative.to_string_lossy(),
        installed.path().display()
    );
    assert_eq!(
        find_program_in("ssh", Some(std::ffi::OsStr::new(&both))),
        Some(program)
    );
    assert_eq!(find_program_in("ssh", None), None);

    // A path the user gave is taken as it is.
    let given = installed.path().join("other-ssh");
    assert_eq!(find_program_in(&given.to_string_lossy(), None), Some(given));
}

#[test]
fn it_runs_the_systems_ssh_by_default() {
    let target = command(&system_ssh_target(
        None,
        &host(Some("admin")),
        Vec::new(),
        &current_client(),
    ));
    assert_eq!(target.program, SYSTEM_SSH_PROGRAM);
}

#[test]
fn it_allows_the_outdated_algorithms_and_names_the_device_last() {
    let target = command(&system_ssh_target(
        None,
        &host(Some("admin")),
        Vec::new(),
        &current_client(),
    ));
    let line = target.args.join(" ");
    for expected in [
        "KexAlgorithms=+diffie-hellman-group1-sha1",
        "HostKeyAlgorithms=+ssh-rsa,ssh-dss",
        "Ciphers=+aes128-cbc",
        "MACs=+hmac-sha1",
        "hmac-md5",
        "-p 2222",
        "-l admin",
    ] {
        assert!(line.contains(expected), "{expected}: {line}");
    }
    assert!(!line.contains("blowfish"), "{line}");
    assert_eq!(&target.args[target.args.len() - 2..], ["--", "10.0.0.7"]);
}

/// #129: the client checks the host key against the file it is given, and
/// nothing else: no configuration file of its own (where a
/// `KnownHostsCommand`, a shared connection or a `HostKeyAlias` could
/// stand in for the check), no global known hosts, no DNS. It starts in
/// the session's private folder and names the file without a path.
#[test]
fn the_session_checks_the_host_key_strictly_against_the_file_alone() {
    let target = command(&system_ssh_target(
        None,
        &host(Some("admin")),
        Vec::new(),
        &current_client(),
    ));
    assert_eq!(target.folder.as_deref(), Some(Path::new(PRIVATE)));
    assert_eq!(&target.args[..2], ["-F", "none"]);
    let line = target.args.join(" ");
    for expected in [
        "-o StrictHostKeyChecking=yes",
        &format!("-o UserKnownHostsFile={KNOWN_HOSTS_FILE} "),
        &format!("-o GlobalKnownHostsFile={KNOWN_HOSTS_FILE} "),
        "-o HostKeyAlias=10.0.0.7",
        "-o CheckHostIP=no",
        "-o UpdateHostKeys=no",
        "-o EscapeChar=none",
    ] {
        assert!(line.contains(expected), "{expected}: {line}");
    }
    // Neither a weaker check nor a login of the key fetch, and no folder.
    for unexpected in [
        "StrictHostKeyChecking=no",
        "BatchMode",
        "-N",
        PRIVATE,
        "-i ",
    ] {
        assert!(!line.contains(unexpected), "{unexpected}: {line}");
    }
}

/// #129: through the app's tunnel to a host behind jump hosts, the client
/// connects to the tunnel's loopback port, but looks the key up as the
/// device's (`HostKeyAlias`), with the same strict checking; the key
/// fetch goes the same way.
#[test]
fn through_a_tunnel_the_client_connects_to_loopback_and_checks_the_devices_key() {
    let target = system_ssh_target(None, &host(Some("admin")), Vec::new(), &current_client());
    for tunnelled in [
        target.tunnelled_command(Path::new(PRIVATE), 40_123),
        target.tunnelled_scan_command(Path::new(PRIVATE), 40_123),
    ] {
        let line = tunnelled.args.join(" ");
        assert!(line.contains("-o HostKeyAlias=10.0.0.7 "), "{line}");
        assert!(line.contains("-o CheckHostIP=no"), "{line}");
        assert!(line.ends_with("-p 40123 -l admin -- 127.0.0.1"), "{line}");
        assert!(!line.contains("2222"), "{line}");
        assert_eq!(tunnelled.folder.as_deref(), Some(Path::new(PRIVATE)));
    }
    // Everything else as without the tunnel.
    let direct = command(&target).args.join(" ");
    let tunnelled = target
        .tunnelled_command(Path::new(PRIVATE), 40_123)
        .args
        .join(" ");
    assert_eq!(
        tunnelled.replace("-p 40123 -l admin -- 127.0.0.1", ""),
        direct.replace("-p 2222 -l admin -- 10.0.0.7", "")
    );
}

/// A profile that logs in with a key file: that key alone is offered.
/// `%` is doubled, as the client expands it; a `${` it would expand is
/// not passed.
#[test]
fn the_profiles_key_file_is_the_only_identity_offered() {
    let with = |file: &str| {
        command(&system_ssh_target(
            None,
            &SystemSshHost {
                identity_file: Some(file.into()),
                agent_key: None,
                ..host(Some("admin"))
            },
            Vec::new(),
            &current_client(),
        ))
        .args
        .join(" ")
    };
    let (given, passed) = if cfg!(windows) {
        (
            r"C:\Users\o'brien\keys\100%\id_rsa",
            r"C:\Users\o'brien\keys\100%%\id_rsa",
        )
    } else {
        (
            "/home/o'brien/keys/100%/id_rsa",
            "/home/o'brien/keys/100%%/id_rsa",
        )
    };
    let line = with(given);
    assert!(
        line.contains(&format!("-i {passed} -o IdentitiesOnly=yes")),
        "{line}"
    );
    // A path with `${` is never given to the client (the session ends
    // before it starts: `system_ssh_host_keys.rs`).
    let line = with("/home/${USER}/id_rsa");
    assert!(
        !line.contains("-i ") && !line.contains("IdentitiesOnly"),
        "{line}"
    );
}

/// The client starts in the private folder, so a relative key file from
/// the profile is made absolute against the app's working directory, the
/// one an SSH session reads it from.
#[test]
fn a_relative_key_file_is_given_against_the_apps_working_directory() {
    let target = system_ssh_target(
        None,
        &SystemSshHost {
            identity_file: Some(Path::new("keys").join("id_rsa")),
            agent_key: None,
            ..host(Some("admin"))
        },
        Vec::new(),
        &current_client(),
    );
    let expected = std::env::current_dir().unwrap().join("keys").join("id_rsa");
    assert_eq!(
        target.host.identity_file.as_deref(),
        Some(expected.as_path())
    );
    let args = command(&target).args;
    let at = args.iter().position(|arg| arg == "-i").expect("no -i");
    assert_eq!(Path::new(&args[at + 1]), expected);
}

/// What fetches the device's key tries no login and uses no agent or
/// identity: it can only write the key it was shown into its own file.
#[test]
fn the_key_fetch_logs_in_with_nothing() {
    let target = system_ssh_target(
        None,
        &SystemSshHost {
            identity_file: Some("/home/me/id_rsa".into()),
            agent_key: None,
            ..host(Some("admin"))
        },
        Vec::new(),
        &current_client(),
    )
    .scan_command(Path::new(PRIVATE));
    assert_eq!(target.folder.as_deref(), Some(Path::new(PRIVATE)));
    assert_eq!(&target.args[..2], ["-F", "none"]);
    let line = target.args.join(" ");
    for expected in [
        &format!("-o UserKnownHostsFile={SCANNED_FILE} "),
        "-o StrictHostKeyChecking=no",
        "-o BatchMode=yes",
        "-o PasswordAuthentication=no",
        "-o KbdInteractiveAuthentication=no",
        "-o PubkeyAuthentication=no",
        "-o IdentitiesOnly=yes",
        &format!("-o IdentityFile={NO_IDENTITY_FILE} "),
        "-o IgnoreUnknown=IdentityAgent -o",
        "-o IdentityAgent=none",
        "-o ConnectTimeout=10",
        "-T -N -p 2222 -l admin -- 10.0.0.7",
    ] {
        assert!(line.contains(expected), "{expected}: {line}");
    }
    assert!(!line.contains("id_rsa"), "{line}");
    // `IgnoreUnknown` must come first to cover `IdentityAgent`.
    assert!(line.find("IgnoreUnknown") < line.find("IdentityAgent=none"));
}

/// Every host can be reached: a name the known-hosts file or the client's
/// option parsing could misread gets a fixed alias, and the alias and the
/// host argument are both the trimmed name.
#[test]
fn any_host_name_gets_an_alias_the_client_reads_whole() {
    assert_eq!(host_key_alias(" R1.Example.net "), "r1.example.net");
    assert_eq!(host_key_alias("fe80::1"), "fe80::1");
    assert_eq!(host_key_alias("bücher.example"), "bücher.example");
    for odd in [
        "",
        "fe80::1%eth0",
        "a,b",
        "a b",
        "*",
        "-oProxyCommand=x",
        "a\"b",
        "o'brien",
        "${HOME}",
        "[a]:22",
        "#a",
    ] {
        assert_eq!(host_key_alias(odd), FALLBACK_HOST_KEY_ALIAS, "{odd}");
    }
    let target = system_ssh_target(
        None,
        &SystemSshHost {
            host: "  fe80::1%eth0 ".into(),
            port: 22,
            username: None,
            identity_file: None,
            agent_key: None,
            jumps: None,
        },
        Vec::new(),
        &current_client(),
    );
    let command = target.command(Path::new(PRIVATE));
    assert_eq!(
        &command.args[command.args.len() - 2..],
        ["--", "fe80::1%eth0"]
    );
    assert!(command
        .args
        .contains(&format!("HostKeyAlias={FALLBACK_HOST_KEY_ALIAS}")));
}

#[test]
fn it_leaves_the_user_to_the_client_when_none_is_given() {
    let target = command(&system_ssh_target(
        None,
        &host(None),
        Vec::new(),
        &current_client(),
    ));
    assert!(!target.args.iter().any(|arg| arg == "-l"));
}

fn on_path(program: &str) -> bool {
    let names = [program.to_owned(), format!("{program}.exe")];
    std::env::var_os("PATH")
        .map(|path| {
            std::env::split_paths(&path)
                .any(|folder| names.iter().any(|name| folder.join(name).is_file()))
        })
        .unwrap_or(false)
}

/// The real client reads the core's arguments for a made-up host: `-G`
/// prints the configuration and connects to nothing (no agent, no network).
/// A client that refuses an option exits with 255. Both commands, started
/// in folders whose names the client's option splitting would take apart
/// (a quote, `${...}`, `%`, a space) and with such a key file: the files
/// it is given are read whole.
#[tokio::test]
async fn the_installed_client_accepts_the_arguments() {
    let mut programs: Vec<String> = Vec::new();
    if on_path("ssh") {
        programs.push(SYSTEM_SSH_PROGRAM.into());
    }
    if cfg!(windows) {
        let windows = Path::new(r"C:\Windows\System32\OpenSSH\ssh.exe");
        if windows.is_file() {
            programs.push(windows.to_string_lossy().into_owned());
        }
    }
    if programs.is_empty() {
        eprintln!("skipped: no ssh client on the PATH");
        return;
    }
    let parent = tempfile::TempDir::new().unwrap();
    let folders: Vec<PathBuf> = ["O'Brien", "a ${HOME} $USER 100% b", "100% plain"]
        .into_iter()
        .map(|name| {
            let folder = parent.path().join(name);
            std::fs::create_dir(&folder).unwrap();
            folder
        })
        .collect();
    for program in programs {
        let client = ask_client_algorithms(Some(&program)).await;
        assert!(client.kex.is_some(), "{program} could not be asked");
        for folder in &folders {
            let system = system_ssh_target(
                Some(&program),
                &SystemSshHost {
                    // A key file whose name has a quote is left out here:
                    // Git's MSYS client, on Windows, reads a quote in any
                    // argument as quoting (a known limit for it alone).
                    identity_file: Some(folders[2].join("id_rsa")),
                    agent_key: None,
                    ..host(Some("admin"))
                },
                Vec::new(),
                &client,
            );
            for (target, file) in [
                (system.command(folder), KNOWN_HOSTS_FILE),
                (system.scan_command(folder), SCANNED_FILE),
            ] {
                let output = std::process::Command::new(&target.program)
                    .arg("-G")
                    .args(&target.args)
                    .current_dir(target.folder.as_ref().unwrap())
                    .stdin(std::process::Stdio::null())
                    .output()
                    .unwrap();
                assert!(
                    output.status.success(),
                    "{program} in {folder:?} refused {:?}: {}",
                    target.args,
                    String::from_utf8_lossy(&output.stderr)
                );
                let shown = String::from_utf8_lossy(&output.stdout).to_lowercase();
                assert!(
                    shown.contains(&format!("userknownhostsfile {}", file.to_lowercase())),
                    "{shown}"
                );
                assert!(shown.contains("stricthostkeychecking"), "{shown}");
            }
        }
    }
}

#[cfg(unix)]
#[tokio::test]
async fn the_client_is_started_in_a_local_session_with_those_arguments() {
    use std::os::unix::fs::PermissionsExt;
    use std::time::Duration;

    use enodix_core::session::{
        SessionEvent, SessionManager, SessionState, SessionTarget, TerminalSize,
    };
    use support::{known_hosts, next_state};
    use tempfile::TempDir;

    let folder = TempDir::new().unwrap();
    let script = folder.path().join("fake-ssh");
    std::fs::write(&script, "#!/bin/sh\nprintf 'ARGS:%s\\n' \"$*\"\n").unwrap();
    std::fs::set_permissions(&script, std::fs::Permissions::from_mode(0o755)).unwrap();

    let target = system_ssh_target(
        script.to_str(),
        &host(Some("admin")),
        Vec::new(),
        &current_client(),
    )
    .command(folder.path());
    let manager = SessionManager::new(known_hosts());
    let (_id, mut events) = manager.open(
        SessionTarget::Local(target),
        TerminalSize {
            cols: 200,
            rows: 24,
        },
    );
    assert_eq!(next_state(&mut events).await, SessionState::Connecting);
    assert_eq!(next_state(&mut events).await, SessionState::Connected);

    let mut received = Vec::new();
    // Far longer than a program takes to start: on a busy machine that takes
    // seconds (#255).
    tokio::time::timeout(Duration::from_secs(60), async {
        while !String::from_utf8_lossy(&received).contains("-- 10.0.0.7") {
            match events.next().await {
                Some(SessionEvent::Output(bytes)) => {
                    events.acknowledge(bytes.len());
                    received.extend_from_slice(&bytes);
                }
                other => panic!("expected output, got {other:?}"),
            }
        }
    })
    .await
    .expect("the client's arguments never arrived");
    let text = String::from_utf8_lossy(&received);
    assert!(text.contains("ARGS:-F none -o KexAlgorithms=+"), "{text}");
    assert!(text.contains("-p 2222 -l admin -- 10.0.0.7"), "{text}");
}
