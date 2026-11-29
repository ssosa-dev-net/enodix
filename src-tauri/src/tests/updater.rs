//! The updater itself (#98): the real `tauri-plugin-updater`, as the shell
//! registers it (`updater_plugin`), on Tauri's mock runtime, against a
//! release server played by the tests' HTTP server. The fixtures in
//! `fixtures/updater/` are signed with a throwaway key made for them (its
//! private half was deleted; it signs nothing else): `new.bin` as 0.9.0,
//! `old.bin` as 0.6.0, `old-unversioned.bin` with no version, as a release
//! made before the Tauri CLI named it.
//!
//! What refuses a downgrade is the plugin, with the release build's
//! configuration (`requireSignedVersion`): an older signed installer
//! offered under a higher number, or one whose signature names no version,
//! is never installed. A configuration without that setting gets no
//! plugin from the shell at all.

use serde_json::{json, Value};
use tauri::test::{mock_builder, mock_context, noop_assets};
use tauri_plugin_updater::UpdaterExt;

use super::support::http::{Reply, TestHttpServer};
use crate::updater_plugin;

/// The release's platform as these tests name it, on every system (the
/// plugin would look for its own, `windows-x86_64` and the like).
const TARGET: &str = "enodix-test";

const FIXTURES: &str = concat!(env!("CARGO_MANIFEST_DIR"), "/src/tests/fixtures/updater");

fn fixture(name: &str) -> Vec<u8> {
    std::fs::read(format!("{FIXTURES}/{name}")).unwrap()
}

fn fixture_text(name: &str) -> String {
    String::from_utf8(fixture(name)).unwrap().trim().to_owned()
}

/// The updater's configuration as `scripts/release.mjs` writes it, with the
/// throwaway key.
fn release_config() -> Value {
    json!({
        "pubkey": fixture_text("throwaway.key.pub"),
        "endpoints": ["https://example.test/latest.json"],
        "requireSignedVersion": true,
        "windows": { "installMode": "passive" }
    })
}

/// What a check and a download (which verifies the signature) came to.
#[derive(Debug, PartialEq)]
enum Outcome {
    /// Downloaded, and its signature accepted for this version.
    Verified(String),
    Refused(String),
}

/// The running 0.8.1, with the plugin `updater_plugin` gives for `config`,
/// is offered `announced` by a release server that serves `served` with
/// the signature of `signed`.
async fn offered(config: Value, announced: &str, served: &str, signed: &str) -> Outcome {
    let plugin = updater_plugin(Some(&config)).expect("the release configuration installs");
    let mut context = mock_context(noop_assets());
    context.package_info_mut().version = "0.8.1".parse().unwrap();
    let mut config = config;
    // The tests' server speaks plain HTTP. Only here: the configuration
    // the shell was asked about above has no such setting (it would refuse
    // it).
    config["dangerousInsecureTransportProtocol"] = true.into();
    context
        .config_mut()
        .plugins
        .0
        .insert("updater".into(), config);
    let app = mock_builder().plugin(plugin).build(context).unwrap();

    let files = TestHttpServer::start(Reply::Status(200, fixture(served))).await;
    let release = json!({
        "version": announced,
        "platforms": {
            (TARGET): {
                "url": files.url(&format!("/{served}")),
                "signature": fixture_text(&format!("{signed}.sig")),
            }
        }
    });
    let server = TestHttpServer::serving(&release.to_string()).await;
    let update = app
        .updater_builder()
        .target(TARGET)
        .endpoints(vec![server.url("/latest.json").parse().unwrap()])
        .unwrap()
        .build()
        .unwrap()
        .check()
        .await
        .expect("the check works")
        .expect("a newer version is offered");
    match update.download(|_, _| {}, || {}).await {
        Ok(_) => Outcome::Verified(update.version.clone()),
        Err(error) => Outcome::Refused(error.to_string()),
    }
}

/// The genuine release: signed for the version announced.
#[tokio::test]
async fn a_release_signed_for_the_version_announced_is_accepted() {
    assert_eq!(
        offered(release_config(), "0.9.0", "new.bin", "new.bin").await,
        Outcome::Verified("0.9.0".into())
    );
}

/// An older signed installer offered under a higher number: refused, its
/// signature names 0.6.0.
#[tokio::test]
async fn an_older_release_offered_as_a_newer_one_is_refused() {
    let outcome = offered(release_config(), "0.9.0", "old.bin", "old.bin").await;
    assert!(
        matches!(&outcome, Outcome::Refused(why) if why.contains("0.6.0")),
        "{outcome:?}"
    );
}

/// A signature that names no version (a release signed before the Tauri
/// CLI named it), offered as 0.9.0: refused, as the version cannot be
/// told.
#[tokio::test]
async fn a_signature_that_names_no_version_is_refused() {
    let outcome = offered(
        release_config(),
        "0.9.0",
        "old-unversioned.bin",
        "old-unversioned.bin",
    )
    .await;
    assert!(matches!(outcome, Outcome::Refused(_)), "{outcome:?}");
}

/// The right signature on another file: refused.
#[tokio::test]
async fn another_file_under_a_genuine_signature_is_refused() {
    let outcome = offered(release_config(), "0.9.0", "old.bin", "new.bin").await;
    assert!(matches!(outcome, Outcome::Refused(_)), "{outcome:?}");
}

/// Why the shell gives no plugin without `requireSignedVersion`, nor with
/// a downgrade or a check turned off: such a plugin would install the
/// unversioned release above.
#[test]
fn a_configuration_that_could_install_a_downgrade_gets_no_updater() {
    for change in [
        |config: &mut Value| {
            config
                .as_object_mut()
                .unwrap()
                .remove("requireSignedVersion");
        },
        |config: &mut Value| config["requireSignedVersion"] = false.into(),
        |config: &mut Value| config["allowDowngrades"] = true.into(),
        |config: &mut Value| config["dangerousAcceptInvalidCerts"] = true.into(),
    ] {
        let mut config = release_config();
        change(&mut config);
        assert!(
            updater_plugin::<tauri::test::MockRuntime>(Some(&config)).is_none(),
            "{config}"
        );
    }
    assert!(updater_plugin::<tauri::test::MockRuntime>(None).is_none());
}

/// The same plugin with `requireSignedVersion` off (what the shell never
/// registers) takes the unversioned release: the setting is what refuses
/// it.
#[tokio::test]
async fn without_the_signed_version_required_the_plugin_would_take_it() {
    let mut config = release_config();
    config["requireSignedVersion"] = false.into();
    let mut context = mock_context(noop_assets());
    context.package_info_mut().version = "0.8.1".parse().unwrap();
    config["dangerousInsecureTransportProtocol"] = true.into();
    context
        .config_mut()
        .plugins
        .0
        .insert("updater".into(), config);
    let app = mock_builder()
        .plugin(tauri_plugin_updater::Builder::new().build())
        .build(context)
        .unwrap();
    let files = TestHttpServer::start(Reply::Status(200, fixture("old-unversioned.bin"))).await;
    let release = json!({
        "version": "0.9.0",
        "platforms": {
            (TARGET): {
                "url": files.url("/old-unversioned.bin"),
                "signature": fixture_text("old-unversioned.bin.sig"),
            }
        }
    });
    let server = TestHttpServer::serving(&release.to_string()).await;
    let update = app
        .updater_builder()
        .target(TARGET)
        .endpoints(vec![server.url("/latest.json").parse().unwrap()])
        .unwrap()
        .build()
        .unwrap()
        .check()
        .await
        .unwrap()
        .unwrap();
    assert!(update.download(|_, _| {}, || {}).await.is_ok());
}
