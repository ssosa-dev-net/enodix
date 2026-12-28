//! The NetBox and Nautobot sync (#145): devices read from a fake server in
//! this test process (no outside network) and written as host files, one
//! way. Each check reads the workspace files on disk afterwards.

mod support;

use std::fs;
use std::path::{Path, PathBuf};
use std::time::Duration;

use enodix_core::credentials::SecretValue;
use enodix_core::import::netbox::{
    Flavor, NetBoxApply, NetBoxError, NetBoxFilters, NetBoxQuery, NetBoxSync,
};
use enodix_core::import::PreviewOutcome;
use enodix_core::workspace::Workspace;
use serde_json::{json, Value};
use support::http::{Reply, Request, TestHttpServer};
use support::workspaces::{files, read};
use tempfile::TempDir;

const TOKEN: &str = "s3cr3t-api-t0ken-0123456789";

fn token() -> SecretValue {
    SecretValue::new(TOKEN)
}

fn workspace() -> (TempDir, PathBuf) {
    let temp = TempDir::new().unwrap();
    let root = temp.path().join("ws");
    fs::create_dir_all(&root).unwrap();
    fs::write(root.join("_workspace.yaml"), "id: netbox-sync-test\n").unwrap();
    (temp, root)
}

fn device(id: u32, name: &str, site: &str, ip: &str) -> Value {
    json!({
        "id": id,
        "name": name,
        "device_type": { "manufacturer": { "name": "Arista", "slug": "arista" }, "model": "DCS-7050", "slug": "dcs-7050" },
        "role": { "name": "Core Router", "slug": "core-router" },
        "platform": { "name": "Arista EOS", "slug": "eos" },
        "serial": "SN123",
        "site": { "name": site, "slug": site.to_lowercase().replace(' ', "-") },
        "rack": { "name": "R12" },
        "position": 14.0,
        "primary_ip": { "address": format!("{ip}/24") },
        "tags": [ { "name": "Edge", "slug": "edge" }, { "name": "Prod", "slug": "prod" } ],
        "custom_fields": { "owner": "net-team", "asset_tag": null, "api_password": "hunter2", "ports": 48 },
        "description": "  the  edge router "
    })
}

/// A server that pages `devices` two at a time, as NetBox does: `next` names
/// the offset (and a host that is not this server's, as behind a proxy).
async fn netbox(devices: Vec<Value>) -> TestHttpServer {
    TestHttpServer::handling(move |request: &Request| {
        if !request.target().starts_with("/api/dcim/devices/") {
            return Reply::Status(404, b"{}".to_vec());
        }
        let offset: usize = request
            .target()
            .split(['?', '&'])
            .find_map(|part| part.strip_prefix("offset="))
            .and_then(|n| n.parse().ok())
            .unwrap_or(0);
        let end = (offset + 2).min(devices.len());
        let next = (end < devices.len())
            .then(|| format!("http://netbox.invalid/api/dcim/devices/?limit=100&offset={end}"));
        let body = json!({
            "count": devices.len(),
            "next": next,
            "previous": null,
            "results": devices[offset..end],
        });
        Reply::Status(200, body.to_string().into_bytes())
    })
    .await
}

async fn fetch(server: &TestHttpServer, flavor: Flavor) -> Result<Vec<Value>, NetBoxError> {
    NetBoxQuery::new(server.url(""), flavor)
        .fetch(&token())
        .await
}

fn snapshot(root: &Path) -> Vec<(String, String)> {
    files(root)
        .into_iter()
        .map(|name| {
            let text = if name.ends_with('/') {
                String::new()
            } else {
                read(root, &name)
            };
            (name, text)
        })
        .collect()
}

#[tokio::test]
async fn every_page_is_read_and_the_token_goes_to_the_address_given_only() {
    let server = netbox(vec![
        device(1, "r1", "Site A", "10.0.0.1"),
        device(2, "r2", "Site A", "10.0.0.2"),
        device(3, "r3", "Site B", "10.0.0.3"),
        device(4, "r4", "Site B", "10.0.0.4"),
        device(5, "r5", "Site B", "10.0.0.5"),
    ])
    .await;
    let devices = fetch(&server, Flavor::NetBox).await.unwrap();
    assert_eq!(devices.len(), 5);
    let requests = server.requests();
    assert_eq!(requests.len(), 3, "{requests:?}");
    assert!(requests[0].starts_with("GET /api/dcim/devices/?limit=100"));
    assert!(requests[1].contains("offset=2") && requests[2].contains("offset=4"));
    for head in server.heads() {
        assert!(
            head.to_lowercase()
                .contains(&format!("authorization: token {TOKEN}")),
            "{head}"
        );
    }
}

#[tokio::test]
async fn filters_are_sent_as_the_system_names_them() {
    let server = netbox(vec![]).await;
    let mut query = NetBoxQuery::new(server.url(""), Flavor::NetBox);
    query.filters = NetBoxFilters {
        sites: vec!["a".into(), "b".into()],
        roles: vec!["core-router".into()],
        tags: vec!["prod".into()],
        statuses: vec!["active".into()],
    };
    query.fetch(&token()).await.unwrap();
    let line = server.requests().remove(0);
    for part in [
        "site=a",
        "site=b",
        "role=core-router",
        "tag=prod",
        "status=active",
    ] {
        assert!(line.contains(part), "{line}");
    }

    let nautobot = netbox(vec![]).await;
    let mut query = NetBoxQuery::new(nautobot.url("/nautobot/"), Flavor::Nautobot);
    query.filters.sites = vec!["lab".into()];
    query.filters.tags = vec!["prod".into()];
    // The path of a site served under a prefix is kept; the server above
    // answers only /api/..., so this is a 404 that says so.
    let error = query.fetch(&token()).await.unwrap_err();
    assert!(
        error.to_string().contains("no API at this address"),
        "{error}"
    );
    let line = nautobot.requests().remove(0);
    assert!(
        line.starts_with("GET /nautobot/api/dcim/devices/?"),
        "{line}"
    );
    assert!(
        line.contains("location=lab") && line.contains("tags=prod"),
        "{line}"
    );
}

#[tokio::test]
async fn devices_with_any_of_several_tags_are_asked_for_tag_by_tag_and_given_once() {
    for (flavor, name) in [(Flavor::NetBox, "tag"), (Flavor::Nautobot, "tags")] {
        // The server answers every request with the same devices, so each
        // comes once for each tag.
        let server = netbox(vec![
            device(1, "r1", "Site A", "10.0.0.1"),
            device(2, "r2", "Site A", "10.0.0.2"),
            device(3, "r3", "Site A", "10.0.0.3"),
        ])
        .await;
        let mut query = NetBoxQuery::new(server.url(""), flavor);
        query.filters.tags = vec!["edge".into(), "prod".into(), "edge".into()];
        let devices = query.fetch(&token()).await.unwrap();
        let ids: Vec<&Value> = devices.iter().map(|device| &device["id"]).collect();
        assert_eq!(ids, [1, 2, 3]);
        let first: Vec<String> = server
            .requests()
            .into_iter()
            .filter(|line| !line.contains("offset="))
            .collect();
        assert_eq!(first.len(), 2, "{first:?}");
        for (line, (tag, other)) in first.iter().zip([("edge", "prod"), ("prod", "edge")]) {
            assert!(line.contains(&format!("{name}={tag}")), "{line}");
            assert!(!line.contains(&format!("{name}={other}")), "{line}");
        }
    }
}

#[tokio::test]
async fn a_device_becomes_a_host_with_its_fields_tags_and_custom_fields() {
    let server = netbox(vec![device(7, "edge-1", "Site A", "10.1.2.3")]).await;
    let devices = fetch(&server, Flavor::NetBox).await.unwrap();
    let (_temp, root) = workspace();
    let mut workspace = Workspace::open(&root).unwrap();
    let sync = NetBoxSync::from_devices(Flavor::NetBox, &devices, "");
    let report = sync.run(&mut workspace, false).unwrap();
    assert_eq!(report.created.len(), 1, "{report:?}");

    let text = read(&root, "Site A/edge-1.yaml");
    let host = Workspace::open(&root).unwrap();
    let host = host
        .host(&enodix_core::workspace::HostId::new("Site A/edge-1.yaml"))
        .unwrap()
        .clone();
    assert_eq!(host.address, "10.1.2.3");
    assert_eq!(host.vendor.as_deref(), Some("Arista"));
    assert_eq!(host.model.as_deref(), Some("DCS-7050"));
    assert_eq!(host.serial_number.as_deref(), Some("SN123"));
    assert_eq!(host.site.as_deref(), Some("Site A"));
    assert_eq!(host.rack.as_deref(), Some("R12"));
    assert_eq!(host.rack_unit.as_deref(), Some("14"));
    assert_eq!(host.role.as_deref(), Some("core-router"));
    assert_eq!(host.description.as_deref(), Some("the edge router"));
    assert_eq!(host.tags, ["edge", "prod"]);
    let custom: Vec<(&str, &str)> = host
        .custom
        .iter()
        .map(|field| (field.key.as_str(), field.value.as_str()))
        .collect();
    assert!(custom.contains(&("owner", "net-team")));
    assert!(custom.contains(&("ports", "48")));
    assert!(custom.contains(&("netbox_id", "7")));
    // A field that says it holds a secret is left out, and said so; one with
    // no value is not written.
    assert!(
        !text.contains("hunter2") && !text.contains("asset_tag"),
        "{text}"
    );
    assert!(report.skipped.iter().any(|entry| entry
        .reason
        .as_deref()
        .is_some_and(|reason| reason.contains("api_password"))));
    assert_eq!(host.settings.platform.as_deref(), Some("eos"));
}

