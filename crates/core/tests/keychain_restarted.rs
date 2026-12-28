//! The Secret Service started again while the app runs (an update of the
//! desktop's keyring, one that crashed): the sessions of the one before are
//! gone, and the app connects to the new one by itself.
//!
//! Nothing here reaches the user's keyring: the test starts a bus of its
//! own, where no service can be started, and answers on it as a Secret
//! Service that holds one secret. It is the only test in this binary, as
//! the bus is set for the whole process. Skipped, saying so, without
//! `dbus-daemon`.
#![cfg(target_os = "linux")]

use std::collections::HashMap;
use std::io::{BufRead, BufReader};
use std::process::{Child, Command, Stdio};
use std::sync::{mpsc, Mutex};

use enodix_core::credentials::{CredentialStore, KeychainStore, SecretValue};
use futures::StreamExt;
use zbus::message::Type;
use zbus::{MessageStream, ObjectPath, Variant};
use zruntime::block_on;

const SCOPE: &str = "/enodix-test/restarted";
const COLLECTION: &str = "/org/freedesktop/secrets/collection/test";
const ITEM: &str = "/org/freedesktop/secrets/collection/test/1";

/// `{"scope":"/enodix-test/restarted","name":"token","value":"s3cret"}` as a
/// session encrypts it whose service gave 1 as its public key: the shared
/// secret is then 1 too, so the key is always the same. The IV is all zeros.
const SECRET: &str = "6fc1d4e38d25bf89bcf85ced8b96f6699e3f51520f3515be5b59a607ff77bd04b98f70d96cf506bafaf266c165dea403454bbc4b44c7a06d86457d26d21d44d89192f9ecb5fa718149d41cf06add17a7";

/// What the item holds: its IV and its bytes.
static KEPT: Mutex<Option<(Vec<u8>, Vec<u8>)>> = Mutex::new(None);

struct Bus {
    daemon: Child,
    address: String,
}

impl Bus {
    fn start(folder: &std::path::Path) -> Option<Self> {
        let config = folder.join("bus.conf");
        std::fs::write(
            &config,
            format!(
                "<busconfig><listen>unix:path={}</listen>\
                 <policy context=\"default\"><allow send_destination=\"*\"/>\
                 <allow eavesdrop=\"true\"/><allow own=\"*\"/></policy></busconfig>",
                folder.join("bus").display()
            ),
        )
        .unwrap();
        let mut daemon = Command::new("dbus-daemon")
            .arg(format!("--config-file={}", config.display()))
            .args(["--nofork", "--print-address=1"])
            .stdout(Stdio::piped())
            .spawn()
            .ok()?;
        let mut address = String::new();
        BufReader::new(daemon.stdout.take().unwrap())
            .read_line(&mut address)
            .unwrap();
        Some(Self {
            daemon,
            address: address.trim().to_owned(),
        })
    }
}

impl Drop for Bus {
    fn drop(&mut self) {
        let _ = self.daemon.kill();
        let _ = self.daemon.wait();
    }
}

/// A Secret Service on `bus`, answering on a thread of its own.
struct Service {
    connection: zbus::Connection,
    answering: std::thread::JoinHandle<()>,
}

impl Service {
    /// Started; `session` names its sessions, which no other one knows.
    fn start(bus: &str, session: &'static str) -> Self {
        let connection = block_on(async {
            zbus::connection::Builder::address(bus)
                .build()
                .await
                .unwrap()
        });
        let (ready, started) = mpsc::channel();
        let answering = {
            let connection = connection.clone();
            std::thread::spawn(move || {
                block_on(async {
                    let mut calls = MessageStream::from(&connection);
                    connection
                        .request_name("org.freedesktop.secrets")
                        .await
                        .unwrap();
                    ready.send(()).unwrap();
                    while let Some(Ok(call)) = calls.next().await {
                        if call.message_type() == Type::MethodCall
                            && answer(&connection, &call, session).await.is_err()
                        {
                            break;
                        }
                    }
                });
            })
        };
        started.recv().unwrap();
        Self {
            connection,
            answering,
        }
    }

