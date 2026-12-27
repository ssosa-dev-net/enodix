//! Runs the session test harness's SSH server standalone, so the app can be
//! tried by hand without a real device:
//!
//! ```text
//! cargo run -p enodix-core --example test_ssh_server -- 2222 [--agent <pipe or socket>] [--old-device <port>] [--old-router] [--telnet <port>] [--telnet-tls <port>] [--telnet-tls-ca <port> <CA file>] [--device <port>] [--credential-agent <data folder> <workspace id>] [--sftp <folder>] [--sftp-space <free> <total>] [--scp-only <port> <folder>] [--banner <port>] [--unsupported-device <port>] [--small-group-device <port>] [--encrypted-key <file>] [--named-key-agent <pipe or socket>] [--keys-tried <file>]
//! ```
//!
//! Port 0 (for any of them) takes a free one; the lines printed name it.
//!
//! Then quick-connect to 127.0.0.1 on that port with the printed login.
//! The user `engineer-otp` logs in with the same password, then a one-time
//! code (keyboard-interactive). With `--agent`, an SSH agent holding a key
//! the server accepts also listens at the given named pipe (Windows) or
//! Unix socket: point `SSH_AUTH_SOCK` at it to log in with an agent
//! profile. With `--old-device`, a second server with the same login
//! listens on the given port, restricted to an old device's algorithms
//! (`support::algorithms::old_device`): it is reached only with the
//! legacy-crypto switch on; with `--old-router`, one so restricted whose shell
//! runs in device mode (see `--device`) listens on a free port, and its host key
//! is printed too (#667). With `--telnet`, the in-process telnet server
//! (`tests/support/telnet.rs`, same username and password, asked for in
//! the terminal) listens on the given port; with `--telnet-tls`, the same
//! device over TLS (#133), with a self-signed certificate made at start
//! (for 127.0.0.1 and localhost), whose fingerprint it prints; with
//! `--telnet-tls-ca`, the same device over TLS on another port, its
//! certificate signed by a certificate authority made at start, whose
//! certificate it writes to the CA file given (PEM). With `--device`, a server with
//! the same login whose shell runs in device mode as `lab-r1` (prompt
//! `lab-r1# `, for jobs: the built-in `frr` platform's prompt matches it)
//! listens on the given port; asked as an IOS device is, it tells of one
//! LLDP neighbour, `lab-leaf1`. With `--credential-agent`, the app's
//! credential agent (`enodix_core::credentials::AgentServer`) serves the
//! data folder from memory, as a running app would, with test profiles
//! for the workspace id: `lab` (password, with an enable secret), `keys`
//! (the `--device` server's client key, written into the data folder with
//! a passphrase; without `--device`, the first server's) and `agent`, and
//! the secret `netbox-token`. It prints them, secrets included, as one
//! JSON line after `credential agent: `, for the Python bridge's tests
//! (`python/tests`). Its "user" says yes to every question the agent asks,
//! and writes a line for each into `agent-questions.txt` in the data folder,
//! so that a test can tell how often the user was asked. It also prints
//! each server's host key (`host key: `,
//! `device host key: `), for tests that trust them as the app would. With
//! `--sftp`, the first server and the `--device` server serve the folder
//! (created if missing) over SFTP, as `/` (`tests/support/sftp.rs`); without
//! it they refuse the subsystem, as a device without SFTP. With
//! `--scp-only`, a server with the same logins (`engineer-otp`'s one-time
//! code included, which the smoke test answers per transfer) listens on
//! the given port,
//! has no SFTP the way IOS-XE has none (it accepts the subsystem, closes
//! the channel and then the whole connection) and serves the folder
//! (created if missing) over SCP, as `/` (`tests/support/scp.rs`); it
//! answers `dir flash:` and `dir flash:/images` as IOS-XE does, the second
//! with a line the app does not know ([`DIR_ANSWERS`], #689). With
//! `--banner`, a server with the same logins that sends [`LOGIN_BANNER`]
//! before the login (an SSH login banner, #134) listens on the given port.
//! With `--unsupported-device`, a stand-in device that offers only
//! algorithms the app does not support (`hmac-md5` and `hmac-md5-96` as
//! its MACs, `support::algorithms::FakeDevice`) listens on the given port:
//! it sends its key exchange offer, so the app's failure card offers the
//! system's ssh client. To that client it presents an RSA host key and
//! nothing valid after it, so the tab asks about the key (#129) and the
//! client never logs in.
//! With `--encrypted-key`, the first server's client key is written to the
//! file, encrypted with the passphrase `key phrase` (#121).
//! With `--named-key-agent`, an SSH agent at the given named pipe or Unix
//! socket holds two keys (#262), listed in no fixed order: a key no server
//! accepts and the client key of the `--device` server (else the first
//! server's). The
//! credential agent's profiles `agent-only` (that key's fingerprint, only
//! this key), `agent-first` (its fingerprint without `SHA256:`, first) and
//! `agent-decoy` (the decoy's fingerprint, only this key) name them. With `--keys-tried`, the fingerprints of the keys
//! clients tried on that same server are written to the file, one per
//! line, each time one more is tried.
//! With `--small-group-device`, a server with the same logins that does
//! only the Diffie-Hellman group exchange and sends a 1024-bit group
//! listens on the given port: the app refuses the group even with the
//! legacy-crypto switch on, and its failure card says so (#83).
//! The shells behind them are
//! scripted; see `tests/support/mod.rs` and `tests/support/telnet.rs` for
//! their commands.