#[tokio::test]
async fn a_nautobot_answer_maps_with_its_location_role_name_and_ipv4() {
    let nautobot = json!({
        "id": "0b1c8a52-6d5e-4f38-9d1a-0a7c0a9e1111",
        "name": "leaf-1",
        "device_type": { "model": "QFX5120", "manufacturer": { "name": "Juniper" } },
        "role": { "name": "Leaf" },
        "platform": { "name": "Junos", "network_driver": "juniper_junos" },
        "location": { "name": "Lab 1", "display": "Lab 1" },
        "primary_ip4": { "address": "192.0.2.10/32", "host": "192.0.2.10" },
        "tags": [ { "name": "lab" } ],
        "custom_fields": { "owner": "ops" },
        "serial": "",
        "rack": null
    });
    let server = netbox(vec![nautobot]).await;
    let devices = fetch(&server, Flavor::Nautobot).await.unwrap();
    assert!(server.requests()[0].contains("depth=1"));
    let (_temp, root) = workspace();
    let mut workspace = Workspace::open(&root).unwrap();
    let sync = NetBoxSync::from_devices(Flavor::Nautobot, &devices, "");
    sync.run(&mut workspace, false).unwrap();
    let text = read(&root, "Lab 1/leaf-1.yaml");
    for expected in [
        "address: 192.0.2.10",
        "vendor: Juniper",
        "role: Leaf",
        "platform: junos",
        "nautobot_id: 0b1c8a52-6d5e-4f38-9d1a-0a7c0a9e1111",
        "owner: ops",
    ] {
        assert!(text.contains(expected), "{expected} not in\n{text}");
    }
    assert!(
        !text.contains("netbox_id") && !text.contains("serial"),
        "{text}"
    );
}

#[tokio::test]
async fn the_preview_writes_nothing_and_apply_writes_what_it_showed() {
    let server = netbox(vec![
        device(1, "r1", "Site A", "10.0.0.1"),
        device(2, "r2", "Site B", "10.0.0.2"),
    ])
    .await;
    let devices = fetch(&server, Flavor::NetBox).await.unwrap();
    let (_temp, root) = workspace();
    let before = snapshot(&root);
    let mut workspace = Workspace::open(&root).unwrap();
    let sync = NetBoxSync::from_devices(Flavor::NetBox, &devices, "");
    let preview = sync.preview(&workspace).unwrap();
    assert_eq!(snapshot(&root), before);
    assert_eq!(preview.new_folders, ["Site A", "Site B"]);
    assert!(preview
        .hosts
        .iter()
        .all(|host| matches!(host.outcome, PreviewOutcome::Create { .. })));
    assert!(preview.no_longer_in_netbox.is_empty());

    let report = sync.run(&mut workspace, false).unwrap();
    assert_eq!(report.created.len(), 2);
    assert_eq!(report.created_folders, ["Site A", "Site B"]);
    assert!(files(&root).contains(&"Site B/r2.yaml".to_string()));
}

#[tokio::test]
async fn a_second_sync_updates_only_when_asked_and_only_the_hosts_it_made() {
    let first = netbox(vec![
        device(1, "r1", "Site A", "10.0.0.1"),
        device(2, "r2", "Site A", "10.0.0.2"),
    ])
    .await;
    let (_temp, root) = workspace();
    let mut workspace = Workspace::open(&root).unwrap();
    let devices = fetch(&first, Flavor::NetBox).await.unwrap();
    NetBoxSync::from_devices(Flavor::NetBox, &devices, "")
        .run(&mut workspace, false)
        .unwrap();
    // A person wrote a host called r9 of their own.
    fs::write(root.join("Site A/r9.yaml"), "address: 192.0.2.99\n").unwrap();

    // r1 changed its address and its site; r9 is now a device with the same
    // name as the hand-written host.
    let second = netbox(vec![
        device(1, "r1", "Site C", "10.0.0.11"),
        device(9, "r9", "Site A", "10.9.9.9"),
    ])
    .await;
    let devices = fetch(&second, Flavor::NetBox).await.unwrap();
    let mut workspace = Workspace::open(&root).unwrap();
    let sync = NetBoxSync::from_devices(Flavor::NetBox, &devices, "");

    // Without update nothing existing is touched.
    let report = sync.run(&mut workspace, false).unwrap();
    assert!(
        report.updated.is_empty() && report.created.is_empty(),
        "{report:?}"
    );
    assert!(read(&root, "Site A/r1.yaml").contains("10.0.0.1\n"));

    let mut workspace = Workspace::open(&root).unwrap();
    let report = sync.run(&mut workspace, true).unwrap();
    // r1 is found by its device id, in the folder it is in, and updated in
    // place; the host called r9 is not one the sync made: not replaced.
    assert_eq!(report.updated.len(), 1, "{report:?}");
    assert!(read(&root, "Site A/r1.yaml").contains("10.0.0.11"));
    assert!(!files(&root).iter().any(|name| name.starts_with("Site C")));
    assert_eq!(read(&root, "Site A/r9.yaml"), "address: 192.0.2.99\n");
    assert_eq!(
        report
            .skipped
            .iter()
            .filter(|e| e.name == "r9" && e.host.is_some())
            .count(),
        1
    );
}

#[tokio::test]
async fn hosts_whose_device_is_gone_are_listed_and_never_deleted() {
    let first = netbox(vec![
        device(1, "r1", "Site A", "10.0.0.1"),
        device(2, "r2", "Site A", "10.0.0.2"),
    ])
    .await;
    let (_temp, root) = workspace();
    let mut workspace = Workspace::open(&root).unwrap();
    let devices = fetch(&first, Flavor::NetBox).await.unwrap();
    NetBoxSync::from_devices(Flavor::NetBox, &devices, "")
        .run(&mut workspace, false)
        .unwrap();
    fs::write(root.join("by-hand.yaml"), "address: 192.0.2.1\n").unwrap();

    let now = netbox(vec![device(1, "r1", "Site A", "10.0.0.1")]).await;
    let devices = fetch(&now, Flavor::NetBox).await.unwrap();
    let mut workspace = Workspace::open(&root).unwrap();
    let sync = NetBoxSync::from_devices(Flavor::NetBox, &devices, "");
    let preview = sync.preview(&workspace).unwrap();
    let gone: Vec<&str> = preview
        .no_longer_in_netbox
        .iter()
        .map(|host| host.id.as_str())
        .collect();
    assert_eq!(gone, ["Site A/r2.yaml"]);
    assert_eq!(preview.no_longer_in_netbox[0].device, "2");

    let before = snapshot(&root);
    sync.run(&mut workspace, true).unwrap();
    for (name, text) in before {
        if name != "Site A/r1.yaml" {
            assert_eq!(read_or_empty(&root, &name), text, "{name}");
        }
    }
    assert!(files(&root).contains(&"Site A/r2.yaml".to_string()));
    assert!(files(&root).contains(&"by-hand.yaml".to_string()));
}

fn read_or_empty(root: &Path, name: &str) -> String {
    if name.ends_with('/') {
        String::new()
    } else {
        read(root, name)
    }
}

#[tokio::test]
async fn a_host_edited_since_it_was_loaded_is_not_updated() {
    let server = netbox(vec![device(1, "r1", "Site A", "10.0.0.1")]).await;
    let (_temp, root) = workspace();
    let mut workspace = Workspace::open(&root).unwrap();
    let devices = fetch(&server, Flavor::NetBox).await.unwrap();
    NetBoxSync::from_devices(Flavor::NetBox, &devices, "")
        .run(&mut workspace, false)
        .unwrap();

    let moved = netbox(vec![device(1, "r1", "Site A", "10.0.0.77")]).await;
    let devices = fetch(&moved, Flavor::NetBox).await.unwrap();
    let mut workspace = Workspace::open(&root).unwrap();
    let edited = format!("{}note: edited elsewhere\n", read(&root, "Site A/r1.yaml"));
    fs::write(root.join("Site A/r1.yaml"), &edited).unwrap();
    let report = NetBoxSync::from_devices(Flavor::NetBox, &devices, "")
        .run(&mut workspace, true)
        .unwrap();
    assert_eq!(read(&root, "Site A/r1.yaml"), edited);
    assert!(
        report.updated.is_empty() && report.failed.len() == 1,
        "{report:?}"
    );
    assert!(report.failed[0]
        .reason
        .as_deref()
        .unwrap()
        .contains("was changed outside the app"));
}

#[tokio::test]
async fn a_device_without_a_primary_address_or_a_name_is_listed_not_written() {
    let mut no_ip = device(1, "r1", "Site A", "10.0.0.1");
    no_ip["primary_ip"] = Value::Null;
    let mut no_name = device(2, "x", "Site A", "10.0.0.2");
    no_name["name"] = Value::Null;
    let mut v6 = device(3, "r3", "Site A", "10.0.0.3");
    v6["primary_ip"] = Value::Null;
    v6["primary_ip6"] = json!({ "address": "192.0.2.6/24" });
    let (_temp, root) = workspace();
    let workspace = Workspace::open(&root).unwrap();
    let sync = NetBoxSync::from_devices(Flavor::NetBox, &[no_ip, no_name, v6], "");
    let preview = sync.preview(&workspace).unwrap();
    let reasons: Vec<String> = preview
        .hosts
        .iter()
        .map(|host| match &host.outcome {
            PreviewOutcome::Skip { reason } => reason.clone(),
            PreviewOutcome::Create { .. } => "create".into(),
            other => format!("{other:?}"),
        })
        .collect();
    assert!(reasons[0].contains("no primary IP address"), "{reasons:?}");
    assert!(reasons[1].contains("no name"), "{reasons:?}");
    assert_eq!(reasons[2], "create");
}

