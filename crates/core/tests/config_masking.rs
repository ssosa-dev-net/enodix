//! Masking secrets on export (#163, part 4): what leaves the app (a copy
//! saved to a folder, the text for the clipboard, the git store's commits)
//! has its passwords, keys, community strings and hashes replaced, and the
//! kept versions are never changed.

use std::fs;
use std::path::Path;
use std::process::Command;

use enodix_core::configs::{mask_secrets, ConfigStore, SaveOutcome, MASK};
use enodix_core::workspace::HostId;
use tempfile::TempDir;

/// Asserts that masking `line` gives `expected` (with `<masked>` for the
/// secret) and that masking again changes nothing.
fn masks(line: &str, expected: &str) {
    let masked = mask_secrets(line);
    assert_eq!(masked, expected, "for {line:?}");
    assert_eq!(mask_secrets(&masked), masked, "twice for {line:?}");
}

#[test]
fn cisco_ios_passwords_secrets_and_hashes() {
    masks(
        "enable secret 5 $1$mERr$hx5rVt7rPNoS4wqbXKX7m0",
        "enable secret 5 <masked>",
    );
    masks(
        "enable secret 9 $9$abc$defghijk",
        "enable secret 9 <masked>",
    );
    masks("enable secret 8 $8$salt$hash/x", "enable secret 8 <masked>");
    masks("enable secret cisco123", "enable secret <masked>");
    masks(
        "enable password 7 0822455D0A16",
        "enable password 7 <masked>",
    );
    masks("enable password 1234", "enable password <masked>");
    masks(
        "username admin privilege 15 secret 9 $9$xyz$abc",
        "username admin privilege 15 secret 9 <masked>",
    );
    masks(
        "username bob password 7 104D000A0618 role network-admin",
        "username bob password 7 <masked> role network-admin",
    );
    masks(" password 7 05080F1C2243", " password 7 <masked>");
    masks(
        " neighbor 10.0.0.2 password 7 060506324F41",
        " neighbor 10.0.0.2 password 7 <masked>",
    );
    masks(
        " ip ospf message-digest-key 1 md5 7 0822455D0A16",
        " ip ospf message-digest-key 1 md5 7 <masked>",
    );
    masks(
        " ip ospf authentication-key s3cret",
        " ip ospf authentication-key <masked>",
    );
    masks(
        "ntp authentication-key 1 md5 s3cret",
        "ntp authentication-key 1 md5 <masked>",
    );
    masks("  key-string 7 0822455D0A16", "  key-string 7 <masked>");
}

#[test]
fn snmp_communities_and_users() {
    masks(
        "snmp-server community public RO 10",
        "snmp-server community <masked> RO 10",
    );
    masks(
        "snmp-server community s3cret view v1 rw",
        "snmp-server community <masked> view v1 rw",
    );
    masks(
        "snmp-server host 10.1.1.1 version 2c monitor",
        "snmp-server host 10.1.1.1 version 2c <masked>",
    );
    masks(
        "snmp-server host 10.1.1.1 traps public",
        "snmp-server host 10.1.1.1 traps <masked>",
    );
    masks(
        "snmp-server user ops grp v3 auth sha 0xAB12 priv aes 128 0xCD34",
        "snmp-server user ops grp v3 auth sha <masked> priv aes 128 <masked>",
    );
}

#[test]
fn tacacs_and_radius_keys() {
    masks(
        "tacacs-server host 10.0.0.5 key 7 0822455D0A16",
        "tacacs-server host 10.0.0.5 key 7 <masked>",
    );
    masks("radius-server key s3cret", "radius-server key <masked>");
    masks(
        "radius-server key 7 \"abc def\"",
        "radius-server key 7 <masked>",
    );
    // The key of a `tacacs server` block is a line of its own.
    masks(" key 7 0822455D0A16", " key 7 <masked>");
    masks(
        " server-private 10.0.0.9 key 7 0822455D0A16",
        " server-private 10.0.0.9 key 7 <masked>",
    );
}

#[test]
fn pre_shared_keys() {
    masks(
        "crypto isakmp key 6 s3cretkey address 203.0.113.1",
        "crypto isakmp key 6 <masked> address 203.0.113.1",
    );
    masks(
        " pre-shared-key local 7 0822455D0A16",
        " pre-shared-key local 7 <masked>",
    );
    masks(
        "set security ike policy p1 pre-shared-key ascii-text \"$9$abcdEF\"",
        "set security ike policy p1 pre-shared-key ascii-text <masked>",
    );
}