#[path = "../tests/support/mod.rs"]
mod support;

/// What the `--banner` server sends before the login, with bare line ends
/// as devices send it.
const LOGIN_BANNER: &str = "AUTHORIZED ACCESS ONLY
This is the test server's login banner.
";

/// The hostname of the `--device` server's shell.
const DEVICE_HOSTNAME: &str = "lab-r1";
/// Its interfaces, as an IOS device lists them.
const INTERFACES: &str = "\
Interface              IP-Address      OK? Method Status                Protocol
GigabitEthernet10      unassigned      YES unset  administratively down down
GigabitEthernet2       192.0.2.1       YES manual up                    up
";
/// What it hears over LLDP, asked as an IOS device is.
const LLDP_NEIGHBOUR: &str = "\
------------------------------------------------
Local Intf: Gi1
Chassis id: 001c.7300.aa01
Port id: Ethernet3
Port Description: to-lab-r1
System Name: lab-leaf1.example

System Description:
Arista Networks EOS version 4.36.0.1F running on an Arista cEOSLab

Time remaining: 97 seconds
System Capabilities: B,R
Enabled Capabilities: B,R
Management Addresses:
    IP: 192.0.2.41

Total entries displayed: 1
";

fn usage() -> ! {
    eprintln!(
        "usage: test_ssh_server [port] [--agent <pipe or socket>] [--old-device <port>] [--old-router] [--telnet <port>] [--telnet-tls <port>] [--telnet-tls-ca <port> <CA file>] [--device <port>] [--credential-agent <data folder> <workspace id>] [--sftp <folder>] [--sftp-space <free> <total>] [--scp-only <port> <folder>] [--banner <port>] [--unsupported-device <port>] [--small-group-device <port>] [--encrypted-key <file>] [--named-key-agent <pipe or socket>] [--keys-tried <file>]"
    );
    std::process::exit(2);
}

/// What `dir` prints on the `--scp-only` device.
const DIR_ANSWERS: [(&str, &str); 2] = [
    (
        "dir flash:",
        "Directory of flash:/\r\n\r\n   11  drwx             4096   Nov 25 2026 19:02:11 +00:00  images\r\n   12  -rw-               21   Dec 25 2026 21:40:59 +00:00  crash.txt\r\n\r\n7897796608 bytes total (6785331200 bytes free)\r\n",
    ),
    (
        "dir flash:/images",
        "Directory of flash:/images/\r\n\r\na line of a kind the app does not know\r\n\r\n7897796608 bytes total (6785331200 bytes free)\r\n",
    ),
];