    fn stop(self) {
        block_on(self.connection.close()).unwrap();
        self.answering.join().unwrap();
    }
}

async fn answer(
    connection: &zbus::Connection,
    call: &zbus::Message,
    session: &str,
) -> zbus::Result<()> {
    let header = call.header();
    let path = |path: &'static str| ObjectPath::try_from(path).unwrap();
    let own = ObjectPath::try_from(session).unwrap();
    match header.member().unwrap().as_str() {
        "OpenSession" => {
            let key = Variant::from(vec![1u8]);
            connection.reply(&header, &(key, own)).await
        }
        "ReadAlias" => connection.reply(&header, &path(COLLECTION)).await,
        "SearchItems" => {
            let none: Vec<ObjectPath<'_>> = Vec::new();
            connection.reply(&header, &(vec![path(ITEM)], none)).await
        }
        "Get" => {
            let body = call.body();
            let (_, property): (&str, &str) = body.deserialize()?;
            let value = if property == "Locked" {
                Variant::from(false)
            } else {
                Variant::from(HashMap::from([("application", "enodix-core")]))
            };
            connection.reply(&header, &value).await
        }
        "GetSecret" => {
            let body = call.body();
            let with: ObjectPath<'_> = body.deserialize()?;
            if with != own {
                return connection
                    .reply_error(
                        &header,
                        "org.freedesktop.Secret.Error.NoSession",
                        &"The session does not exist",
                    )
                    .await;
            }
            let kept = KEPT.lock().unwrap().clone();
            let (iv, value) = kept.unwrap_or_else(|| {
                let first = (0..SECRET.len())
                    .step_by(2)
                    .map(|at| u8::from_str_radix(&SECRET[at..at + 2], 16).unwrap())
                    .collect();
                (vec![0u8; 16], first)
            });
            connection
                .reply(&header, &((own, iv, value, "text/plain"),))
                .await
        }
        "SetSecret" => {
            let body = call.body();
            let ((with, iv, value, _),): ((ObjectPath<'_>, Vec<u8>, Vec<u8>, String),) =
                body.deserialize()?;
            if with != own {
                return connection
                    .reply_error(
                        &header,
                        "org.freedesktop.Secret.Error.NoSession",
                        &"The session does not exist",
                    )
                    .await;
            }
            *KEPT.lock().unwrap() = Some((iv, value));
            connection.reply(&header, &()).await
        }
        other => {
            connection
                .reply_error(
                    &header,
                    "org.freedesktop.DBus.Error.UnknownMethod",
                    &format!("no {other} here"),
                )
                .await
        }
    }
}

#[test]
fn a_secret_service_started_again_is_used_at_once() {
    let folder = tempfile::TempDir::new().unwrap();
    let Some(bus) = Bus::start(folder.path()) else {
        eprintln!("skipped: no dbus-daemon to run");
        return;
    };
    std::env::set_var("DBUS_SESSION_BUS_ADDRESS", &bus.address);
    let store = KeychainStore::new("enodix-test-restarted");
    let read = || {
        store
            .get_secret(SCOPE, "token")
            .map(|secret| secret.map(|secret| secret.expose().to_owned()))
    };

    let first = Service::start(&bus.address, "/org/freedesktop/secrets/session/first");
    assert_eq!(read().unwrap().as_deref(), Some("s3cret"));

    first.stop();
    let second = Service::start(&bus.address, "/org/freedesktop/secrets/session/second");
    assert_eq!(read().unwrap().as_deref(), Some("s3cret"));
    second.stop();
    // A change is asked of the new one too, the first time.
    let third = Service::start(&bus.address, "/org/freedesktop/secrets/session/third");
    store
        .put_secret(SCOPE, "token", &SecretValue::new("changed"))
        .unwrap();
    assert_eq!(read().unwrap().as_deref(), Some("changed"));
    third.stop();
}