#[test]
fn junos_secrets() {
    masks(
        "set system root-authentication encrypted-password \"$6$abc$def\"",
        "set system root-authentication encrypted-password <masked>",
    );
    masks(
        "                encrypted-password \"$1$abc$def\"; ## SECRET-DATA",
        "                encrypted-password <masked>; ## SECRET-DATA",
    );
    masks(
        "set system tacplus-server 10.0.0.5 secret \"$9$hunter2\"",
        "set system tacplus-server 10.0.0.5 secret <masked>",
    );
    masks(
        "set snmp community public authorization read-only",
        "set snmp community <masked> authorization read-only",
    );
    masks(
        "set protocols bgp group x authentication-key \"$9$abc\"",
        "set protocols bgp group x authentication-key <masked>",
    );
}

#[test]
fn arista_and_nx_os() {
    masks(
        "enable secret sha512 $6$salt$longhashvalue",
        "enable secret sha512 <masked>",
    );
    masks(
        "username admin role network-admin secret sha512 $6$salt$longhash",
        "username admin role network-admin secret sha512 <masked>",
    );
    masks(
        "username admin password 5 $5$salt$hash role network-admin",
        "username admin password 5 <masked> role network-admin",
    );
    masks(
        "tacacs-server key 7 \"WtIlHb4u\"",
        "tacacs-server key 7 <masked>",
    );
    masks(
        "snmp-server community public group network-operator",
        "snmp-server community <masked> group network-operator",
    );
}

#[test]
fn free_text_and_everything_else_is_left_alone() {
    let text = "hostname core-1\r\n!\r\ninterface Gi0/1\r\n description reset the password and key\r\n ip address 10.0.0.1 255.255.255.0\r\n! enable secret 5 $1$abc is in the vault\r\nservice password-encryption\r\ncrypto key generate rsa\r\nlogin local\r\n\r\nend\r\n";
    assert_eq!(mask_secrets(text), text);
}

#[test]
fn lines_and_line_endings_are_kept() {
    let text = "a\r\nenable secret x\r\n\r\nb";
    assert_eq!(mask_secrets(text), "a\r\nenable secret <masked>\r\n\r\nb");
    assert_eq!(MASK, "<masked>");
}

#[test]
fn review_cases_secrets_the_first_rules_missed() {
    // NX-OS and Arista SNMPv3 keys: the privacy algorithm is optional.
    masks(
        "snmp-server user admin network-admin auth md5 0xAB priv 0xCD localizedkey",
        "snmp-server user admin network-admin auth md5 <masked> priv <masked> localizedkey",
    );
    masks(
        "snmp-server user ops grp v3 auth sha 0xAB priv aes-128 0xCD",
        "snmp-server user ops grp v3 auth sha <masked> priv aes-128 <masked>",
    );
    masks(
        "snmp-server user ops grp v3 auth sha 0xAB priv aes256 0xCD",
        "snmp-server user ops grp v3 auth sha <masked> priv aes256 <masked>",
    );
    // A group's `priv` level is no key.
    masks(
        "snmp-server group g v3 priv read v1default",
        "snmp-server group g v3 priv read v1default",
    );
    // Pre-shared keys by address, and the WLAN key.
    masks(
        "pre-shared-key address 0.0.0.0 0.0.0.0 key cisco123",
        "pre-shared-key address 0.0.0.0 0.0.0.0 key <masked>",
    );
    masks(
        "security wpa psk set-key ascii 0 s3cretpsk",
        "security wpa psk set-key ascii 0 <masked>",
    );
    // A privilege level before the password.
    masks(
        "enable password level 15 cisco",
        "enable password level 15 <masked>",
    );
}

#[test]
fn keywords_and_structure_are_not_masked() {
    masks("            password {", "            password {");
    masks(
        "set system login password format sha512",
        "set system login password format sha512",
    );
    masks(
        "set system login password minimum-length 8",
        "set system login password minimum-length 8",
    );
    masks("password encryption aes", "password encryption aes");
    // Key chains keep their ids; the key-encryption key is masked.
    masks("key chain KC", "key chain KC");
    masks(" key 1", " key 1");
    masks(
        "key config-key password-encrypt s3cret",
        "key config-key password-encrypt <masked>",
    );
    // The SNMPv3 user of a trap host is no community.
    masks(
        "snmp-server host 10.1.1.1 version 3 auth user1",
        "snmp-server host 10.1.1.1 version 3 auth user1",
    );
}

#[test]
fn a_keyword_after_a_type_or_a_level_is_the_secret() {
    masks(
        "username bob password 0 encryption",
        "username bob password 0 <masked>",
    );
    masks("enable secret 0 policy", "enable secret 0 <masked>");
    masks(
        "enable password level 15 format",
        "enable password level 15 <masked>",
    );
    masks(
        "snmp-server community version RO",
        "snmp-server community <masked> RO",
    );
}

fn host() -> HostId {
    HostId::new("Site/r1.yaml")
}