#[tokio::main]
async fn main() {
    let mut port = 2222;
    let mut agent_path = None;
    let mut old_device_port = None;
    let mut wants_old_router = false;
    let mut telnet_port = None;
    let mut telnet_tls_port = None;
    let mut telnet_tls_ca: Option<(u16, std::path::PathBuf)> = None;
    let mut device_port = None;
    let mut credential_agent = None;
    let mut sftp_folder = None;
    let mut sftp_space = None;
    let mut scp_only = None;
    let mut banner_port = None;
    let mut unsupported_port = None;
    let mut small_group_port = None;
    let mut encrypted_key = None;
    let mut named_key_agent: Option<String> = None;
    let mut keys_tried_file: Option<std::path::PathBuf> = None;
    let mut args = std::env::args().skip(1);
    while let Some(arg) = args.next() {
        if arg == "--named-key-agent" {
            named_key_agent = Some(args.next().unwrap_or_else(|| usage()));
        } else if arg == "--keys-tried" {
            keys_tried_file = Some(args.next().unwrap_or_else(|| usage()).into());
        } else if arg == "--agent" {
            agent_path = Some(args.next().unwrap_or_else(|| usage()));
        } else if arg == "--old-device" {
            let port = args.next().unwrap_or_else(|| usage());
            old_device_port = Some(port.parse().unwrap_or_else(|_| usage()));
        } else if arg == "--old-router" {
            wants_old_router = true;
        } else if arg == "--device" {
            let port = args.next().unwrap_or_else(|| usage());
            device_port = Some(port.parse().unwrap_or_else(|_| usage()));
        } else if arg == "--credential-agent" {
            let folder = args.next().unwrap_or_else(|| usage());
            let scope = args.next().unwrap_or_else(|| usage());
            credential_agent = Some((std::path::PathBuf::from(folder), scope));
        } else if arg == "--sftp" {
            let folder = args.next().unwrap_or_else(|| usage());
            sftp_folder = Some(std::path::PathBuf::from(folder));
        } else if arg == "--sftp-space" {
            let mut bytes = || -> u64 {
                args.next()
                    .and_then(|bytes| bytes.parse().ok())
                    .unwrap_or_else(|| usage())
            };
            sftp_space = Some((bytes(), bytes()));
        } else if arg == "--scp-only" {
            let port: u16 = args
                .next()
                .and_then(|port| port.parse().ok())
                .unwrap_or_else(|| usage());
            let folder = args.next().unwrap_or_else(|| usage());
            scp_only = Some((port, std::path::PathBuf::from(folder)));
        } else if arg == "--banner" {
            let port = args.next().unwrap_or_else(|| usage());
            banner_port = Some(port.parse().unwrap_or_else(|_| usage()));
        } else if arg == "--unsupported-device" {
            let port = args.next().unwrap_or_else(|| usage());
            unsupported_port = Some(port.parse().unwrap_or_else(|_| usage()));
        } else if arg == "--encrypted-key" {
            encrypted_key = Some(args.next().unwrap_or_else(|| usage()));
        } else if arg == "--small-group-device" {
            let port = args.next().unwrap_or_else(|| usage());
            small_group_port = Some(port.parse().unwrap_or_else(|_| usage()));
        } else if arg == "--telnet" {
            let port = args.next().unwrap_or_else(|| usage());
            telnet_port = Some(port.parse().unwrap_or_else(|_| usage()));
        } else if arg == "--telnet-tls" {
            let port = args.next().unwrap_or_else(|| usage());
            telnet_tls_port = Some(port.parse().unwrap_or_else(|_| usage()));
        } else if arg == "--telnet-tls-ca" {
            let port = args.next().unwrap_or_else(|| usage());
            let file = args.next().unwrap_or_else(|| usage());
            telnet_tls_ca = Some((port.parse().unwrap_or_else(|_| usage()), file.into()));
        } else {
            port = arg.parse().unwrap_or_else(|_| usage());
        }
    }
    let server = support::TestSshServer::start_on(port).await;
    if let Some(file) = &encrypted_key {
        server.write_client_key(std::path::Path::new(file), Some(KEY_PASSPHRASE));
        println!("encrypted key: {file} (passphrase {KEY_PASSPHRASE})");
    }
    let old_device = match old_device_port {
        Some(port) => Some(
            support::TestSshServer::start_on_with_algorithms(
                port,
                support::algorithms::old_device(),
            )
            .await,
        ),
        None => None,
    };
    let old_router = if wants_old_router {
        let algorithms = support::algorithms::old_device();
        let hostname = DEVICE_HOSTNAME;
        Some(support::TestSshServer::start_device_with_algorithms(hostname, algorithms).await)
    } else {
        None
    };
    let device = match device_port {
        Some(port) => Some(support::TestSshServer::start_device_on(port, DEVICE_HOSTNAME).await),
        None => None,
    };
    // One neighbour over LLDP and none over CDP, as an IOS device tells it.
    if let Some(device) = &device {
        device.set_answer("show lldp", LLDP_NEIGHBOUR);
        device.set_answer("show cdp", "% CDP is not enabled\n");
        device.set_answer("sh ip int", INTERFACES);
    }
    if let Some(folder) = &sftp_folder {
        std::fs::create_dir_all(folder).expect("the SFTP folder can be created");
        server.serve_sftp(folder);
        // A checksum command (`bash sha256sum /x`, `verify /md5 x`,
        // `md5sum x`) is answered for the files in the folder, as a
        // device answers it (#166).
        server.serve_checksums(
            folder,
            support::checksum::Answer::Correct(support::checksum::Format::Coreutils),
        );
        if let Some(device) = &device {
            device.serve_sftp(folder);
        }
        // The free and total bytes the SFTP side reports (statvfs, #167).
        if let Some((free, total)) = sftp_space {
            server.sftp_quirks().report_space(free, total);
            if let Some(device) = &device {
                device.sftp_quirks().report_space(free, total);
            }
        }
        println!("sftp folder: {}", folder.display());
    }
    let scp_only = match scp_only {
        Some((port, folder)) => {
            std::fs::create_dir_all(&folder).expect("the SCP folder can be created");
            let scp = support::TestSshServer::start_on(port).await;
            scp.serve_scp(&folder);
            // As IOS-XE: the SFTP channel is closed, and the connection
            // with it.
            scp.close_sftp_and_hang_up();
            for (command, answer) in DIR_ANSWERS {
                scp.answer_command(command, answer);
            }
            Some(scp)
        }
        None => None,
    };
    let banner = match banner_port {
        Some(port) => {
            let banner = support::TestSshServer::start_on(port).await;
            banner.quirks().auth_banner(LOGIN_BANNER);
            Some(banner)
        }
        None => None,
    };
    let unsupported = match unsupported_port {
        // It presents an RSA key to a client that gets that far (the
        // system's ssh, #129), so that its host key is asked about.
        Some(port) => {
            let key = russh::keys::load_secret_key(support::rsa_client_key(), None).unwrap_or_else(
                |error| {
                    eprintln!("cannot read the stand-in's key: {error}");
                    std::process::exit(1);
                },
            );
            Some(
                support::algorithms::FakeDevice::start_presenting_on(
                    port,
                    md5_only(),
                    key.public_key(),
                )
                .await,
            )
        }
        None => None,
    };
    let small_group = match small_group_port {
        Some(port) => {
            let preferred = russh::Preferred {
                kex: vec![russh::kex::DH_GEX_SHA256, russh::kex::DH_GEX_SHA1].into(),
                ..russh::Preferred::default()
            };
            let device = support::TestSshServer::start_on_with_algorithms(port, preferred).await;
            device
                .quirks()
                .send_group(russh::kex::dh::groups::DH_GROUP1);
            Some(device)
        }
        None => None,
    };
    let telnet = match telnet_port {
        Some(port) => Some(
            support::telnet::TestTelnetServer::start_on(port, support::telnet::EchoMode::Remote)
                .await,
        ),
        None => None,
    };
    let telnet_tls = match telnet_tls_port {
        Some(port) => {
            let identity = support::tls::self_signed(&support::tls::DEVICE_NAMES);
            let server =
                support::telnet::TestTelnetServer::start_tls_on(port, identity.acceptor()).await;
            Some((server, identity.fingerprint()))
        }
        None => None,
    };
    let telnet_tls_ca = match telnet_tls_ca {
        Some((port, file)) => {
            let authority = support::tls::Authority::new("enodix smoke lab CA");
            authority.write_to(&file);
            let identity = authority.device(&support::tls::DEVICE_NAMES, &[]);
            let server =
                support::telnet::TestTelnetServer::start_tls_on(port, identity.acceptor()).await;
            Some((server, file))
        }
        None => None,
    };
    let _agent = match agent_path {
        Some(path) => {
            let agent = support::agent::TestAgent::start_at(
                path.clone().into(),
                &[server.client_key().clone()],
            )
            .await;
            if agent.is_none() {
                eprintln!("something already listens at {path}");
                std::process::exit(1);
            }
            agent
        }
        None => None,
    };
    // The key no server accepts, which `--named-key-agent` holds too.
    let decoy = russh::keys::PrivateKey::random(&mut rand::rng(), russh::keys::Algorithm::Ed25519)
        .expect("a new key");
    let accepting = device.as_ref().unwrap_or(&server);
    let _named_key_agent = match named_key_agent {
        Some(path) => {
            let accepted = accepting.client_key().clone();
            let agent = support::agent::TestAgent::start_at(
                path.clone().into(),
                &[decoy.clone(), accepted],
            )
            .await;
            if agent.is_none() {
                eprintln!("something already listens at {path}");
                std::process::exit(1);
            }
            agent
        }
        None => None,
    };
    let _credential_agent = credential_agent
        .map(|(folder, scope)| serve_credentials(&folder, &scope, accepting, decoy.public_key()));
    println!(
        "test SSH server listening on 127.0.0.1:{} (username {:?} or {:?}, password {:?}, code {:?})",
        server.port(),
        support::USERNAME,
        support::OTP_USERNAME,
        support::PASSWORD,
        support::ONE_TIME_CODE,
    );
    // So that a test can trust them, as the app would have.
    println!(
        "host key: {}",
        server.host_key().to_openssh().unwrap_or_default()
    );
    if let Some(old_router) = &old_router {
        println!(
            "old router host key: {}",
            old_router.host_key().to_openssh().unwrap()
        );
        println!("old router listening on 127.0.0.1:{}", old_router.port());
    }
    if let Some(device) = &device {
        println!(
            "device host key: {}",
            device.host_key().to_openssh().unwrap_or_default()
        );
    }
    if let Some(old_device) = &old_device {
        println!(
            "old device (legacy algorithms only) listening on 127.0.0.1:{}",
            old_device.port()
        );
    }
    if let Some(device) = &device {
        println!(
            "device {DEVICE_HOSTNAME} (device-mode shell) listening on 127.0.0.1:{}",
            device.port()
        );
    }
    if let Some(scp) = &scp_only {
        println!("SCP-only device listening on 127.0.0.1:{}", scp.port());
    }
    if let Some(banner) = &banner {
        println!(
            "device with a login banner listening on 127.0.0.1:{}",
            banner.port()
        );
    }
    if let Some(unsupported) = &unsupported {
        println!(
            "device with unsupported algorithms only listening on 127.0.0.1:{}",
            unsupported.port()
        );
    }
    if let Some(small_group) = &small_group {
        println!(
            "device with a 1024-bit group exchange listening on 127.0.0.1:{}",
            small_group.port()
        );
    }
    if let Some(telnet) = &telnet {
        println!("telnet device listening on 127.0.0.1:{}", telnet.port());
    }
    if let Some((telnet, fingerprint)) = &telnet_tls {
        println!(
            "telnet device over TLS listening on 127.0.0.1:{} (certificate {fingerprint})",
            telnet.port()
        );
    }
    if let Some((telnet, file)) = &telnet_tls_ca {
        println!(
            "telnet device over TLS listening on 127.0.0.1:{} (its CA in {})",
            telnet.port(),
            file.display()
        );
    }
    match keys_tried_file {
        // Written whenever a client has tried one more key.
        Some(file) => {
            let mut written = None;
            loop {
                let tried = accepting.quirks().keys_tried();
                if written != Some(tried.len()) {
                    let text: String = tried.iter().map(|key| format!("{key}\n")).collect();
                    let next = file.with_extension("writing");
                    if std::fs::write(&next, text).is_ok() && std::fs::rename(&next, &file).is_ok()
                    {
                        written = Some(tried.len());
                    }
                }
                tokio::time::sleep(std::time::Duration::from_millis(20)).await;
            }
        }
        None => std::future::pending::<()>().await,
    }
}