// --- Errors ----------------------------------------------------------------

async fn failing(code: u16, body: &str) -> NetBoxError {
    let server = TestHttpServer::start(Reply::Status(code, body.as_bytes().to_vec())).await;
    fetch(&server, Flavor::NetBox).await.unwrap_err()
}

#[tokio::test]
async fn api_errors_say_what_to_do_and_never_show_the_token() {
    let error = failing(
        401,
        &json!({ "detail": format!("Invalid token {TOKEN}") }).to_string(),
    )
    .await
    .to_string();
    assert!(error.contains("refused the token (HTTP 401)"), "{error}");
    assert!(!error.contains(TOKEN), "{error}");
    let error = failing(403, "{}").await.to_string();
    assert!(error.contains("may read devices"), "{error}");
    let error = failing(404, "<html>").await.to_string();
    assert!(error.contains("no API at this address"), "{error}");
    let error = failing(400, r#"{"site": ["Select a valid choice."]}"#)
        .await
        .to_string();
    assert!(
        error.contains("HTTP 400") && error.contains("Select a valid choice"),
        "{error}"
    );
    let error = failing(502, "bad gateway").await.to_string();
    assert!(error.contains("HTTP 502"), "{error}");
    let error = failing(200, "<html>login</html>").await.to_string();
    assert!(error.contains("did not answer with JSON"), "{error}");
    let error = failing(200, r#"{"detail":"hi"}"#).await.to_string();
    assert!(error.contains("no list of results"), "{error}");
}

#[tokio::test]
async fn a_redirect_is_reported_and_the_token_is_not_sent_on() {
    let other = TestHttpServer::serving("{}").await;
    let target = other.url("/api/dcim/devices/");
    let sent_to = target.clone();
    let server =
        TestHttpServer::handling(move |_: &Request| Reply::Redirect(302, sent_to.clone())).await;
    let error = fetch(&server, Flavor::NetBox)
        .await
        .unwrap_err()
        .to_string();
    assert!(error.contains("redirects (HTTP 302)"), "{error}");
    assert!(error.contains(&target), "{error}");
    assert_eq!(other.connections(), 0);
}

#[tokio::test]
async fn an_address_that_is_not_https_is_refused_before_any_connection() {
    for address in [
        "http://netbox.example.com",
        "ftp://netbox.example.com",
        "netbox.example.com",
    ] {
        let error = NetBoxQuery::new(address, Flavor::NetBox)
            .fetch(&token())
            .await
            .unwrap_err();
        assert!(
            matches!(error, NetBoxError::NotHttps(_) | NetBoxError::NotAUrl(_)),
            "{address}: {error}"
        );
        assert!(!error.to_string().contains(TOKEN));
    }
    let error = NetBoxQuery::new("https://user:pw@netbox.example.com", Flavor::NetBox)
        .fetch(&token())
        .await
        .unwrap_err();
    assert!(matches!(error, NetBoxError::NotAUrl(_)));
    let error = NetBoxQuery::new("https://netbox.example.com", Flavor::NetBox)
        .fetch(&SecretValue::new("  "))
        .await
        .unwrap_err();
    assert_eq!(error, NetBoxError::EmptyToken);
}

#[tokio::test]
async fn a_server_that_pages_for_ever_is_stopped() {
    let server = TestHttpServer::handling(|_: &Request| {
        let body = json!({
            "results": [ { "id": 1, "name": "r1" } ],
            "next": "http://x/api/dcim/devices/?limit=100&offset=1",
        });
        Reply::Status(200, body.to_string().into_bytes())
    })
    .await;
    let error = fetch(&server, Flavor::NetBox)
        .await
        .unwrap_err()
        .to_string();
    assert!(
        error.contains("paging does not advance") || error.contains("same page"),
        "{error}"
    );
}

#[tokio::test]
async fn a_server_that_does_not_answer_is_given_up_on() {
    let server = TestHttpServer::start(Reply::Silence).await;
    let mut query = NetBoxQuery::new(server.url(""), Flavor::NetBox);
    query.timeout = Duration::from_millis(300);
    let error = query.fetch(&token()).await.unwrap_err().to_string();
    assert!(
        error.contains("could not be reached") || error.contains("stopped answering"),
        "{error}"
    );
    assert!(!error.contains(TOKEN));
}

#[tokio::test]
async fn a_missing_ca_file_is_an_error_not_a_skipped_check() {
    let mut query = NetBoxQuery::new("https://netbox.example.com", Flavor::NetBox);
    query.ca_file = Some(PathBuf::from("no-such-ca.pem"));
    let error = query.fetch(&token()).await.unwrap_err();
    assert!(matches!(error, NetBoxError::CaFile { .. }), "{error}");
}

#[tokio::test]
async fn the_token_is_nowhere_in_the_workspace_the_preview_or_the_report() {
    let server = netbox(vec![device(1, "r1", "Site A", "10.0.0.1")]).await;
    let devices = fetch(&server, Flavor::NetBox).await.unwrap();
    let (_temp, root) = workspace();
    let mut workspace = Workspace::open(&root).unwrap();
    let sync = NetBoxSync::from_devices(Flavor::NetBox, &devices, "");
    let preview = serde_json::to_string(&sync.preview(&workspace).unwrap()).unwrap();
    let report = sync.run(&mut workspace, true).unwrap();
    let report = format!("{report:?}{sync:?}");
    assert!(!preview.contains(TOKEN) && !report.contains(TOKEN));
    for (name, text) in snapshot(&root) {
        assert!(!text.contains(TOKEN), "{name}");
    }
}

#[tokio::test]
async fn a_device_with_the_name_of_another_devices_host_never_writes_over_it() {
    // Device 1 "r1" was synced; it is gone and device 2 is now called "r1".
    let first = netbox(vec![device(1, "r1", "Site A", "10.0.0.1")]).await;
    let (_temp, root) = workspace();
    let mut workspace = Workspace::open(&root).unwrap();
    let devices = fetch(&first, Flavor::NetBox).await.unwrap();
    NetBoxSync::from_devices(Flavor::NetBox, &devices, "")
        .run(&mut workspace, false)
        .unwrap();
    let before = read(&root, "Site A/r1.yaml");

    let second = netbox(vec![device(2, "r1", "Site A", "10.2.2.2")]).await;
    let devices = fetch(&second, Flavor::NetBox).await.unwrap();
    let sync = NetBoxSync::from_devices(Flavor::NetBox, &devices, "");
    let mut workspace = Workspace::open(&root).unwrap();
    let preview = sync.preview(&workspace).unwrap();
    assert!(matches!(
        preview.hosts[0].outcome,
        PreviewOutcome::Exists { .. }
    ));
    assert!(!preview.hosts[0].synced);
    assert_eq!(preview.no_longer_in_netbox.len(), 1);
    let report = sync.run(&mut workspace, true).unwrap();
    assert!(report.updated.is_empty(), "{report:?}");
    assert_eq!(read(&root, "Site A/r1.yaml"), before);
}

#[tokio::test]
async fn two_devices_with_one_name_update_the_one_host_once_by_its_own_device() {
    let first = netbox(vec![device(1, "r1", "Site A", "10.0.0.1")]).await;
    let (_temp, root) = workspace();
    let mut workspace = Workspace::open(&root).unwrap();
    let devices = fetch(&first, Flavor::NetBox).await.unwrap();
    NetBoxSync::from_devices(Flavor::NetBox, &devices, "")
        .run(&mut workspace, false)
        .unwrap();

    // Device 1 still exists (a new address); device 2 has the same name and
    // comes first.
    let second = netbox(vec![
        device(2, "r1", "Site A", "10.2.2.2"),
        device(1, "r1", "Site A", "10.0.0.11"),
    ])
    .await;
    let devices = fetch(&second, Flavor::NetBox).await.unwrap();
    let sync = NetBoxSync::from_devices(Flavor::NetBox, &devices, "");
    let mut workspace = Workspace::open(&root).unwrap();
    let preview = sync.preview(&workspace).unwrap();
    let synced: Vec<bool> = preview.hosts.iter().map(|host| host.synced).collect();
    assert_eq!(synced, [false, true]);
    let report = sync.run(&mut workspace, true).unwrap();
    assert_eq!(report.updated.len(), 1, "{report:?}");
    let workspace = Workspace::open(&root).unwrap();
    let host = workspace
        .host(&enodix_core::workspace::HostId::new("Site A/r1.yaml"))
        .unwrap();
    assert_eq!(host.address, "10.0.0.11");
    assert!(host
        .custom
        .iter()
        .any(|field| field.key == "netbox_id" && field.value == "1"));
}

#[tokio::test]
async fn the_preview_says_which_existing_hosts_an_update_would_rewrite() {
    let first = netbox(vec![device(1, "r1", "Site A", "10.0.0.1")]).await;
    let (_temp, root) = workspace();
    let mut workspace = Workspace::open(&root).unwrap();
    let devices = fetch(&first, Flavor::NetBox).await.unwrap();
    NetBoxSync::from_devices(Flavor::NetBox, &devices, "")
        .run(&mut workspace, false)
        .unwrap();
    fs::write(root.join("Site A/r9.yaml"), "address: 192.0.2.99\n").unwrap();
    let second = netbox(vec![
        device(1, "r1", "Site A", "10.0.0.1"),
        device(9, "r9", "Site A", "10.9.9.9"),
        device(3, "r3", "Site A", "10.3.3.3"),
    ])
    .await;
    let devices = fetch(&second, Flavor::NetBox).await.unwrap();
    let workspace = Workspace::open(&root).unwrap();
    let preview = NetBoxSync::from_devices(Flavor::NetBox, &devices, "")
        .preview(&workspace)
        .unwrap();
    let synced: Vec<bool> = preview.hosts.iter().map(|host| host.synced).collect();
    assert_eq!(synced, [true, false, false]);
    let json = serde_json::to_value(&preview).unwrap();
    assert_eq!(json["hosts"][0]["synced"], true);
    assert_eq!(json["hosts"][1]["synced"], false);
    assert!(json["hosts"][0].get("outcome").is_some());
}

#[tokio::test]
async fn the_pages_together_are_capped() {
    let devices: Vec<Value> = (1..=6)
        .map(|n| device(n, &format!("r{n}"), "Site A", &format!("10.0.0.{n}")))
        .collect();
    let server = netbox(devices).await;
    let mut query = NetBoxQuery::new(server.url(""), Flavor::NetBox);
    // Each page is about a kilobyte: the second goes over this.
    query.max_total_bytes = 1024;
    let error = query.fetch(&token()).await.unwrap_err();
    assert!(matches!(error, NetBoxError::Unreadable(_)), "{error}");
    assert!(error.to_string().contains("narrow it"), "{error}");
    // Within the cap it reads all of them.
    let devices = fetch(&server, Flavor::NetBox).await.unwrap();
    assert_eq!(devices.len(), 6);
}

#[tokio::test]
async fn netbox_platform_slugs_find_the_built_in_platforms() {
    let mut devices = Vec::new();
    for (id, slug) in [
        (1, "cisco-ios"),
        (2, "arista-eos"),
        (3, "juniper-junos"),
        (4, "Cisco_NXOS"),
        (5, "my-own-platform"),
    ] {
        let mut one = device(id, &format!("p{id}"), "Site A", &format!("10.0.0.{id}"));
        one["platform"] = json!({ "name": slug, "slug": slug });
        devices.push(one);
    }
    let (_temp, root) = workspace();
    let mut workspace = Workspace::open(&root).unwrap();
    NetBoxSync::from_devices(Flavor::NetBox, &devices, "")
        .run(&mut workspace, false)
        .unwrap();
    let workspace = Workspace::open(&root).unwrap();
    let platform = |name: &str| {
        workspace
            .host(&enodix_core::workspace::HostId::new(format!(
                "Site A/{name}.yaml"
            )))
            .unwrap()
            .settings
            .platform
            .clone()
    };
    assert_eq!(platform("p1").as_deref(), Some("ios"));
    assert_eq!(platform("p2").as_deref(), Some("eos"));
    assert_eq!(platform("p3").as_deref(), Some("junos"));
    assert_eq!(platform("p4").as_deref(), Some("nxos"));
    assert_eq!(platform("p5").as_deref(), Some("my-own-platform"));
}

#[tokio::test]
async fn names_tags_and_fields_that_hide_or_reorder_text_are_not_imported() {
    let mut bidi_name = device(1, "r\u{202e}1", "Site A", "10.0.0.1");
    bidi_name["tags"] = json!([]);
    let mut one = device(2, "r2", "Site A", "10.0.0.2");
    one["tags"] = json!([
        { "name": "ok", "slug": "ok" },
        { "name": "bad", "slug": "b\u{202e}ad" }
    ]);
    one["custom_fields"] = json!({
        "owner": "net-team",
        "val\u{200b}ue": "x",
        "note": "a\u{2066}b",
        "ctl": "a\u{1b}[31mb"
    });
    let devices = vec![bidi_name, one];
    let (_temp, root) = workspace();
    let mut workspace = Workspace::open(&root).unwrap();
    let sync = NetBoxSync::from_devices(Flavor::NetBox, &devices, "");
    let preview = sync.preview(&workspace).unwrap();
    assert!(matches!(
        preview.hosts[0].outcome,
        PreviewOutcome::Skip { .. }
    ));
    let report = sync.run(&mut workspace, false).unwrap();
    assert_eq!(report.created.len(), 1, "{report:?}");
    let text = read(&root, "Site A/r2.yaml");
    for bad in ["\u{202e}", "\u{200b}", "\u{2066}", "\u{1b}"] {
        assert!(!text.contains(bad), "{text:?}");
    }
    assert!(text.contains("ok") && text.contains("owner"), "{text}");
    let said: Vec<&str> = report
        .skipped
        .iter()
        .filter_map(|entry| entry.reason.as_deref())
        .collect();
    assert!(
        said.iter().any(|reason| reason.contains("\\u{202e}")),
        "{said:?}"
    );
}

#[tokio::test]
async fn server_texts_in_errors_are_shown_with_controls_escaped() {
    let error = failing(
        400,
        &json!({ "detail": "bad \u{1b}[31mred\u{202e}" }).to_string(),
    )
    .await
    .to_string();
    assert!(
        !error.contains('\u{1b}') && !error.contains('\u{202e}'),
        "{error:?}"
    );
    assert!(error.contains("\\u{1b}"), "{error}");
}

/// Device 1 was synced as `Site A/r1.yaml`, then renamed `r1-old` in NetBox,
/// and a new device 2 is called `r1` in the same site. Returns the root and
/// the sync of the second answer, with device 1 at `address`.
async fn renamed_device_and_a_new_one_with_its_old_name(
    address: &str,
) -> (TempDir, PathBuf, NetBoxSync) {
    let first = netbox(vec![device(1, "r1", "Site A", "10.0.0.1")]).await;
    let (temp, root) = workspace();
    let mut workspace = Workspace::open(&root).unwrap();
    let devices = fetch(&first, Flavor::NetBox).await.unwrap();
    NetBoxSync::from_devices(Flavor::NetBox, &devices, "")
        .run(&mut workspace, false)
        .unwrap();
    let second = netbox(vec![
        device(1, "r1-old", "Site A", address),
        device(2, "r1", "Site A", "10.2.2.2"),
    ])
    .await;
    let devices = fetch(&second, Flavor::NetBox).await.unwrap();
    (
        temp,
        root,
        NetBoxSync::from_devices(Flavor::NetBox, &devices, ""),
    )
}

fn netbox_id_of(root: &Path, file: &str) -> String {
    let workspace = Workspace::open(root).unwrap();
    let host = workspace
        .host(&enodix_core::workspace::HostId::new(file))
        .unwrap();
    host.custom
        .iter()
        .find(|field| field.key == "netbox_id")
        .map(|field| field.value.clone())
        .unwrap_or_default()
}

fn refused_as_another_devices_host(reason: Option<&str>) -> bool {
    reason.is_some_and(|reason| {
        reason.contains("Site A/r1.yaml") && reason.contains("belongs to NetBox device 1")
    })
}

#[tokio::test]
async fn a_new_device_with_a_renamed_devices_old_name_is_a_clash_in_the_preview() {
    let (_temp, root, sync) = renamed_device_and_a_new_one_with_its_old_name("10.0.0.1").await;
    let workspace = Workspace::open(&root).unwrap();
    let preview = sync.preview(&workspace).unwrap();
    assert!(preview.hosts[0].synced);
    assert!(!preview.hosts[1].synced);
    match &preview.hosts[1].outcome {
        PreviewOutcome::Fail { reason } => {
            assert!(refused_as_another_devices_host(Some(reason)), "{reason}")
        }
        other => panic!("device 2 should clash, not {other:?}"),
    }
}

#[tokio::test]
async fn a_new_device_never_writes_over_a_renamed_devices_unchanged_host() {
    let (_temp, root, sync) = renamed_device_and_a_new_one_with_its_old_name("10.0.0.1").await;
    let mut workspace = Workspace::open(&root).unwrap();
    let report = sync.run(&mut workspace, true).unwrap();
    assert!(
        report.updated.iter().all(|entry| entry.name == "r1-old"),
        "{report:?}"
    );
    let failed: Vec<_> = report.failed.iter().filter(|e| e.name == "r1").collect();
    assert_eq!(failed.len(), 1, "{report:?}");
    assert!(
        refused_as_another_devices_host(failed[0].reason.as_deref()),
        "{report:?}"
    );
    assert!(read(&root, "Site A/r1.yaml").contains("address: 10.0.0.1\n"));
    assert_eq!(netbox_id_of(&root, "Site A/r1.yaml"), "1");
    assert!(report.created.is_empty(), "{report:?}");
}

#[tokio::test]
async fn a_new_device_never_writes_over_a_renamed_devices_changed_host() {
    let (_temp, root, sync) = renamed_device_and_a_new_one_with_its_old_name("10.0.0.11").await;
    let mut workspace = Workspace::open(&root).unwrap();
    let report = sync.run(&mut workspace, true).unwrap();
    assert_eq!(report.updated.len(), 1, "{report:?}");
    assert_eq!(report.updated[0].name, "r1-old");
    assert_eq!(report.failed.len(), 1, "{report:?}");
    assert!(
        refused_as_another_devices_host(report.failed[0].reason.as_deref()),
        "{report:?}"
    );
    assert!(!report.failed[0]
        .reason
        .as_deref()
        .unwrap_or_default()
        .contains("outside"));
    assert!(read(&root, "Site A/r1.yaml").contains("address: 10.0.0.11\n"));
    assert_eq!(netbox_id_of(&root, "Site A/r1.yaml"), "1");
}

#[tokio::test]
async fn without_update_a_new_device_with_a_renamed_devices_old_name_is_a_clash() {
    let (_temp, root, sync) = renamed_device_and_a_new_one_with_its_old_name("10.0.0.11").await;
    let before = read(&root, "Site A/r1.yaml");
    let mut workspace = Workspace::open(&root).unwrap();
    let report = sync.run(&mut workspace, false).unwrap();
    assert!(
        report.updated.is_empty() && report.created.is_empty(),
        "{report:?}"
    );
    assert_eq!(report.failed.len(), 1, "{report:?}");
    assert!(
        refused_as_another_devices_host(report.failed[0].reason.as_deref()),
        "{report:?}"
    );
    assert_eq!(read(&root, "Site A/r1.yaml"), before);
}

#[tokio::test]
async fn a_slug_the_workspaces_own_platform_answers_to_is_kept() {
    let mut one = device(1, "p1", "Site A", "10.0.0.1");
    one["platform"] = json!({ "name": "Cisco IOS", "slug": "cisco-ios" });
    let mut two = device(2, "p2", "Site A", "10.0.0.2");
    two["platform"] = json!({ "name": "Arista EOS", "slug": "arista-eos" });
    let (_temp, root) = workspace();
    fs::write(
        root.join("_platforms.yaml"),
        "lab-ios:\n  other_names: [cisco-ios]\n  prompt: '[\\w.-]+[>#]'\n",
    )
    .unwrap();
    let mut workspace = Workspace::open(&root).unwrap();
    NetBoxSync::from_devices(Flavor::NetBox, &[one, two], "")
        .run(&mut workspace, false)
        .unwrap();
    let workspace = Workspace::open(&root).unwrap();
    let platform = |file: &str| {
        workspace
            .host(&enodix_core::workspace::HostId::new(file))
            .unwrap()
            .settings
            .platform
            .clone()
    };
    // The workspace's own definition answers to it: not rewritten to ios.
    assert_eq!(platform("Site A/p1.yaml").as_deref(), Some("cisco-ios"));
    assert_eq!(
        workspace
            .platform("cisco-ios")
            .map(|found| found.name.as_str()),
        Some("lab-ios")
    );
    // A slug only a built-in one answers to still finds it.
    assert_eq!(platform("Site A/p2.yaml").as_deref(), Some("eos"));
}

/// What is printed of another system's text shows its control and
/// invisible characters as `\u{..}`, and doubles a backslash, so the text
/// `\u{202e}` never passes for an escaped right-to-left mark (#387).
#[test]
fn visible_text_cannot_pass_for_an_escaped_character() {
    use enodix_core::import::netbox::visible;
    assert_eq!(visible("ev\u{202E}il"), "ev\\u{202e}il");
    assert_eq!(visible("ev\\u{202e}il"), "ev\\\\u{202e}il");
    assert_eq!(visible("a\tb\u{200B}"), "a\\u{9}b\\u{200b}");
    assert_eq!(visible("José"), "José");
}

// --- #360: what an update clears, renames, the digest, ids anywhere --------

fn host_of(root: &Path, file: &str) -> enodix_core::workspace::Host {
    Workspace::open(root)
        .unwrap()
        .host(&enodix_core::workspace::HostId::new(file))
        .unwrap()
        .clone()
}

/// Syncs `first`, then lets `edit` change the host file as a person would,
/// then updates from `second`; returns the root.
async fn synced_then_updated(
    first: Value,
    edit: impl FnOnce(&Path),
    second: Value,
) -> (TempDir, PathBuf) {
    let (temp, root) = workspace();
    let mut workspace = Workspace::open(&root).unwrap();
    NetBoxSync::from_devices(Flavor::NetBox, &[first], "")
        .run(&mut workspace, false)
        .unwrap();
    edit(&root);
    let mut workspace = Workspace::open(&root).unwrap();
    let report = NetBoxSync::from_devices(Flavor::NetBox, &[second], "")
        .run(&mut workspace, true)
        .unwrap();
    assert_eq!(report.updated.len(), 1, "{report:?}");
    (temp, root)
}

/// What a person adds to a synced host: a tag and a custom field.
fn add_own_tag_and_field(root: &Path) {
    let path = root.join("Site A/r1.yaml");
    let text = fs::read_to_string(&path).unwrap();
    let text = text.replacen("tags:\n", "tags:\n- mine\n", 1);
    let text = text.replacen("custom:\n", "custom:\n  note: by hand\n", 1);
    fs::write(&path, text).unwrap();
}

#[tokio::test]
async fn an_update_clears_what_the_system_cleared_and_keeps_what_the_user_added() {
    let mut first = device(1, "r1", "Site A", "10.0.0.1");
    first["tags"] = json!([{ "slug": "core" }, { "slug": "decommission-hold" }]);
    let mut second = first.clone();
    second["tags"] = json!([]);
    second["serial"] = json!("");
    second["rack"] = Value::Null;
    second["custom_fields"] = json!({ "ports": 48 });
    let (_temp, root) = synced_then_updated(first, add_own_tag_and_field, second).await;

    let host = host_of(&root, "Site A/r1.yaml");
    assert_eq!(host.tags, ["mine"]);
    assert_eq!(host.serial_number, None);
    assert_eq!(host.rack, None);
    assert_eq!(host.vendor.as_deref(), Some("Arista"));
    let custom: Vec<(&str, &str)> = host
        .custom
        .iter()
        .map(|field| (field.key.as_str(), field.value.as_str()))
        .collect();
    assert!(custom.contains(&("note", "by hand")), "{custom:?}");
    assert!(custom.contains(&("netbox_id", "1")), "{custom:?}");
    assert!(custom.contains(&("ports", "48")), "{custom:?}");
    assert!(!custom.iter().any(|(key, _)| *key == "owner"), "{custom:?}");
}

#[tokio::test]
async fn one_tag_left_is_the_same_rule_as_none_left() {
    let mut first = device(1, "r1", "Site A", "10.0.0.1");
    first["tags"] = json!([{ "slug": "core" }, { "slug": "decommission-hold" }]);
    let mut second = first.clone();
    second["tags"] = json!([{ "slug": "core" }, { "slug": "new" }]);
    let (_temp, root) = synced_then_updated(first, add_own_tag_and_field, second).await;
    assert_eq!(
        host_of(&root, "Site A/r1.yaml").tags,
        ["mine", "core", "new"]
    );
}

#[tokio::test]
async fn a_text_field_the_user_set_that_the_sync_never_wrote_is_kept() {
    let mut first = device(1, "r1", "Site A", "10.0.0.1");
    first["rack"] = Value::Null;
    let second = first.clone();
    let (_temp, root) = synced_then_updated(
        first,
        |root| {
            let path = root.join("Site A/r1.yaml");
            let text = fs::read_to_string(&path).unwrap();
            fs::write(&path, format!("{text}rack: R-by-hand\n")).unwrap();
        },
        second,
    )
    .await;
    assert_eq!(
        host_of(&root, "Site A/r1.yaml").rack.as_deref(),
        Some("R-by-hand")
    );
}

#[tokio::test]
async fn a_renamed_device_is_reported_and_followed_only_when_asked() {
    let (_temp, root) = workspace();
    let mut workspace = Workspace::open(&root).unwrap();
    NetBoxSync::from_devices(Flavor::NetBox, &[device(1, "r1", "Site A", "10.0.0.1")], "")
        .run(&mut workspace, false)
        .unwrap();
    let sync = NetBoxSync::from_devices(
        Flavor::NetBox,
        &[device(1, "r1-new", "Site A", "10.0.0.1")],
        "",
    );
    let mut workspace = Workspace::open(&root).unwrap();
    let preview = sync.preview(&workspace).unwrap();
    let rename = preview.hosts[0].rename.as_ref().expect("a rename");
    assert_eq!((rename.from.as_str(), rename.to.as_str()), ("r1", "r1-new"));
    assert_eq!(rename.refused, None);
    // Renames stay opt-in: an apply without `rename` (or without `update`)
    // leaves it for later, and says so; one that follows renames leaves
    // none.
    for (update, rename, left) in [
        (false, false, 1),
        (true, false, 1),
        (false, true, 1),
        (true, true, 0),
    ] {
        let options = NetBoxApply {
            update,
            rename,
            ..NetBoxApply::default()
        };
        let not_followed = preview.renames_not_followed(&options);
        assert_eq!(not_followed.len(), left, "update {update}, rename {rename}");
        if left == 1 {
            assert_eq!(&not_followed[0], preview.hosts[0].rename.as_ref().unwrap());
        }
    }

    // An update alone keeps the name.
    sync.run(&mut workspace, true).unwrap();
    assert_eq!(host_of(&root, "Site A/r1.yaml").name, "r1");

    let mut workspace = Workspace::open(&root).unwrap();
    let options = NetBoxApply {
        update: true,
        rename: true,
        ..NetBoxApply::default()
    };
    let report = sync.apply(&mut workspace, &options).unwrap();
    assert_eq!(report.updated.len(), 1, "{report:?}");
    // Its file and id stay: only `name:` changes.
    assert_eq!(host_of(&root, "Site A/r1.yaml").name, "r1-new");
    let preview = sync.preview(&Workspace::open(&root).unwrap()).unwrap();
    assert!(preview.hosts[0].rename.is_none());
}

#[tokio::test]
async fn a_rename_to_the_name_of_another_host_here_is_refused_and_said() {
    let (_temp, root) = workspace();
    let mut workspace = Workspace::open(&root).unwrap();
    NetBoxSync::from_devices(Flavor::NetBox, &[device(1, "r1", "Site A", "10.0.0.1")], "")
        .run(&mut workspace, false)
        .unwrap();
    fs::write(root.join("Site A/r2.yaml"), "address: 192.0.2.2\n").unwrap();
    let sync =
        NetBoxSync::from_devices(Flavor::NetBox, &[device(1, "r2", "Site A", "10.0.0.1")], "");
    let mut workspace = Workspace::open(&root).unwrap();
    let preview = sync.preview(&workspace).unwrap();
    let refused = preview.hosts[0].rename.as_ref().unwrap().refused.clone();
    assert!(
        refused
            .as_deref()
            .is_some_and(|r| r.contains("Site A/r2.yaml")),
        "{refused:?}"
    );
    // A rename no switch can make is not one left for later.
    assert!(preview
        .renames_not_followed(&NetBoxApply::default())
        .is_empty());
    let options = NetBoxApply {
        update: true,
        rename: true,
        ..NetBoxApply::default()
    };
    sync.apply(&mut workspace, &options).unwrap();
    assert_eq!(host_of(&root, "Site A/r1.yaml").name, "r1");
    assert_eq!(read(&root, "Site A/r2.yaml"), "address: 192.0.2.2\n");
}

#[tokio::test]
async fn apply_is_bound_to_the_previewed_digest() {
    use enodix_core::import::netbox::NetBoxApplyError;
    let (_temp, root) = workspace();
    let mut workspace = Workspace::open(&root).unwrap();
    NetBoxSync::from_devices(Flavor::NetBox, &[device(1, "r1", "Site A", "10.0.0.1")], "")
        .run(&mut workspace, false)
        .unwrap();

    let seen =
        NetBoxSync::from_devices(Flavor::NetBox, &[device(1, "r1", "Site A", "10.0.0.2")], "");
    let workspace = Workspace::open(&root).unwrap();
    let digest = seen.preview(&workspace).unwrap().digest;
    assert_eq!(digest.len(), 64, "{digest}");
    assert_eq!(seen.preview(&workspace).unwrap().digest, digest);

    // The system now gives another address than the one reviewed.
    let now =
        NetBoxSync::from_devices(Flavor::NetBox, &[device(1, "r1", "Site A", "10.6.6.6")], "");
    let mut workspace = Workspace::open(&root).unwrap();
    let before = snapshot(&root);
    let options = NetBoxApply {
        update: true,
        expect_digest: Some(digest.clone()),
        ..NetBoxApply::default()
    };
    match now.apply(&mut workspace, &options) {
        Err(NetBoxApplyError::DigestChanged { expected, .. }) => assert_eq!(expected, digest),
        other => panic!("should be refused, not {other:?}"),
    }
    assert_eq!(snapshot(&root), before);

    // What was reviewed is written.
    let report = seen.apply(&mut workspace, &options).unwrap();
    assert_eq!(report.updated.len(), 1, "{report:?}");
    assert!(read(&root, "Site A/r1.yaml").contains("address: 10.0.0.2\n"));
}

#[tokio::test]
async fn a_synced_host_moved_out_of_the_target_folder_is_found_not_created_again() {
    let (_temp, root) = workspace();
    fs::create_dir_all(root.join("NetBox")).unwrap();
    let mut workspace = Workspace::open(&root).unwrap();
    let devices = [device(1, "r1", "Site A", "10.0.0.1")];
    NetBoxSync::from_devices(Flavor::NetBox, &devices, "NetBox")
        .with_source(A)
        .run(&mut workspace, false)
        .unwrap();
    fs::create_dir_all(root.join("Moved")).unwrap();
    fs::rename(
        root.join("NetBox/Site A/r1.yaml"),
        root.join("Moved/r1.yaml"),
    )
    .unwrap();

    let moved = [device(1, "r1", "Site A", "10.0.0.5")];
    let sync = NetBoxSync::from_devices(Flavor::NetBox, &moved, "NetBox").with_source(A);
    let mut workspace = Workspace::open(&root).unwrap();
    let preview = sync.preview(&workspace).unwrap();
    assert!(preview.hosts[0].synced, "{preview:?}");
    assert!(preview.no_longer_in_netbox.is_empty());
    let report = sync.run(&mut workspace, true).unwrap();
    assert!(report.created.is_empty(), "{report:?}");
    assert!(read(&root, "Moved/r1.yaml").contains("address: 10.0.0.5\n"));
    assert!(!root.join("NetBox/Site A/r1.yaml").exists());

    // Another NetBox's device 1, synced into its own folder, is its own
    // host: the moved host records the first system.
    fs::create_dir_all(root.join("Other")).unwrap();
    let other = [device(1, "x1", "Site X", "10.9.0.1")];
    let mut workspace = Workspace::open(&root).unwrap();
    let report = NetBoxSync::from_devices(Flavor::NetBox, &other, "Other")
        .with_source("https://netbox-b.example.com")
        .run(&mut workspace, true)
        .unwrap();
    assert_eq!(report.created.len(), 1, "{report:?}");
    assert!(read(&root, "Moved/r1.yaml").contains("address: 10.0.0.5\n"));
    assert!(files(&root).contains(&"Other/Site X/x1.yaml".to_string()));
}

const A: &str = "https://netbox-a.example.com";

#[tokio::test]
async fn text_fields_that_hide_or_reorder_text_are_left_out_like_names() {
    let mut one = device(1, "r1", "Site A", "10.0.0.1");
    one["serial"] = json!("SN\u{202e}1");
    one["rack"] = json!({ "name": "R\u{1b}[31m1" });
    one["device_type"]["model"] = json!("DCS\u{200b}7050");
    one["description"] = json!("ok \u{2066}text");
    let bad_site = device(2, "r2", "Site\u{202e}B", "10.0.0.2");
    let (_temp, root) = workspace();
    let mut workspace = Workspace::open(&root).unwrap();
    let sync = NetBoxSync::from_devices(Flavor::NetBox, &[one, bad_site], "");
    let preview = sync.preview(&workspace).unwrap();
    assert!(matches!(
        preview.hosts[1].outcome,
        PreviewOutcome::Skip { .. }
    ));
    let report = sync.run(&mut workspace, false).unwrap();
    assert_eq!(report.created.len(), 1, "{report:?}");
    let text = read(&root, "Site A/r1.yaml");
    for bad in ["\u{202e}", "\u{200b}", "\u{2066}", "\u{1b}"] {
        assert!(!text.contains(bad), "{text:?}");
    }
    let host = host_of(&root, "Site A/r1.yaml");
    assert_eq!(host.serial_number, None);
    assert_eq!(host.rack, None);
    assert_eq!(host.model, None);
    assert_eq!(host.description, None);
    assert_eq!(host.vendor.as_deref(), Some("Arista"));
    let said: Vec<&str> = report
        .skipped
        .iter()
        .filter_map(|entry| entry.reason.as_deref())
        .collect();
    for field in ["serial number", "rack", "model", "description"] {
        assert!(
            said.iter().any(|reason| reason.starts_with(field)),
            "{field}: {said:?}"
        );
    }
    assert!(!files(&root).iter().any(|name| name.contains('\u{202e}')));
}

#[test]
fn the_source_a_sync_records_is_the_address_without_query_or_trailing_slash() {
    for (given, recorded) in [
        ("https://NetBox.example.com/", "https://netbox.example.com"),
        (
            " https://netbox.example.com/nb/?x=1 ",
            "https://netbox.example.com/nb",
        ),
        (
            "https://netbox.example.com:8443",
            "https://netbox.example.com:8443",
        ),
    ] {
        assert_eq!(NetBoxQuery::new(given, Flavor::NetBox).source(), recorded);
    }
}

// --- #360 review round: values changed since, the preview's clears --------

fn set_line(root: &Path, file: &str, from: &str, to: &str) {
    let path = root.join(file);
    let text = fs::read_to_string(&path).unwrap();
    assert!(text.contains(from), "{from} not in\n{text}");
    fs::write(&path, text.replacen(from, to, 1)).unwrap();
}

#[tokio::test]
async fn a_value_the_user_changed_after_the_sync_is_not_cleared() {
    let first = device(1, "r1", "Site A", "10.0.0.1");
    let mut second = first.clone();
    second["serial"] = json!("");
    second["custom_fields"] = json!({ "ports": 48 });
    let (_temp, root) = synced_then_updated(
        first,
        |root| {
            set_line(
                root,
                "Site A/r1.yaml",
                "serial_number: SN123",
                "serial_number: SN999",
            );
            set_line(root, "Site A/r1.yaml", "owner: net-team", "owner: my-team");
        },
        second,
    )
    .await;
    let host = host_of(&root, "Site A/r1.yaml");
    assert_eq!(host.serial_number.as_deref(), Some("SN999"));
    assert!(
        host.custom
            .iter()
            .any(|field| field.key == "owner" && field.value == "my-team"),
        "{:?}",
        host.custom
    );
}

/// A sync asks nothing: a host whose comment would go stays as it is, and
/// is named with the reason (#533).
#[tokio::test]
async fn an_update_that_would_remove_a_comment_leaves_the_host_as_it_is() {
    let first = device(1, "r1", "Site A", "10.0.0.1");
    let mut changed = first.clone();
    changed["custom_fields"]["owner"] = json!("noc");
    let file = "Site A/r1.yaml";
    let (_temp, root) = synced_then_updated(
        first,
        |root| {
            let note = |line: &str| format!("{line}  # see the invoice");
            for line in ["serial_number: SN123", "owner: net-team"] {
                set_line(root, file, line, &note(line));
            }
        },
        changed.clone(),
    )
    .await;
    // A value that only changes keeps the comment beside it.
    let before = fs::read_to_string(root.join(file)).unwrap();
    assert!(
        before.contains("owner: noc  # see the invoice\n"),
        "{before}"
    );

    let mut cleared = changed;
    cleared["serial"] = json!("");
    let report = NetBoxSync::from_devices(Flavor::NetBox, &[cleared], "")
        .run(&mut Workspace::open(&root).unwrap(), true)
        .unwrap();
    assert!(report.updated.is_empty(), "{report:?}");
    assert_eq!(
        report.failed[0].reason.as_deref(),
        Some(
            "this would remove the comment \"# see the invoice\" from Site A/r1.yaml, \
             so nothing was saved"
        )
    );
    assert_eq!(fs::read_to_string(root.join(file)).unwrap(), before);
}

#[tokio::test]
async fn a_tag_the_user_had_before_the_system_gave_it_stays_the_users() {
    let mut first = device(1, "r1", "Site A", "10.0.0.1");
    first["tags"] = json!([{ "slug": "core" }]);
    let (_temp, root) = synced_then_updated(
        first.clone(),
        |root| set_line(root, "Site A/r1.yaml", "tags:\n", "tags:\n- watch\n"),
        {
            let mut second = first.clone();
            second["tags"] = json!([{ "slug": "core" }, { "slug": "watch" }]);
            second
        },
    )
    .await;
    // The system gave "watch" after the user had it; now it drops both.
    let mut third = first.clone();
    third["tags"] = json!([]);
    let mut workspace = Workspace::open(&root).unwrap();
    NetBoxSync::from_devices(Flavor::NetBox, &[third], "")
        .run(&mut workspace, true)
        .unwrap();
    assert_eq!(host_of(&root, "Site A/r1.yaml").tags, ["watch"]);
}

#[tokio::test]
async fn the_preview_says_what_an_update_would_clear_and_an_edit_since_changes_the_digest() {
    use enodix_core::import::netbox::NetBoxApplyError;
    let mut first = device(1, "r1", "Site A", "10.0.0.1");
    first["tags"] = json!([{ "slug": "core" }, { "slug": "hold" }]);
    let (_temp, root) = workspace();
    let mut workspace = Workspace::open(&root).unwrap();
    NetBoxSync::from_devices(Flavor::NetBox, &[first.clone()], "")
        .run(&mut workspace, false)
        .unwrap();

    let mut now = first.clone();
    now["tags"] = json!([{ "slug": "core" }]);
    now["serial"] = json!("");
    now["custom_fields"] = json!({ "ports": 48 });
    let sync = NetBoxSync::from_devices(Flavor::NetBox, &[now], "");
    let workspace = Workspace::open(&root).unwrap();
    let preview = sync.preview(&workspace).unwrap();
    let clears = preview.hosts[0].clears_on_update.clone().expect("clears");
    assert_eq!(clears.fields, ["serial_number"]);
    assert_eq!(clears.tags, ["hold"]);
    assert_eq!(clears.custom, ["owner"]);
    assert_eq!(preview.hosts[0].device.as_deref(), Some("1"));

    // Someone corrects the serial after the review: the digest changes and
    // the reviewed apply writes nothing.
    set_line(
        &root,
        "Site A/r1.yaml",
        "serial_number: SN123",
        "serial_number: SN124",
    );
    let mut workspace = Workspace::open(&root).unwrap();
    let after = sync.preview(&workspace).unwrap();
    assert_ne!(after.digest, preview.digest);
    assert_eq!(
        after.hosts[0].clears_on_update.as_ref().unwrap().fields,
        Vec::<String>::new()
    );
    let before = snapshot(&root);
    let options = NetBoxApply {
        update: true,
        expect_digest: Some(preview.digest.clone()),
        ..NetBoxApply::default()
    };
    assert!(matches!(
        sync.apply(&mut workspace, &options),
        Err(NetBoxApplyError::DigestChanged { .. })
    ));
    assert_eq!(snapshot(&root), before);
}

#[tokio::test]
async fn any_edit_of_a_host_an_update_would_rewrite_changes_the_digest() {
    let (_temp, root) = workspace();
    let mut workspace = Workspace::open(&root).unwrap();
    let devices = [device(1, "r1", "Site A", "10.0.0.1")];
    NetBoxSync::from_devices(Flavor::NetBox, &devices, "")
        .run(&mut workspace, false)
        .unwrap();
    let sync = NetBoxSync::from_devices(Flavor::NetBox, &devices, "");
    let digest = sync
        .preview(&Workspace::open(&root).unwrap())
        .unwrap()
        .digest;
    let path = root.join("Site A/r1.yaml");
    let text = fs::read_to_string(&path).unwrap();
    fs::write(&path, format!("{text}building: B2\n")).unwrap();
    assert_ne!(
        sync.preview(&Workspace::open(&root).unwrap())
            .unwrap()
            .digest,
        digest
    );
}

#[tokio::test]
async fn the_digest_does_not_depend_on_the_order_the_system_lists_devices_in() {
    let (_temp, root) = workspace();
    let workspace = Workspace::open(&root).unwrap();
    let one = device(1, "r1", "Site A", "10.0.0.1");
    let two = device(2, "r2", "Site B", "10.0.0.2");
    let a = NetBoxSync::from_devices(Flavor::NetBox, &[one.clone(), two.clone()], "");
    let b = NetBoxSync::from_devices(Flavor::NetBox, &[two, one], "");
    assert_eq!(
        a.preview(&workspace).unwrap().digest,
        b.preview(&workspace).unwrap().digest
    );
}

#[tokio::test]
async fn in_the_target_folder_a_host_of_another_system_is_not_this_ones() {
    let (_temp, root) = workspace();
    let mut workspace = Workspace::open(&root).unwrap();
    NetBoxSync::from_devices(Flavor::NetBox, &[device(1, "r1", "Site A", "10.0.0.1")], "")
        .with_source(A)
        .run(&mut workspace, false)
        .unwrap();
    let other =
        NetBoxSync::from_devices(Flavor::NetBox, &[device(1, "x1", "Site A", "10.9.0.1")], "")
            .with_source("https://netbox-b.example.com");
    let mut workspace = Workspace::open(&root).unwrap();
    let preview = other.preview(&workspace).unwrap();
    assert!(!preview.hosts[0].synced, "{preview:?}");
    assert!(preview.no_longer_in_netbox.is_empty(), "{preview:?}");
    let report = other.run(&mut workspace, true).unwrap();
    assert_eq!(report.created.len(), 1, "{report:?}");
    assert!(read(&root, "Site A/r1.yaml").contains("address: 10.0.0.1\n"));
}

#[tokio::test]
async fn a_value_screened_out_keeps_the_value_here_and_says_so() {
    let first = device(1, "r1", "Site A", "10.0.0.1");
    let mut second = first.clone();
    second["serial"] = json!("SN\u{202e}9");
    second["custom_fields"] = json!({ "owner": "a\u{200b}b", "ports": 48 });
    let (_temp, root) = workspace();
    let mut workspace = Workspace::open(&root).unwrap();
    NetBoxSync::from_devices(Flavor::NetBox, &[first], "")
        .run(&mut workspace, false)
        .unwrap();
    let mut workspace = Workspace::open(&root).unwrap();
    let report = NetBoxSync::from_devices(Flavor::NetBox, &[second.clone()], "")
        .run(&mut workspace, true)
        .unwrap();
    let host = host_of(&root, "Site A/r1.yaml");
    assert_eq!(host.serial_number.as_deref(), Some("SN123"));
    assert!(host
        .custom
        .iter()
        .any(|field| field.key == "owner" && field.value == "net-team"));
    assert!(report.skipped.iter().any(|entry| entry
        .reason
        .as_deref()
        .is_some_and(|reason| reason.starts_with("serial number") && reason.contains("kept"))));

    // When the system clears it for good, the sync's value is cleared.
    let mut third = second;
    third["serial"] = json!("");
    third["custom_fields"] = json!({ "ports": 48 });
    let mut workspace = Workspace::open(&root).unwrap();
    NetBoxSync::from_devices(Flavor::NetBox, &[third], "")
        .run(&mut workspace, true)
        .unwrap();
    let host = host_of(&root, "Site A/r1.yaml");
    assert_eq!(host.serial_number, None);
    assert!(!host.custom.iter().any(|field| field.key == "owner"));
}

/// `Site B/r1.yaml` as synced from [`A`], and a copy of it by hand at `copy`
/// with an address of its own.
fn synced_and_copied(root: &Path, flavor: Flavor, copy: &str) {
    let mut workspace = Workspace::open(root).unwrap();
    NetBoxSync::from_devices(flavor, &[site_b_device(flavor, 1, "10.0.0.1")], "")
        .with_source(A)
        .run(&mut workspace, false)
        .unwrap();
    let copied = read(root, "Site B/r1.yaml").replace("10.0.0.1", "10.9.9.9");
    let copy = root.join(copy);
    fs::create_dir_all(copy.parent().unwrap()).unwrap();
    fs::write(copy, copied).unwrap();
}

/// A device called r1 at Site B, as `flavor` gives it.
fn site_b_device(flavor: Flavor, id: u32, ip: &str) -> Value {
    let mut device = device(id, "r1", "Site B", ip);
    if flavor == Flavor::Nautobot {
        let site = device.as_object_mut().unwrap().remove("site").unwrap();
        device["location"] = site;
    }
    device
}

fn failure(outcome: &PreviewOutcome) -> &str {
    match outcome {
        PreviewOutcome::Fail { reason } => reason,
        other => panic!("not a failure: {other:?}"),
    }
}

#[test]
fn two_hosts_with_one_device_id_are_both_named_and_neither_is_updated() {
    for (flavor, marker) in [
        (Flavor::NetBox, "netbox_id"),
        (Flavor::Nautobot, "nautobot_id"),
    ] {
        let (_temp, root) = workspace();
        synced_and_copied(&root, flavor, "Branch/b1.yaml");
        let before = snapshot(&root);
        let expected = format!(
            "`{marker}` 1 is in `Branch/b1.yaml` and `Site B/r1.yaml`: remove it from one of them"
        );

        let mut workspace = Workspace::open(&root).unwrap();
        let problems = workspace.problems();
        assert_eq!(problems.len(), 1, "{problems:?}");
        assert_eq!(problems[0].file, "Branch/b1.yaml");
        assert_eq!(problems[0].message, expected);

        let sync = NetBoxSync::from_devices(flavor, &[site_b_device(flavor, 1, "10.0.0.2")], "")
            .with_source(A);
        let preview = sync.preview(&workspace).unwrap();
        assert_eq!(failure(&preview.hosts[0].outcome), expected);
        assert!(!preview.hosts[0].synced);
        assert!(preview.hosts[0].rename.is_none());
        assert!(preview.no_longer_in_netbox.is_empty(), "{preview:?}");

        for options in [
            NetBoxApply::default(),
            NetBoxApply {
                update: true,
                rename: true,
                expect_digest: Some(preview.digest.clone()),
            },
        ] {
            let report = sync.apply(&mut workspace, &options).unwrap();
            assert!(report.created.is_empty() && report.updated.is_empty());
            assert_eq!(report.failed.len(), 1, "{report:?}");
            assert_eq!(report.failed[0].reason.as_deref(), Some(&*expected));
            assert_eq!(snapshot(&root), before);
        }

        // Without the id in the copy, the original is the device's again.
        let copy = root.join("Branch/b1.yaml");
        let text = fs::read_to_string(&copy).unwrap();
        let without: Vec<&str> = text.lines().filter(|line| !line.contains(marker)).collect();
        fs::write(&copy, without.join("\n")).unwrap();
        let mut workspace = Workspace::open(&root).unwrap();
        assert!(
            workspace.problems().is_empty(),
            "{:?}",
            workspace.problems()
        );
        let report = sync.run(&mut workspace, true).unwrap();
        assert_eq!(report.updated.len(), 1, "{report:?}");
        assert!(read(&root, "Site B/r1.yaml").contains("address: 10.0.0.2\n"));
        assert!(read(&root, "Branch/b1.yaml").contains("address: 10.9.9.9\n"));
    }
}

#[test]
fn another_device_with_the_name_of_a_shared_ids_host_is_refused() {
    let (_temp, root) = workspace();
    synced_and_copied(&root, Flavor::NetBox, "Branch/b1.yaml");
    let before = snapshot(&root);
    let devices = [
        site_b_device(Flavor::NetBox, 2, "10.0.0.7"),
        device(1, "r1-new", "Site B", "10.0.0.2"),
    ];
    let mut workspace = Workspace::open(&root).unwrap();
    let report = NetBoxSync::from_devices(Flavor::NetBox, &devices, "")
        .with_source(A)
        .run(&mut workspace, true)
        .unwrap();
    assert_eq!(report.failed.len(), 2, "{report:?}");
    assert!(report
        .failed
        .iter()
        .any(|entry| entry.reason.as_deref().is_some_and(|reason| {
            reason.contains("Site B/r1.yaml") && reason.contains("belongs to NetBox device 1")
        })));
    assert_eq!(snapshot(&root), before);
}

#[test]
fn a_copy_outside_the_target_folder_counts_and_long_paths_are_named_whole() {
    let (_temp, root) = workspace();
    let long = format!("{}/{}/b1.yaml", "a".repeat(180), "b".repeat(180));
    synced_and_copied(&root, Flavor::NetBox, &long);
    let workspace = Workspace::open(&root).unwrap();
    let devices = [site_b_device(Flavor::NetBox, 1, "10.0.0.2")];
    let preview = NetBoxSync::from_devices(Flavor::NetBox, &devices, "Site B")
        .with_source(A)
        .preview(&workspace)
        .unwrap();
    let reason = failure(&preview.hosts[0].outcome);
    assert!(reason.contains(&format!("`{long}`")), "{reason}");
    assert!(reason.contains("`Site B/r1.yaml`"), "{reason}");
}

#[test]
fn equal_ids_of_two_systems_are_no_problem() {
    let (_temp, root) = workspace();
    for (folder, source) in [("One", A), ("Two", "https://netbox-b.example.com")] {
        fs::create_dir_all(root.join(folder)).unwrap();
        let mut workspace = Workspace::open(&root).unwrap();
        NetBoxSync::from_devices(
            Flavor::NetBox,
            &[device(1, "r1", "Site", "10.0.0.1")],
            folder,
        )
        .with_source(source)
        .run(&mut workspace, false)
        .unwrap();
    }
    // Nor are ids without a record: they may be two systems'.
    for name in ["x", "y"] {
        fs::write(
            root.join(format!("{name}.yaml")),
            "address: 10.0.0.9\ncustom:\n  netbox_id: 7\n",
        )
        .unwrap();
    }
    let workspace = Workspace::open(&root).unwrap();
    assert!(
        workspace.problems().is_empty(),
        "{:?}",
        workspace.problems()
    );
}

#[test]
fn many_copies_are_counted_after_the_first_five() {
    let (_temp, root) = workspace();
    synced_and_copied(&root, Flavor::NetBox, "Copy/c0.yaml");
    let text = read(&root, "Copy/c0.yaml");
    for n in 1..7 {
        fs::write(root.join(format!("Copy/c{n}.yaml")), &text).unwrap();
    }
    let workspace = Workspace::open(&root).unwrap();
    assert_eq!(
        workspace.problems()[0].message,
        "`netbox_id` 1 is in `Copy/c0.yaml`, `Copy/c1.yaml`, `Copy/c2.yaml`, `Copy/c3.yaml`, \
         `Copy/c4.yaml` and 3 more: remove it from all but one of them"
    );
}

#[test]
fn hosts_without_a_record_that_share_an_id_are_refused_by_the_sync() {
    // One of them, then both, as an earlier version wrote them.
    for without in [
        vec!["Branch/b1.yaml"],
        vec!["Branch/b1.yaml", "Site B/r1.yaml"],
    ] {
        let (_temp, root) = workspace();
        synced_and_copied(&root, Flavor::NetBox, "Branch/b1.yaml");
        for file in without {
            let text = read(&root, file);
            let (kept, _) = text.split_once("netbox_sync:").unwrap();
            assert!(kept.contains("netbox_id"), "{text}");
            fs::write(root.join(file), kept).unwrap();
        }
        let before = snapshot(&root);
        let mut workspace = Workspace::open(&root).unwrap();
        let devices = [site_b_device(Flavor::NetBox, 1, "10.0.0.2")];
        let report = NetBoxSync::from_devices(Flavor::NetBox, &devices, "")
            .with_source(A)
            .run(&mut workspace, true)
            .unwrap();
        assert_eq!(report.failed.len(), 1, "{report:?}");
        assert_eq!(snapshot(&root), before);
    }
}

#[tokio::test]
async fn an_answer_whose_values_take_very_much_memory_is_refused() {
    let one = format!(
        r#"{{"results":[{{"id":1,"name":"r1","custom_fields":{{"x":[{}{{}}]}}}}]}}"#,
        r#"{"":0},"#.repeat(500_000)
    );
    let server =
        TestHttpServer::handling(move |_: &Request| Reply::Status(200, one.clone().into_bytes()))
            .await;
    let error = fetch(&server, Flavor::NetBox).await.unwrap_err();
    assert!(error.to_string().contains("too large"), "{error}");
}

#[tokio::test]
async fn what_is_read_of_a_device_gives_the_host_the_whole_answer_gives() {
    let whole = device(1, "r1", "Site A", "10.0.0.1");
    let server = netbox(vec![whole.clone()]).await;
    let read = fetch(&server, Flavor::NetBox).await.unwrap();
    let (_temp, root) = workspace();
    let workspace = Workspace::open(&root).unwrap();
    let preview = |devices: &[Value]| {
        NetBoxSync::from_devices(Flavor::NetBox, devices, "")
            .preview(&workspace)
            .unwrap()
    };
    assert_eq!(preview(&read), preview(&[whole]));
}

#[test]
fn very_many_tags_of_a_device_are_read_at_once() {
    let started = std::time::Instant::now();
    let mut one = device(1, "r1", "Site A", "10.0.0.1");
    one["tags"] = (0..100_000).map(|n| json!(format!("t{n}"))).collect();
    let (_temp, root) = workspace();
    let workspace = Workspace::open(&root).unwrap();
    let preview = NetBoxSync::from_devices(Flavor::NetBox, &[one], "")
        .preview(&workspace)
        .unwrap();
    assert_eq!(
        preview.hosts[0].host.host.as_ref().unwrap().tags.len(),
        100_000
    );
    let took = started.elapsed();
    assert!(took.as_secs() < 30, "{took:?}");
}

#[test]
fn a_device_whose_id_holds_a_line_break_is_not_imported() {
    let mut one = device(1, "r1", "Site A", "10.0.0.1");
    one["id"] = json!("7\nreload");
    let (_temp, root) = workspace();
    let workspace = Workspace::open(&root).unwrap();
    for flavor in [Flavor::NetBox, Flavor::Nautobot] {
        let preview = NetBoxSync::from_devices(flavor, std::slice::from_ref(&one), "")
            .preview(&workspace)
            .unwrap();
        let PreviewOutcome::Skip { reason } = &preview.hosts[0].outcome else {
            panic!("{:?}", preview.hosts[0].outcome);
        };
        assert!(reason.contains(r"the id 7\u{a}reload"), "{reason}");
    }
}