const CONFIG: &str = "hostname r1\nenable secret 5 $1$abc$def\nsnmp-server community public RO\n";

#[test]
fn a_masked_copy_hides_secrets_and_the_kept_version_does_not_change() {
    let temp = TempDir::new().unwrap();
    let store = ConfigStore::new(temp.path().join("configs"));
    let saved = store.save("ws", &host(), CONFIG, None).unwrap();
    let SaveOutcome::Saved { version } = saved else {
        panic!("saved")
    };
    let to = TempDir::new().unwrap();

    let copy = store
        .export_masked("ws", &host(), &version, to.path(), true)
        .unwrap();
    assert_eq!(
        fs::read_to_string(copy).unwrap(),
        "hostname r1\nenable secret 5 <masked>\nsnmp-server community <masked> RO\n"
    );
    // Unmasked is the exact kept text, and so is the version itself.
    let plain = store.export("ws", &host(), &version, to.path()).unwrap();
    assert_eq!(fs::read_to_string(plain).unwrap(), CONFIG);
    assert_eq!(store.read("ws", &host(), &version).unwrap(), CONFIG);
    // The diff of the app still compares the real text.
    let changed = CONFIG.replace("$1$abc$def", "$1$new$hash");
    let SaveOutcome::Saved { version: second } = store.save("ws", &host(), &changed, None).unwrap()
    else {
        panic!("saved")
    };
    let diff = store.diff("ws", &host(), &version, &second).unwrap();
    assert!(diff
        .iter()
        .any(|line| format!("{line:?}").contains("$1$new")));
}

#[test]
fn the_text_for_the_clipboard_is_masked_when_asked() {
    let temp = TempDir::new().unwrap();
    let store = ConfigStore::new(temp.path().join("configs"));
    let SaveOutcome::Saved { version } = store.save("ws", &host(), CONFIG, None).unwrap() else {
        panic!("saved")
    };

    let real = store
        .read_for_export("ws", &host(), &version, false)
        .unwrap();
    assert_eq!(real, CONFIG);
    let masked = store
        .read_for_export("ws", &host(), &version, true)
        .unwrap();
    assert!(!masked.contains("$1$abc") && !masked.contains("public"));
}

fn git_installed() -> bool {
    Command::new("git").arg("--version").output().is_ok()
}

fn git(folder: &Path, args: &[&str]) -> String {
    let output = Command::new("git")
        .arg("-C")
        .arg(folder)
        .args(args)
        .output()
        .expect("git runs");
    assert!(output.status.success(), "git {args:?}");
    String::from_utf8_lossy(&output.stdout).into_owned()
}

fn repository(temp: &TempDir) -> std::path::PathBuf {
    let folder = temp.path().join("repo");
    fs::create_dir_all(&folder).unwrap();
    git(&folder, &["init", "-q"]);
    for (key, value) in [
        ("user.name", "Tester"),
        ("user.email", "tester@example.com"),
        ("commit.gpgsign", "false"),
    ] {
        git(&folder, &["config", key, value]);
    }
    folder
}

fn committed_text(repo: &Path) -> String {
    let files = git(repo, &["ls-files"]);
    let file = files.lines().next().expect("one file").to_string();
    git(repo, &["show", &format!("HEAD:{file}")])
}

#[test]
fn the_git_store_commits_masked_text_by_default_and_the_real_one_when_off() {
    if !git_installed() {
        eprintln!("skipped: git is not on the PATH");
        return;
    }
    let temp = TempDir::new().unwrap();
    let repo = repository(&temp);
    let store = ConfigStore::new(temp.path().join("configs"));
    store.set_git_repository(Some(repo.clone()));
    assert!(store.git_masking(), "on as it starts");
    store.save("ws", &host(), CONFIG, None).unwrap();

    store.commit_run("ws", &[host()], "Config backup").unwrap();
    let text = committed_text(&repo);
    assert_eq!(
        text,
        "hostname r1\nenable secret 5 <masked>\nsnmp-server community <masked> RO\n"
    );
    assert!(!git(&repo, &["log", "-p"]).contains("$1$abc"));

    // A changed secret alone is no change in a masked repository.
    store
        .save("ws", &host(), &CONFIG.replace("$1$abc$def", "$1$x$y"), None)
        .unwrap();
    store.commit_run("ws", &[host()], "Config backup").unwrap();
    assert_eq!(git(&repo, &["rev-list", "--count", "HEAD"]).trim(), "1");

    // Off: the repository holds the real text from then on.
    store.set_git_masking(false);
    store.commit_run("ws", &[host()], "Config backup").unwrap();
    assert!(committed_text(&repo).contains("$1$x$y"));
    // The kept versions were never changed.
    let versions = store.versions("ws", &host()).unwrap();
    assert_eq!(versions.len(), 2);
}