/// What the `--unsupported-device` stand-in offers: legacy algorithms the
/// app would take with the switch on, but only MD5 MACs, which it lacks
/// even then (as `tests/legacy_crypto.rs`'s `md5_only_device`).
fn md5_only() -> support::algorithms::Offer {
    support::algorithms::Offer {
        kex: vec![
            "diffie-hellman-group14-sha1".into(),
            "diffie-hellman-group1-sha1".into(),
        ],
        host_key: vec!["ssh-rsa".into()],
        cipher: vec!["aes128-cbc".into(), "3des-cbc".into()],
        mac: vec!["hmac-md5".into(), "hmac-md5-96".into()],
    }
}

/// The passphrase of the `keys` profile's key file.
const KEY_PASSPHRASE: &str = "key phrase";
/// The `netbox-token` secret's value.
const SECRET_VALUE: &str = "t0ken-for-tests";

/// Serves test profiles for `scope` as the app's credential agent of the
/// data folder `folder`, and prints them as one JSON line.
fn serve_credentials(
    folder: &std::path::Path,
    scope: &str,
    server: &support::TestSshServer,
    decoy: &russh::keys::PublicKey,
) -> enodix_core::credentials::AgentServer {
    use enodix_core::credentials::{
        AgentEndpoint, AgentServer, CredentialProfile, CredentialStore, MemoryStore, ProfileAuth,
        SecretValue,
    };

    std::fs::create_dir_all(folder).unwrap_or_else(|error| {
        eprintln!("cannot create {}: {error}", folder.display());
        std::process::exit(1);
    });
    let key_file = folder.join("client_key");
    server.write_client_key(&key_file, Some(KEY_PASSPHRASE));
    let profiles = [
        CredentialProfile {
            name: "lab".into(),
            username: support::USERNAME.into(),
            auth: ProfileAuth::Password {
                password: support::PASSWORD.into(),
            },
            enable_secret: Some(support::ENABLE_SECRET.into()),
        },
        CredentialProfile {
            name: "keys".into(),
            username: support::USERNAME.into(),
            auth: ProfileAuth::PrivateKey {
                key_file: key_file.clone(),
                passphrase: Some(KEY_PASSPHRASE.into()),
            },
            enable_secret: None,
        },
        CredentialProfile {
            name: "agent".into(),
            username: support::USERNAME.into(),
            auth: ProfileAuth::Agent {
                key: None,
                only_this_key: false,
            },
            enable_secret: None,
        },
        // The keys `--named-key-agent` holds (#262).
        CredentialProfile {
            name: "agent-only".into(),
            username: support::USERNAME.into(),
            auth: ProfileAuth::Agent {
                key: Some(fingerprint(server.client_key().public_key())),
                only_this_key: true,
            },
            enable_secret: None,
        },
        CredentialProfile {
            name: "agent-first".into(),
            username: support::USERNAME.into(),
            auth: ProfileAuth::Agent {
                key: Some(
                    fingerprint(server.client_key().public_key())
                        .trim_start_matches("SHA256:")
                        .to_owned(),
                ),
                only_this_key: false,
            },
            enable_secret: None,
        },
        CredentialProfile {
            name: "agent-decoy".into(),
            username: support::USERNAME.into(),
            auth: ProfileAuth::Agent {
                key: Some(fingerprint(decoy)),
                only_this_key: true,
            },
            enable_secret: None,
        },
    ];
    let store = MemoryStore::new();
    for profile in &profiles {
        store.put(scope, profile).unwrap();
    }
    store
        .put_secret(scope, "netbox-token", &SecretValue::new(SECRET_VALUE))
        .unwrap();
    let agent = AgentServer::start(
        AgentEndpoint::for_data_folder(folder),
        std::sync::Arc::new(store),
        // The smoke's binary asks as a program outside a job: this test
        // server's "user" says yes to it at once.
        approving(scope, folder),
    )
    .unwrap_or_else(|error| {
        eprintln!("cannot serve credentials for {}: {error}", folder.display());
        std::process::exit(1);
    });
    let described = serde_json::json!({
        "data_folder": folder,
        "scope": scope,
        "profiles": profiles,
        "secrets": { "netbox-token": SECRET_VALUE },
    });
    println!("credential agent: {described}");
    agent
}

/// A key's `SHA256:` fingerprint, as the agent lists it.
fn fingerprint(key: &russh::keys::PublicKey) -> String {
    key.fingerprint(russh::keys::HashAlg::Sha256).to_string()
}

/// What the agent answers a program outside a job (this test) once the
/// user has said yes: here, the user always says yes at once (#95).
/// Each question is written as a line of `agent-questions.txt` in
/// `folder`.
fn approving(
    scope: &str,
    folder: &std::path::Path,
) -> std::sync::Arc<enodix_core::credentials::AgentAccess> {
    use std::io::Write;

    let access = enodix_core::credentials::AgentAccess::open_to(scope);
    let answering = std::sync::Arc::downgrade(&access);
    let log = folder.join("agent-questions.txt");
    access.on_question(move |question| {
        if let Ok(mut file) = std::fs::OpenOptions::new()
            .create(true)
            .append(true)
            .open(&log)
        {
            let _ = writeln!(file, "{} {}", question.id, question.name);
        }
        if let Some(access) = answering.upgrade() {
            access.answer_question(question.id, true);
        }
        true
    });
    access
}
