//! Masking secrets on export (#163, part 4): what leaves the app (a copy
//! saved to a folder, the text for the clipboard, the git store's commits)
//! has its passwords, keys, community strings and hashes replaced, and the
//! kept versions are never changed.

use std::fs;
use std::path::Path;
use std::process::Command;

use enodix_core::configs::{mask_config, mask_secrets, ConfigStore, MaskRules, SaveOutcome, MASK};
use enodix_core::platform::built_in_platforms;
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

// #346: the forms two reviews found masking let through.

#[test]
fn snmp_hosts_in_a_vrf_mask_the_community_not_the_vrf() {
    masks(
        "snmp-server host 10.0.0.1 vrf MGMT version 2c S3cretComm",
        "snmp-server host 10.0.0.1 vrf MGMT version 2c <masked>",
    );
    masks(
        "snmp-server host 10.0.0.1 vrf MGMT informs version 2c S3cretComm udp-port 162",
        "snmp-server host 10.0.0.1 vrf MGMT informs version 2c <masked> udp-port 162",
    );
    masks(
        "snmp-server host 10.0.0.1 vrf MGMT version 3 priv ops",
        "snmp-server host 10.0.0.1 vrf MGMT version 3 priv ops",
    );
}

#[test]
fn a_type_with_a_letter_is_a_type_and_its_cipher_is_masked() {
    // EOS prints type 8a (AES) for its keys.
    masks(
        "tacacs-server key 8a xL2r9WQkTiRNs6mZ1oYc0w==",
        "tacacs-server key 8a <masked>",
    );
    masks(
        "radius-server host 10.0.0.9 vrf MGMT key 8a 4bXk2Pzq7Ro9vUfW1Hy3sA==",
        "radius-server host 10.0.0.9 vrf MGMT key 8a <masked>",
    );
    masks(
        "   neighbor 10.0.0.2 password 8a 9jK2l3Mn4oP5qR6s7tU8vw==",
        "   neighbor 10.0.0.2 password 8a <masked>",
    );
    // `key` alone in a server block, whatever its type.
    masks("   key 8a 0zX1cV2bN3mA4sD5fG6h==", "   key 8a <masked>");
    masks("   key 8 $8$aBcD$eFgHiJkLmN", "   key 8 <masked>");
    masks(" key 6 KLMNOPQRSTUVWX", " key 6 <masked>");
}

#[test]
fn clear_text_runs_to_the_end_of_the_line() {
    masks(
        "username admin password 0 My Pass Phrase",
        "username admin password 0 <masked>",
    );
    masks(
        "username admin privilege 15 secret 0 two words",
        "username admin privilege 15 secret 0 <masked>",
    );
    masks("enable password My Pass", "enable password <masked>");
    masks(" password line pass word", " password <masked>");
    masks(
        "tacacs-server key 0 shared key text",
        "tacacs-server key 0 <masked>",
    );
    // FRR's vtysh passwords.
    masks("password zebra", "password <masked>");
    masks("enable password zebra", "enable password <masked>");
    // Not a password: the keyword words stay.
    masks("password encryption aes", "password encryption aes");
    masks("password strength-check", "password strength-check");
}

#[test]
fn private_keys_between_begin_and_end_become_one_mark() {
    // NX-OS, EOS and Linux print PEM blocks as they are.
    let text = "hostname r1\n\
crypto key import rsa k1 pem\n\
-----BEGIN RSA PRIVATE KEY-----\n\
MIIEpAIBAAKCAQEAu1SU1LfVLPHCozMxH2Mo4lgOEePzNm0tRgeLezV6ffAt0gun\n\
VTLw7onLRnrq0/IzW7yWR7QkrmBL7jTKEn5u+qKhbwKfBstIs+bMY2Zkp18gnTxK\n\
-----END RSA PRIVATE KEY-----\n\
interface Ethernet1\n";
    let expected = "hostname r1\n\
crypto key import rsa k1 pem\n\
-----BEGIN RSA PRIVATE KEY-----\n\
<masked>\n\
-----END RSA PRIVATE KEY-----\n\
interface Ethernet1\n";
    masks(text, expected);

    // Indented and with CRLF, an OpenSSH key and a certificate.
    let text = "  -----BEGIN OPENSSH PRIVATE KEY-----\r\n  b3BlbnNzaC1rZXktdjEAAAAABG5vbmU=\r\n  AAAAC3NzaC1lZDI1NTE5AAAAIGx==\r\n  -----END OPENSSH PRIVATE KEY-----\r\n-----BEGIN CERTIFICATE-----\r\nMIIBszCCAVmgAwIBAgIUeM\r\n-----END CERTIFICATE-----\r\n";
    masks(
        text,
        "  -----BEGIN OPENSSH PRIVATE KEY-----\r\n  <masked>\r\n  -----END OPENSSH PRIVATE KEY-----\r\n-----BEGIN CERTIFICATE-----\r\n<masked>\r\n-----END CERTIFICATE-----\r\n",
    );
}

#[test]
fn junos_certificates_and_keys_in_quotes_are_masked() {
    let text = "set security pki local-certificate web certificate \"-----BEGIN CERTIFICATE-----\n\
MIIDdzCCAl+gAwIBAgIEbVYt0zANBgkqhkiG9w0BAQsFADBsMRAwDgYDVQQGEwdV\n\
-----END CERTIFICATE-----\n\"\n\
set security pki local-certificate web private-key \"-----BEGIN PRIVATE KEY-----\n\
MIIEvQIBADANBgkqhkiG9w0BAQEFAASCBKcwggSjAgEAAoIBAQC7VJTUt9Us8cKj\n\
-----END PRIVATE KEY-----\n\"\n\
set system host-name vmx1\n";
    let masked = mask_secrets(text);
    assert!(!masked.contains("MII"), "{masked}");
    assert!(masked.contains("set system host-name vmx1\n"), "{masked}");
    assert!(masked.contains("-----BEGIN PRIVATE KEY-----\n<masked>\n-----END PRIVATE KEY-----"));
    assert_eq!(mask_secrets(&masked), masked);
}

#[test]
fn a_block_with_no_end_is_masked_to_the_end() {
    masks(
        "hostname r1\n-----BEGIN EC PRIVATE KEY-----\nMHcCAQEEIIr\nhostname cut\n",
        "hostname r1\n-----BEGIN EC PRIVATE KEY-----\n<masked>",
    );
}

#[test]
fn ios_certificate_chains_in_hex_become_one_mark() {
    let text = "crypto pki certificate chain TP-self-signed-4108271926\n\
 certificate self-signed 01\n\
  3082032E 30820216 A0030201 02020101 300D0609 2A864886 F70D0101 05050030\n\
  30312E30 2C060355 04031325 494F532D 53656C66 2D536967 6E65642D 43657274\n\
  B5A3\n\
  \tquit\n\
crypto key pubkey-chain rsa\n\
 named-key peer1\n\
  key-string\n\
   30820122 300D0609 2A864886 F70D0101 01050003 82010F00 3082010A 02820101\n\
   00C7E8A4\n\
  quit\n\
!\n";
    let expected = "crypto pki certificate chain TP-self-signed-4108271926\n\
 certificate self-signed 01\n\
  <masked>\n\
  \tquit\n\
crypto key pubkey-chain rsa\n\
 named-key peer1\n\
  key-string\n\
   <masked>\n\
  quit\n\
!\n";
    masks(text, expected);
}

#[test]
fn hsrp_and_vrrp_authentication() {
    masks(
        " standby 1 authentication s3cret",
        " standby 1 authentication <masked>",
    );
    masks(
        " standby 1 authentication text s3cret",
        " standby 1 authentication text <masked>",
    );
    masks(
        " standby 1 authentication md5 key-string 7 0822455D0A16",
        " standby 1 authentication md5 key-string 7 <masked>",
    );
    masks(
        " standby 1 authentication md5 key-chain HSRP",
        " standby 1 authentication md5 key-chain HSRP",
    );
    masks(
        " vrrp 10 authentication text s3cret",
        " vrrp 10 authentication text <masked>",
    );
    // NX-OS, inside `vrrp 10`; EOS.
    masks(
        "    authentication text s3cret",
        "    authentication text <masked>",
    );
    masks(
        "   vrrp 10 peer authentication text s3cret",
        "   vrrp 10 peer authentication text <masked>",
    );
}

#[test]
fn key_chains_macsec_and_private_keys() {
    masks(
        "  key-octet-string 7 075C70181C5A4B5744 cryptographic-algorithm aes-256-cmac",
        "  key-octet-string 7 <masked> cryptographic-algorithm aes-256-cmac",
    );
    masks("  key-string 8a 1a2B3c4D5e", "  key-string 8a <masked>");
    masks("   key 1", "   key 1");
    // EOS MACsec: `key <ckn> 7 <cak>`.
    masks(
        "      key 1234abcd 7 0822455D0A160822455D0A16",
        "      key 1234abcd 7 <masked>",
    );
    // Junos MACsec and private keys.
    masks(
        "set security macsec connectivity-association CA1 pre-shared-key cak \"$9$Abc.dEF\"",
        "set security macsec connectivity-association CA1 pre-shared-key cak <masked>",
    );
    masks(
        "set security pki local-certificate c1 private-key \"$9$q.5QAp0IhrlvLEc\"",
        "set security pki local-certificate c1 private-key <masked>",
    );
    // WireGuard: VyOS, wg-quick, Junos-like `private-key`.
    masks(
        "set interfaces wireguard wg0 private-key 'yAnz5TF+lXXJte14tji3zlMNq+hd2rYUIgJBgB3fBmk='",
        "set interfaces wireguard wg0 private-key <masked>",
    );
    masks(
        "PrivateKey = yAnz5TF+lXXJte14tji3zlMNq+hd2rYUIgJBgB3fBmk=",
        "PrivateKey = <masked>",
    );
    masks(
        "PresharedKey = /UwcSPg38hW/D9Y3tcS1FOV0K1wuURMbS0sesJEP5ak=",
        "PresharedKey = <masked>",
    );
    masks(
        "set interfaces wireguard wg0 peer site2 preshared-key 'abcd'",
        "set interfaces wireguard wg0 peer site2 preshared-key <masked>",
    );
    // VyOS `pki`: base64 DER on one line.
    masks(
        "set pki certificate web private key 'MIIEvQIBADANBgkqhkiG9w0BAQEFAASC'",
        "set pki certificate web private key <masked>",
    );
    masks(
        "set pki ca root certificate 'MIIDdzCCAl+gAwIBAgIEbVYt0zANBgkq'",
        "set pki ca root certificate <masked>",
    );
}

#[test]
fn sr_linux_secrets() {
    masks(
        "/system aaa server-group tacacs1 server 10.0.0.5 tacacs secret-key $aes1$AW0bv4tFtxl9U28=$ZlJYn6Fqv1oxbmW8b0bXQQ==",
        "/system aaa server-group tacacs1 server 10.0.0.5 tacacs secret-key <masked>",
    );
    masks(
        "/system aaa authentication admin-user password $y$j9T$9uE1/Hq8nVo0YyNmX7ZgG.$",
        "/system aaa authentication admin-user password <masked>",
    );
    masks(
        "/system snmp access-group SNMPv2-RO community-entry RO-Community community $aes1$AWAh3Ri0=$Gm2s",
        "/system snmp access-group SNMPv2-RO community-entry RO-Community community <masked>",
    );
    masks(
        "/network-instance default protocols bgp group g1 authentication keychain k1",
        "/network-instance default protocols bgp group g1 authentication keychain k1",
    );
}

/// EOS `show running-config | json`: the commands are names.
#[test]
fn commands_that_are_names_in_json_are_masked() {
    for (line, expected) in [
        (
            r#"        "shared-key 7 08224F4A": null,"#,
            r#"        "shared-key 7 <masked>": null,"#,
        ),
        (
            r#""key 1234abcd 7 0822455D0A16": null"#,
            r#""key 1234abcd 7 <masked>": null"#,
        ),
        (r#""passphrase 7 08224F4A","#, r#""passphrase 7 <masked>","#),
        (
            r#""username admin secret sha512 $6$ab$cd/e": null,"#,
            r#""username admin secret sha512 <masked>": null,"#,
        ),
        (
            r#""cmds": {"ip security": {"cmds": {"shared-key 7 08224F4A": null, "key x1": null}}}"#,
            r#""cmds": {"ip security": {"cmds": {"shared-key 7 <masked>": null, "key <masked>": null}}}"#,
        ),
        (
            r#""description the key of r1": null"#,
            r#""description the key of r1": null"#,
        ),
        (r#""interface Ethernet1": {"#, r#""interface Ethernet1": {"#),
    ] {
        masks(line, expected);
    }
}

#[test]
fn communities_of_events_and_proxies_are_masked() {
    masks(
        "rmon event 1 log trap N3tMon description \"High errors\" owner config",
        "rmon event 1 log trap <masked> description \"High errors\" owner config",
    );
    masks(
        "rmon event 2 trap N3tMon owner config",
        "rmon event 2 trap <masked> owner config",
    );
    masks(
        "set snmp proxy p1 version-v2c snmp-community N3tMon",
        "set snmp proxy p1 version-v2c snmp-community <masked>",
    );
    masks("  snmp-community N3tMon;", "  snmp-community <masked>;");
}

#[test]
fn a_secret_with_marks_of_the_syntax_in_it_is_masked_whole() {
    masks(
        "add snmp usm user b security-level authPriv auth-pass-phrase ab;Winter privacy-pass-phrase c{Winter",
        "add snmp usm user b security-level authPriv auth-pass-phrase <masked> privacy-pass-phrase <masked>",
    );
    masks(
        "nv set system snmp-server username u auth-sha ab;Winter encrypt-aes c{Winter",
        "nv set system snmp-server username u auth-sha <masked> encrypt-aes <masked>",
    );
    masks(
        "set snmp trap-group ab;Winter targets 10.0.0.1",
        "set snmp trap-group <masked> targets 10.0.0.1",
    );
}

/// A number alone is the key in a server's block, and an id in a key chain.
#[test]
fn a_key_of_digits_in_a_server_block_is_masked() {
    masks(
        "tacacs server T\n address ipv4 10.0.0.1\n key 12345678\n!\nkey chain K\n key 12345678",
        "tacacs server T\n address ipv4 10.0.0.1\n key <masked>\n!\nkey chain K\n key 12345678",
    );
    masks(
        "radius server R\n key 7 0822455D0A16",
        "radius server R\n key 7 <masked>",
    );
}

#[test]
fn a_login_in_a_url_is_masked() {
    masks(
        "event manager environment _url redis://:S3cret@10.0.0.5/0",
        "event manager environment _url redis://:<masked>@10.0.0.5/0",
    );
    masks(
        " path ftp://backup:Hunter2@10.0.0.9/configs/",
        " path ftp://backup:<masked>@10.0.0.9/configs/",
    );
    masks(
        "copy running-config scp://admin:p4ss@192.0.2.1/r1.cfg",
        "copy running-config scp://admin:<masked>@192.0.2.1/r1.cfg",
    );
    masks(
        "ip http client source-interface Gi1 https://example.com:8443/x",
        "ip http client source-interface Gi1 https://example.com:8443/x",
    );
}

#[test]
fn what_the_rules_miss_the_check_masks_and_reports() {
    // No rule knows IKEv2's `authentication local pre-share key x`: the
    // check finds the value after `key`.
    let text = "crypto ikev2 profile P1\n authentication local pre-share key cisco123\n authentication remote pre-share\n";
    let masked = mask_config(text, &MaskRules::default());
    assert_eq!(
        masked.text,
        "crypto ikev2 profile P1\n authentication local pre-share key <masked>\n authentication remote pre-share\n"
    );
    assert_eq!(masked.may_hold_secret, vec![2]);

    // A type and a long cipher, and a hash, after a word no rule knows.
    let masked = mask_config(
        "foo bar 7 0822455D0A16084F\nvendor-thing $6$salt$hash\n",
        &MaskRules::default(),
    );
    assert_eq!(masked.text, "foo bar 7 <masked>\nvendor-thing <masked>\n");
    assert_eq!(masked.may_hold_secret, vec![1]);

    // Masked text checks clean.
    let again = mask_config(&masked.text, &MaskRules::default());
    assert!(again.may_hold_secret.is_empty());
}

#[test]
fn a_platform_adds_its_own_rules() {
    let rules = MaskRules::with_pattern(Some(r"auth-token (\S+)")).unwrap();
    assert_eq!(
        mask_config("cloud agent auth-token AbC123 region eu\n", &rules).text,
        "cloud agent auth-token <masked> region eu\n"
    );
    // No group: the whole match.
    let rules = MaskRules::with_pattern(Some(r"tok_[A-Za-z0-9]+")).unwrap();
    assert_eq!(mask_config("x tok_abc y\n", &rules).text, "x <masked> y\n");
    assert!(MaskRules::with_pattern(Some("(")).is_err());
    assert!(MaskRules::with_pattern(Some("  ")).is_ok());
}

/// Real-looking configurations of each built-in platform: none of the
/// secrets they hold is left, every other line reads as it was, and
/// nothing is reported (the rules know every secret in them).
#[test]
fn a_sample_of_each_built_in_platform() {
    let samples: [(&str, &str, &[&str]); 6] = [
        (
            "ios",
            "Building configuration...\n\
hostname r1\n\
enable secret 9 $9$nhEmQVczB7dqsO$X.HsgL6x1il0RxkOSSvyQYwucySCt7qFm4v7pqCxkKM\n\
username admin privilege 15 password 0 My Pass Phrase\n\
aaa new-model\n\
interface GigabitEthernet1\n\
 description uplink to core (password reset 2024)\n\
 ip address 10.0.0.1 255.255.255.0\n\
 standby 1 ip 10.0.0.254\n\
 standby 1 authentication HsRpKey\n\
 ip ospf message-digest-key 1 md5 7 0822455D0A16\n\
router bgp 65000\n\
 neighbor 10.0.0.2 password 7 060506324F41\n\
tacacs server T1\n\
 address ipv4 10.0.0.5\n\
 key 7 104D000A0618\n\
snmp-server community Publ1cC0mm RO\n\
snmp-server host 10.0.0.1 vrf MGMT version 2c S3cretComm\n\
crypto isakmp key 6 IsakmpK3y address 203.0.113.1\n\
key chain KC\n\
 key 1\n\
  key-string 7 0822455D0A1608\n\
line vty 0 4\n\
 password 7 05080F1C2243\n\
 login\n\
end\n",
            &[
                "nhEmQVczB7", "My Pass", "HsRpKey", "0822455D0A16", "060506324F41",
                "104D000A0618", "Publ1cC0mm", "S3cretComm", "IsakmpK3y", "05080F1C2243",
            ],
        ),
        (
            "nxos",
            "!Command: show running-config\n\
feature tacacs+\n\
username admin password 5 $5$KHJMpS6o$z8Qb5aUl7G6ZmFZ/hz.GP3qyd3Y2.CqjbxW4V3Gm0dC  role network-admin\n\
password strength-check\n\
tacacs-server host 10.0.0.5 key 7 \"WtIlHb4u\"\n\
radius-server host 10.0.0.6 key 7 \"Fewhg123\" authentication accounting\n\
snmp-server user ops network-operator auth md5 0x1a2b3c4d5e6f priv 0x6f5e4d3c2b1a localizedkey\n\
snmp-server community NxComm group network-operator\n\
interface Vlan10\n\
  vrrp 10\n\
    authentication text VrrpTxt\n\
router ospf 1\n\
interface Ethernet1/1\n\
  ip ospf authentication-key 3 0822455D0A16abcd\n",
            &[
                "KHJMpS6o", "WtIlHb4u", "Fewhg123", "0x1a2b3c4d5e6f", "0x6f5e4d3c2b1a",
                "NxComm", "VrrpTxt", "0822455D0A16abcd",
            ],
        ),
        (
            "eos",
            "! Command: show running-config\n\
username admin privilege 15 role network-admin secret sha512 $6$Ab9xYz$Q1w2e3r4t5y6u7i8o9p0\n\
enable password sha512 $6$Ena$Bl3\n\
tacacs-server key 8a xL2r9WQkTiRNs6mZ1oYc0w==\n\
radius-server host 10.0.0.9 vrf MGMT key 8a 4bXk2Pzq7Ro9vUfW1Hy3sA==\n\
snmp-server community EosComm ro\n\
snmp-server host 10.0.0.1 vrf MGMT version 2c EosTrap\n\
router bgp 65000\n\
   neighbor 10.0.0.2 password 8a 9jK2l3Mn4oP5qR6s7tU8vw==\n\
interface Vlan10\n\
   vrrp 10 peer authentication text EosVrrp\n\
mac security\n\
   profile MS1\n\
      key 1234abcd 7 0822455D0A160822455D0A16\n\
management api http-commands\n\
   no shutdown\n",
            &[
                "Ab9xYz", "Ena$Bl3", "xL2r9WQk", "4bXk2Pzq", "EosComm", "EosTrap", "9jK2l3Mn",
                "EosVrrp", "0822455D0A160822455D0A16",
            ],
        ),
        (
            "junos",
            "set system host-name vmx1\n\
set system root-authentication encrypted-password \"$6$9xK2$Qe1hJunos\"\n\
set system login user ops authentication encrypted-password \"$1$abc$JunosUser\"\n\
set system tacplus-server 10.0.0.5 secret \"$9$JunosTac\"\n\
set snmp community JunosComm authorization read-only\n\
set protocols bgp group ibgp authentication-key \"$9$JunosBgp\"\n\
set security ike policy p1 pre-shared-key ascii-text \"$9$JunosPsk\"\n\
set security macsec connectivity-association CA1 pre-shared-key cak \"$9$JunosCak\"\n\
set security authentication-key-chains key-chain KC key 0 secret \"$9$JunosKc\"\n\
set policy-options community BLACKHOLE members 65535:666\n",
            &[
                "Qe1hJunos", "JunosUser", "JunosTac", "JunosComm", "JunosBgp", "JunosPsk",
                "JunosCak", "JunosKc",
            ],
        ),
        (
            "srlinux",
            "/system aaa authentication admin-user password $y$j9T$SrlAdmin\n\
/system aaa server-group tacacs1 server 10.0.0.5 tacacs secret-key $aes1$SrlTac=$x==\n\
/system snmp access-group SNMPv2-RO community-entry RO-Community community $aes1$SrlComm=$y==\n\
/system tls server-profile web key $aes1$SrlKey=$z==\n\
/network-instance mgmt type ip-vrf\n",
            &["SrlAdmin", "SrlTac", "SrlComm", "SrlKey"],
        ),
        (
            "frr",
            "frr version 10.2.1\n\
hostname frr1\n\
password zebra\n\
enable password zebra2\n\
key chain KC\n\
 key 1\n\
  key-string FrrKeyString\n\
interface eth1\n\
 ip ospf authentication-key FrrOspf\n\
 ip ospf message-digest-key 1 md5 FrrMd5\n\
router bgp 65000\n\
 neighbor 10.0.0.2 password FrrBgp\n\
line vty\n",
            &["zebra", "FrrKeyString", "FrrOspf", "FrrMd5", "FrrBgp"],
        ),
    ];
    for (platform, text, secrets) in samples {
        let masked = mask_config(text, &MaskRules::default());
        for secret in secrets {
            assert!(
                !masked.text.contains(secret),
                "{platform}: {secret} left in\n{}",
                masked.text
            );
        }
        assert!(
            masked.may_hold_secret.is_empty(),
            "{platform}: reported {:?}\n{}",
            masked.may_hold_secret,
            masked.text
        );
        assert_eq!(
            masked.text.lines().count(),
            text.lines().count(),
            "{platform}: lines added or dropped"
        );
        for (line, kept) in text.lines().zip(masked.text.lines()) {
            if !line.contains(char::is_numeric) && !secrets.iter().any(|s| line.contains(s)) {
                assert_eq!(line, kept, "{platform}: a line without a secret changed");
            }
        }
        assert_eq!(mask_secrets(&masked.text), masked.text, "{platform}: twice");
    }
}

// #489: a word that only describes the secret was masked in its place.

/// Asserts that masking `line` leaves nothing of the secrets planted in it
/// (`Pr0be`, `C0FFEE`), gives `expected`, and reports the line or not.
fn hides(line: &str, expected: &str, reported: bool) {
    let masked = mask_config(line, &MaskRules::default());
    assert_eq!(masked.text, expected, "for {line:?}");
    assert!(!holds_a_planted_secret(&masked.text), "for {line:?}");
    assert_eq!(
        !masked.may_hold_secret.is_empty(),
        reported,
        "reported, for {line:?}"
    );
    let again = mask_config(&masked.text, &MaskRules::default());
    assert_eq!(again.text, masked.text, "twice for {line:?}");
    assert!(again.may_hold_secret.is_empty(), "twice for {line:?}");
}

/// The words the fixtures and tests plant as secrets.
fn holds_a_planted_secret(text: &str) -> bool {
    text.contains("Pr0be") || text.contains("C0FFEE")
}

#[test]
fn the_word_that_describes_a_secret_is_not_taken_for_it() {
    for (line, expected) in [
        // FRR.
        ("isis password clear Pr0beSecret", "isis password clear <masked>"),
        ("isis password md5 Pr0beSecret", "isis password md5 <masked>"),
        ("area-password clear Pr0beSecret", "area-password clear <masked>"),
        ("area-password md5 Pr0beSecret", "area-password md5 <masked>"),
        ("domain-password md5 Pr0beSecret", "domain-password md5 <masked>"),
        // IOS-XR.
        (
            "snmp-server community clear Pr0beSecret RO",
            "snmp-server community clear <masked> RO",
        ),
        (
            "snmp-server host 10.0.0.1 traps version 2c encrypted Pr0beSecret",
            "snmp-server host 10.0.0.1 traps version 2c encrypted <masked>",
        ),
        (
            "snmp-server user u g v3 auth sha clear Pr0beA priv aes 128 encrypted Pr0beB SystemOwner",
            "snmp-server user u g v3 auth sha clear <masked> priv aes 128 encrypted <masked> SystemOwner",
        ),
        (
            "  key-string password 0822455DC0FFEE",
            "  key-string password <masked>",
        ),
        (
            " hello-password hmac-md5 encrypted 0822455DC0FFEE",
            " hello-password hmac-md5 encrypted <masked>",
        ),
        // FortiOS.
        ("set password ENC Pr0beCipher==", "set password ENC <masked>"),
        ("set psksecret ENC Pr0beCipher==", "set psksecret ENC <masked>"),
        ("set auth-pwd ENC Pr0beCipher==", "set auth-pwd ENC <masked>"),
        // PAN-OS.
        (
            "pre-shared-key key -AQ==Pr0beCipher",
            "pre-shared-key key <masked>",
        ),
        // AOS-CX.
        (
            "user admin group administrators password ciphertext AQBPr0beCipher",
            "user admin group administrators password ciphertext <masked>",
        ),
        (
            "tacacs-server host 10.0.0.5 key ciphertext AQBPr0beCipher",
            "tacacs-server host 10.0.0.5 key ciphertext <masked>",
        ),
        // A line's own password: everything after the word.
        ("password ciphertext AQBPr0beCipher", "password <masked>"),
        ("password md5 Pr0beSecret", "password <masked>"),
    ] {
        hides(line, expected, false);
    }
}

#[test]
fn commands_that_no_rule_knew() {
    for (line, expected) in [
        (
            "ip rip authentication string Pr0beSecret",
            "ip rip authentication string <masked>",
        ),
        (
            "ip nhrp authentication Pr0beKey",
            "ip nhrp authentication <masked>",
        ),
        (
            "client 10.1.1.1 server-key Pr0beSecret",
            "client 10.1.1.1 server-key <masked>",
        ),
        (
            "client 10.1.1.1 server-key 7 08C0FFEE0A",
            "client 10.1.1.1 server-key 7 <masked>",
        ),
        (
            "snmp-server user bob network-operator auth sha-256 Pr0beSecret priv aes-128 Pr0beKey localizedV2key",
            "snmp-server user bob network-operator auth sha-256 <masked> priv aes-128 <masked> localizedV2key",
        ),
        (
            "ip pim hello-authentication ah-md5 3 Pr0beSecret",
            "ip pim hello-authentication ah-md5 3 <masked>",
        ),
        (
            "exec /usr/bin/TerminAttr -cvaddr=10.1.1.1:9910 -cvauth=key,Pr0beSecret -cvvrf=MGMT",
            "exec /usr/bin/TerminAttr -cvaddr=10.1.1.1:9910 -cvauth=key,<masked> -cvvrf=MGMT",
        ),
        (
            "snmp-server host 10.0.0.1 version 2c Pr0beTrap call-home nhrp dot1x",
            "snmp-server host 10.0.0.1 version 2c <masked> call-home nhrp dot1x",
        ),
        (
            "mpls ldp password option 1 for ACL 7 0822455DC0FFEE",
            "mpls ldp password option 1 for ACL 7 <masked>",
        ),
        (
            "mpls ldp password fallback 7 08C0FFEE0A",
            "mpls ldp password fallback 7 <masked>",
        ),
        (
            "ip msdp password peer 10.0.0.1 7 08C0FFEE0A",
            "ip msdp password peer 10.0.0.1 7 <masked>",
        ),
        (
            "authentication username bob password 7 08C0FFEE0A realm lab",
            "authentication username bob password 7 <masked> realm lab",
        ),
        (
            "mpls ldp vrf X password fallback 7 08C0FFEE0A",
            "mpls ldp vrf X password fallback 7 <masked>",
        ),
        (
            "ip msdp vrf X password peer 10.0.0.1 7 08C0FFEE0A",
            "ip msdp vrf X password peer 10.0.0.1 7 <masked>",
        ),
        // Inside `router isis`, EOS.
        (
            "   authentication key 7 0822455DC0FFEE level-1",
            "   authentication key 7 <masked> level-1",
        ),
        (
            "   authentication key-id 1 algorithm sha-256 key 7 0822455DC0FFEE level-2",
            "   authentication key-id 1 algorithm sha-256 key 7 <masked> level-2",
        ),
        (
            "ospfv3 authentication ipsec spi 10 md5 passphrase 7 08C0FFEE0A",
            "ospfv3 authentication ipsec spi 10 md5 passphrase 7 <masked>",
        ),
        // Close to a setting, but not one.
        (
            "cts sxp default password none-Pr0be",
            "cts sxp default password <masked>",
        ),
        (
            "mpls ldp password required-Pr0be",
            "mpls ldp password <masked>",
        ),
        ("shared-key 8a Pr0beKey==", "shared-key 8a <masked>"),
        ("passphrase 7 08C0FFEE0A", "passphrase 7 <masked>"),
        (
            "secret 1 7 08C0FFEE0A receive-lifetime 2024-01-01 00:00:00 infinite transmit-lifetime infinite",
            "secret 1 7 <masked> receive-lifetime 2024-01-01 00:00:00 infinite transmit-lifetime infinite",
        ),
        (
            "ospfv3 encryption ipsec spi 10 esp aes-128-cbc C0FFEE md5 C0FFEE",
            "ospfv3 encryption ipsec spi 10 esp aes-128-cbc <masked> md5 <masked>",
        ),
        (
            "sap pmk C0FFEE01 mode-list gcm-encrypt gmac",
            "sap pmk <masked> mode-list gcm-encrypt gmac",
        ),
        (
            "copy run ftp://bob:p@Pr0beA/x@10.0.0.1/r1.cfg",
            "copy run ftp://bob:<masked>@10.0.0.1/r1.cfg",
        ),
        // RouterOS, on a menu with no word of its own for a secret.
        (
            "/user add name=bob password=\"Pr0be Secret\" group=full",
            "/user add name=bob password=<masked> group=full",
        ),
    ] {
        hides(line, expected, false);
    }
}

#[test]
fn a_word_not_known_to_follow_a_secret_is_masked_with_the_rest_and_reported() {
    for (line, expected) in [
        // RouterOS: `add` is taken for the secret.
        (
            "/ppp secret add name=bob password=Pr0beSecret",
            "/ppp secret <masked>",
        ),
        // A describing word nobody has told the rules about.
        (
            "neighbor 10.0.0.2 password obfuscated Pr0beSecret",
            "neighbor 10.0.0.2 password <masked>",
        ),
        (
            "snmp-server community obfuscated Pr0beSecret RO",
            "snmp-server community <masked>",
        ),
        (
            "snmp-server user u g v3 auth blake2 Pr0beA priv aes 128 Pr0beB",
            "snmp-server user u g v3 auth <masked>",
        ),
        // Clear text with a space, and characters that end a word.
        (
            "username bob password two Pr0beWords",
            "username bob password <masked>",
        ),
        (
            "username bob password semi;Pr0be",
            "username bob password <masked>",
        ),
        (
            "username bob password semi; Pr0be",
            "username bob password <masked>; <masked>",
        ),
        (
            "username bob password brace{Pr0be",
            "username bob password <masked>",
        ),
        // A known word keeps its place, what is unknown after it goes.
        (
            "username bob password 5 Pr0beA role admin Pr0beB",
            "username bob password 5 <masked> role admin <masked>",
        ),
        // What only the check finds is held to the same.
        (
            " authentication local pre-share key two Pr0beWords",
            " authentication local pre-share key <masked>",
        ),
        (
            "ip foo authentication Pr0beSecret",
            "ip foo authentication <masked>",
        ),
        // A word that follows a secret on other lines only.
        (
            "neighbor 10.0.0.2 password my view Pr0be",
            "neighbor 10.0.0.2 password <masked>",
        ),
        (
            "set system login user bob password Pr0be description admin",
            "set system login user bob password <masked>",
        ),
        ("set ppk-secret Pr0beSecret", "set ppk-secret <masked>"),
    ] {
        let reported = !line.contains("ppk-secret");
        hides(line, expected, reported);
    }
}

#[test]
fn a_secret_that_reads_like_a_describing_word_is_masked() {
    for (line, expected) in [
        ("isis password clear", "isis password <masked>"),
        (
            "neighbor 10.0.0.2 password md5",
            "neighbor 10.0.0.2 password <masked>",
        ),
        ("enable secret hostname", "enable secret <masked>"),
        ("tacacs-server key hostname", "tacacs-server key <masked>"),
        (
            "snmp-server host 10.0.0.1 version 2c config bgp",
            "snmp-server host 10.0.0.1 version 2c <masked> bgp",
        ),
        // The community is `string`, or `string` describes one named `RO`.
        (
            "snmp-server community string RO",
            "snmp-server community <masked>",
        ),
    ] {
        hides(line, expected, false);
    }
}

/// Secrets that stand after a word no rule knew.
#[test]
fn secrets_of_mail_servers_containers_and_the_like_are_masked() {
    for (line, expected) in [
        (
            "mail-server bob:Pr0be@Mail@smtp.example.com priority 1",
            "mail-server bob:<masked>@smtp.example.com priority 1",
        ),
        (
            "action 1.0 mail server \"bob@example.com:Pr0be@10.0.0.9\" to \"$_email_to\" from \"r1@example.com\"",
            "action 1.0 mail server \"bob@example.com:<masked>@10.0.0.9\" to \"$_email_to\" from \"r1@example.com\"",
        ),
        (
            "event manager environment _email_server bob@example.com:Pr0be@smtp.example.com",
            "event manager environment _email_server bob@example.com:<masked>@smtp.example.com",
        ),
        (
            "event manager environment _url https://bob:Pr0be@192.0.2.9/x",
            "event manager environment _url https://bob:<masked>@192.0.2.9/x",
        ),
        (
            "event manager environment _email_password Pr0be Two",
            "event manager environment _email_password <masked>",
        ),
        (
            "event manager environment _password Pr0be",
            "event manager environment _password <masked>",
        ),
        (
            "set snmp trap-group Pr0beComm version v2",
            "set snmp trap-group <masked> version v2",
        ),
        (
            "set snmp trap-group \"Pr0be Comm\" targets 10.0.0.1",
            "set snmp trap-group <masked> targets 10.0.0.1",
        ),
        (
            "/container envs add key=DB_PASSWORD name=db value=\"Pr0be Db\"",
            "/container envs add key=DB_PASSWORD name=db value=<masked>",
        ),
        (
            "/container/envs/add list=db key=DB_PASSWORD value=Pr0beDb",
            "/container/envs/add list=db key=DB_PASSWORD value=<masked>",
        ),
        (
            "mpls rsvp-te authentication plain Pr0beTe",
            "mpls rsvp-te authentication plain <masked>",
        ),
    ] {
        hides(line, expected, false);
    }
    for line in [
        "mail-server smtp.example.com priority 1",
        "mail-server 2001:db8::1 priority 2",
        "action 1.0 mail server \"$_email_server\" to \"bob@example.com\" from \"r1@example.com\"",
        "event manager environment _email_server smtp.example.com",
        "event manager environment _email_to bob@example.com",
        "event manager environment _bypass 1",
        "event manager environment _password_age 90",
        "mpls rsvp-te authentication keychain KC",
        "mpls rsvp-te authentication lifetime 01:00:00",
        "set container name db image 'postgres:16'",
        "/container add interface=veth1 envlist=db root-dir=disk1/db",
        "/ip firewall layer7-protocol add name=x value=y",
        "parameter-map type inspect global\n token bucket",
    ] {
        hides(line, line, false);
    }
}

#[test]
fn how_a_protocol_authenticates_is_no_secret() {
    for line in [
        "ip ospf authentication message-digest",
        "ip rip authentication mode md5",
        "ip rip authentication key-chain KC",
        "isis authentication mode md5 level-1",
        "standby 1 authentication md5 key-chain KC",
        "area 0 authentication message-digest",
        "aaa authentication login default group tacacs+ local",
        "ip http authentication local",
        "ppp authentication chap",
        "password minimum length 8",
        "ssh key rsa 2048",
        "mka pre-shared-key key-chain KC",
        "ntp server 10.0.0.1 key 1 prefer",
        "ntp server vrf Mgmt-intf 10.0.0.1 key 2 source Loopback0",
        "set system ntp server 10.0.0.1 key 1 version 4",
        "set security authentication-key-chains key-chain KC key 1 key-name 0011",
        "set system login password maximum-lifetime 90",
        "mpls ldp password required for ACL",
        "mpls ldp password option 1 for ACL key-chain KC",
        "mpls ldp password rollover duration 5",
        "mpls ldp vrf X password required",
        "mpls ldp vrf X password required for ACL",
        " sequence 10 remark key servers in site B",
        "ip prefix-list P description key servers",
        "            server 10.0.0.1 key 1 prefer;",
        "cts sxp connection peer 10.0.0.1 source 10.0.0.2 password default mode local speaker",
        "area-password key-chain KC authenticate snp validate",
        "session shared-secret profile P",
        "neighbor 10.0.0.2 password shared-secret profile P algorithm aes-128-cmac-96",
        "neighbor 10.0.0.1 description password reset pending",
        "10 remark key servers in site B",
        "set interfaces ge-0/0/0 description \"secret lab uplink to core1\"",
    ] {
        hides(line, line, false);
    }
}

/// A configuration of each built-in platform with secrets planted in it, in
/// the forms its vendor documents: `fixtures/masking/<platform>.cfg`. A
/// platform without its file fails here: a new one (#160) comes with its own.
#[test]
fn no_planted_secret_of_a_built_in_platform_is_left() {
    for platform in built_in_platforms() {
        leaves_no_planted_secret(platform.definition.name.as_str());
    }
}

// The same for the platforms that are not built in (#160). These samples were
// written from the vendors' manuals: no real device has shown its own.

#[test]
fn no_planted_secret_of_cisco_asa_is_left() {
    leaves_no_planted_secret("asa");
}

#[test]
fn no_planted_secret_of_cisco_ios_xr_is_left() {
    leaves_no_planted_secret("iosxr");
}

#[test]
fn no_planted_secret_of_fortios_is_left() {
    leaves_no_planted_secret("fortios");
}

#[test]
fn no_planted_secret_of_pan_os_is_left() {
    leaves_no_planted_secret("panos");
    leaves_no_planted_secret("panos-set");
}

#[test]
fn no_planted_secret_of_aos_cx_is_left() {
    leaves_no_planted_secret("aoscx");
}

#[test]
fn no_planted_secret_of_routeros_is_left() {
    leaves_no_planted_secret("routeros");
}

#[test]
fn no_planted_secret_of_check_point_gaia_is_left() {
    leaves_no_planted_secret("gaia");
}

#[test]
fn no_planted_secret_of_huawei_vrp_is_left() {
    leaves_no_planted_secret("vrp");
}

#[test]
fn no_planted_secret_of_arubaos_switch_is_left() {
    leaves_no_planted_secret("procurve");
}

#[test]
fn no_planted_secret_of_vyos_is_left() {
    leaves_no_planted_secret("vyos");
}

#[test]
fn no_planted_secret_of_cumulus_is_left() {
    leaves_no_planted_secret("cumulus");
}

#[test]
fn no_planted_secret_of_sonic_is_left() {
    leaves_no_planted_secret("sonic");
}

/// What stands around the secret stays, in each new form (#160).
#[test]
fn forms_of_the_platforms_added_last_keep_what_is_around_the_secret() {
    for (line, expected) in [
        (
            "snmp-agent community read cipher %^%#Pr0be;r{ x'%^%# acl 2000",
            "snmp-agent community read cipher <masked> acl 2000",
        ),
        (
            " ospf authentication-mode md5 1 cipher Pr0be",
            " ospf authentication-mode md5 1 cipher <masked>",
        ),
        (
            "add snmp usm user b security-level authPriv auth-pass-phrase Pr0be privacy-pass-phrase Pr0be privacy-protocol AES",
            "add snmp usm user b security-level authPriv auth-pass-phrase <masked> privacy-pass-phrase <masked> privacy-protocol AES",
        ),
        (
            "radius-server host 10.0.0.7 acct-port 1813 encrypted-key \"Pr0be=\" oobm",
            "radius-server host 10.0.0.7 acct-port 1813 encrypted-key <masked> oobm",
        ),
        (
            "set vpn ipsec authentication psk p1 secret 'Pr0be Psk'",
            "set vpn ipsec authentication psk p1 secret <masked>",
        ),
        (
            "nv set system snmp-server username b auth-sha Pr0be encrypt-aes Pr0be view v1",
            "nv set system snmp-server username b auth-sha <masked> encrypt-aes <masked> view v1",
        ),
        (
            "            \"passkey\": \"Pr0be \\\" x\", \"priority\": \"1\"",
            "            \"passkey\": <masked>, \"priority\": \"1\"",
        ),
        (
            "    \"SNMP_COMMUNITY\": {\n        \"Pr0be\": {\n            \"TYPE\": \"RO\"",
            "    \"SNMP_COMMUNITY\": {\n        <masked>: {\n            \"TYPE\": \"RO\"",
        ),
        // A community may itself be a word that VRP puts before one.
        (
            "snmp-server community simple RO",
            "snmp-server community <masked> RO",
        ),
    ] {
        assert_eq!(mask_config(line, &MaskRules::default()).text, expected);
    }
}

/// What the newer platforms print after a secret says nothing on the lines
/// of others: the rest of a password in clear text goes, and is reported.
#[test]
fn words_of_the_platforms_added_last_let_nothing_stay_on_other_lines() {
    for (line, expected) in [
        (
            "username snmpmon password My network Pr0be",
            "username snmpmon password <masked>",
        ),
        (
            "snmp-server user netmgr password my acl Pr0be",
            "snmp-server user netmgr password <masked>",
        ),
        (
            "snmp-server community public tag Pr0be",
            "snmp-server community <masked>",
        ),
        (
            "neighbor 10.0.0.1 password simple Pr0be",
            "neighbor 10.0.0.1 password <masked>",
        ),
        (" wpa-psk my id Pr0be", " wpa-psk <masked>"),
    ] {
        let masked = mask_config(line, &MaskRules::default());
        assert_eq!(masked.text, expected);
        assert_eq!(masked.may_hold_secret, [1], "{line}");
    }
}

/// The words before the value are left to one rule, so that rule must take
/// any value: a `;` or `{` ends one elsewhere.
#[test]
fn a_simple_password_is_masked_whatever_is_in_it() {
    for value in [
        "Pr;0be",
        "Pr0be;1",
        "Pr0be{",
        ";Pr0be",
        "{;Pr0be",
        "\"Pr;0\"be",
    ] {
        for before in [
            "peer 10.0.0.2 password simple",
            "local-user bob password simple",
            " ppp chap password simple",
            " pre-shared-key simple",
            "super password level 3 simple",
            "set authentication password simple",
        ] {
            let masked = mask_config(&format!("{before} {value}"), &MaskRules::default());
            assert_eq!(masked.text, format!("{before} <masked>"), "{value}");
        }
    }
    let group = " peer simple group";
    assert_eq!(mask_config(group, &MaskRules::default()).text, group);
}

/// NVUE's NTP keys with the VRF between, `service ntp mgmt key`.
#[test]
fn an_ntp_key_below_a_vrf_is_masked() {
    hides(
        "nv set service ntp mgmt key 1 value Pr0be",
        "nv set service ntp mgmt key 1 value <masked>",
        false,
    );
    let yaml = |value: &str| {
        format!("    service:\n      ntp:\n        mgmt:\n          key:\n            '1':\n              value: {value}\n")
    };
    assert_eq!(
        mask_config(&yaml("Pr0be"), &MaskRules::default()).text,
        yaml("<masked>")
    );
}

#[test]
fn lines_of_platforms_not_built_in_keep_what_is_no_secret() {
    for (line, expected) in [
        (
            "snmp-server host inside 10.0.0.1 community 8 Pr0be version 2c udp-port 162",
            "snmp-server host inside 10.0.0.1 community 8 <masked> version 2c udp-port 162",
        ),
        (
            "aaa-server OLD (inside) host 10.0.0.5 Pr0beKey timeout 20",
            "aaa-server OLD (inside) host 10.0.0.5 <masked> timeout 20",
        ),
        (
            "authentication key eigrp 100 8 Pr0beKey key-id 2",
            "authentication key eigrp 100 8 <masked> key-id 2",
        ),
        (
            "logging ftp-server 10.0.0.8 /logs bob 8 Pr0beKey",
            "logging ftp-server 10.0.0.8 /logs bob 8 <masked>",
        ),
        (
            "encryption ipsec spi 257 esp 3des password 08C0FFEE0A authentication md5 password 08C0FFEE0B",
            "encryption ipsec spi 257 esp 3des password <masked> authentication md5 password <masked>",
        ),
        (
            "snmpv3 user bob auth sha auth-pass plaintext Pr0beA priv aes priv-pass plaintext Pr0beB access-level rw",
            "snmpv3 user bob auth sha auth-pass plaintext <masked> priv aes priv-pass plaintext <masked> access-level rw",
        ),
        (
            "add auth-method=pre-shared-key-xauth password=Pr0be peer=p secret=\"Pr0be \\\" Pr0be\" username=bob",
            "add auth-method=pre-shared-key-xauth password=<masked> peer=p secret=<masked> username=bob",
        ),
        // A quote that never ends takes the rest.
        ("add name=x secret=\"Pr0be Pr0be", "add name=x secret=<masked>"),
        ("add name=x secret=\"Pr0be \\", "add name=x secret=<masked>"),
        (
            "<secret>-AQ==Pr0be/+x=</secret>",
            "<secret><masked></secret>",
        ),
    ] {
        hides(line, expected, false);
    }
    for line in [
        "aaa-server TAC (inside) host 10.0.0.5",
        "aaa-server TAC (inside) host 10.0.0.5 timeout 20",
        "snmp-server host inside 10.0.0.2 version 3 ops",
        "set comments \"key and password in the safe\"",
        "add auth-method=pre-shared-key peer=p",
        "add static-transmit-key=key-1 public-key=\"cHVibGlj\"",
        " lsp-password keychain KC",
    ] {
        hides(line, line, false);
    }
}

/// What the review of #160 found the first version to leave.
#[test]
fn what_is_known_of_routeros_uncovers_no_other_secret() {
    for (line, expected, reported) in [
        (
            "exec foo --mode=psk Pr0be",
            "exec foo --mode=psk <masked>",
            false,
        ),
        ("auth=password Pr0be", "auth=password <masked>", false),
        ("auth=password Pr0be==", "auth=password <masked>", false),
        ("mode=psk 5 Pr0be=", "mode=psk 5 <masked>", false),
        ("private-key=ab Pr0be=", "private-key=<masked>", true),
        (
            "/snmp/community/add name=Pr0be",
            "/snmp/community/add name=<masked>",
            false,
        ),
        ("private-key=my Pr0be", "private-key=<masked>", true),
        (
            "set url ftp://u:Pr0be@192.0.2.1/ comment hello",
            "set url ftp://u:<masked>@192.0.2.1/ comment hello",
            false,
        ),
        (
            "set mgt-config users a phash $1$abc$Pr0be comment hello",
            "set mgt-config users a phash <masked> comment hello",
            false,
        ),
        (
            "add source=\"/tool fetch password=\\\"my Pr0be pw\\\" mode=ftp\"",
            "add source=\"/tool fetch password=<masked> mode=ftp\"",
            false,
        ),
        (
            "/snmp/community add name=Pr0be security=none",
            "/snmp/community add name=<masked> security=none",
            false,
        ),
        (
            "/zerotier set zt1 identity=\"1:0:a:Pr0be\"",
            "/zerotier set zt1 identity=<masked>",
            false,
        ),
    ] {
        hides(line, expected, reported);
    }
    // The community is named `community`.
    let masked = mask_secrets("snmp-server host 10.0.0.1 version 2c community udp-port 162");
    assert_eq!(
        masked,
        "snmp-server host 10.0.0.1 version 2c <masked> udp-port 162"
    );
    // Lines that only look broken by RouterOS.
    hides(
        "set foo\\\n    secret Pr0be\nadd x \\\n    description\\\n    password Pr0be\n",
        "set foo\\\n    secret <masked>\nadd x \\\n    description\\\n    password <masked>\n",
        false,
    );
    hides(
        "/foo \\\n    -----BEGIN RSA PRIVATE KEY-----\nPr0beKey\n-----END RSA PRIVATE KEY-----\nend\n",
        "/foo \\\n    -----BEGIN RSA PRIVATE KEY-----\n<masked>\n-----END RSA PRIVATE KEY-----\nend\n",
        false,
    );
}

/// Where only the lines above tell what a line holds.
#[test]
fn a_secret_is_known_by_where_its_line_stands() {
    for (text, expected) in [
        (
            "config system snmp community\n    edit 1\n        set name \"Pr0be x\"\n        config hosts\n            edit 1\n                set ip 10.0.0.1 255.255.255.255\n            next\n        end\n        set status enable\n    next\nend\nconfig system zone\n    edit 1\n        set name \"inside\"\n",
            "config system snmp community\n    edit 1\n        set name <masked>\n        config hosts\n            edit 1\n                set ip 10.0.0.1 255.255.255.255\n            next\n        end\n        set status enable\n    next\nend\nconfig system zone\n    edit 1\n        set name \"inside\"\n",
        ),
        (
            "/snmp community\r\nset [ find default=yes ] name=Pr0be security=none\r\n/interface bridge\r\nadd name=bridge1\r\n",
            "/snmp community\r\nset [ find default=yes ] name=<masked> security=none\r\n/interface bridge\r\nadd name=bridge1\r\n",
        ),
        (
            "snmp-server vrf MGMT\n host 10.0.0.1 traps version 2c Pr0be bgp\n!\nobject-group network ipv4 G\n host 10.0.0.1\n",
            "snmp-server vrf MGMT\n host 10.0.0.1 traps version 2c <masked> bgp\n!\nobject-group network ipv4 G\n host 10.0.0.1\n",
        ),
        // NX-OS too.
        (
            "interface Vlan10\n  hsrp 1\n    authentication Pr0be\n    ip 10.0.0.254\ncrypto ikev1 policy 1\n  authentication pre-share\n",
            "interface Vlan10\n  hsrp 1\n    authentication <masked>\n    ip 10.0.0.254\ncrypto ikev1 policy 1\n  authentication pre-share\n",
        ),
        (
            "snmptrap {\n  T1 {\n    community Pr0be;\n  }\n}\npolicy {\n  community BLACKHOLE;\n}\n",
            "snmptrap {\n  T1 {\n    community <masked>;\n  }\n}\npolicy {\n  community BLACKHOLE;\n}\n",
        ),
    ] {
        hides(text, expected, false);
    }
}

/// RouterOS breaks a long line with a `\`, between a name and its value or
/// inside of the value.
#[test]
fn a_line_broken_by_routeros_is_masked_as_one() {
    hides(
        "/ip ipsec identity\r\nadd peer=p secret=\\\r\n    \"Pr0be\\\r\n    Pr0be\" username=bob\r\nadd name=x\r\n",
        "/ip ipsec identity\r\nadd peer=p secret=<masked> username=bob\r\nadd name=x\r\n",
        false,
    );
    // Without a secret it stays broken.
    let text = "/ip address\nadd address=192.0.2.1/24 interface=ether1 \\\n    network=192.0.2.0\n";
    hides(text, text, false);
    // Not where `\` only ends a line: each line is read by itself.
    hides(
        " description x\\\n    password Pr0be\n",
        " description x\\\n    password <masked>\n",
        false,
    );
}

/// Masks `fixtures/masking/<name>.cfg`. Every secret in it holds `Pr0be` or,
/// where it is hexadecimal, `C0FFEE`: none is left or reported, and a line
/// without one stays as it is, broken where it was. Blocks from `-----BEGIN` to `-----END` lose
/// lines, and are only checked for what is left.
fn leaves_no_planted_secret(name: &str) {
    let file = Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("tests/fixtures/masking")
        .join(format!("{name}.cfg"));
    let text = fs::read_to_string(&file)
        .unwrap_or_else(|error| panic!("{name} needs {}: {error}", file.display()));
    assert!(holds_a_planted_secret(&text), "{name}: nothing planted");
    let masked = mask_config(&text, &MaskRules::default());
    let mut wrong = Vec::new();
    for (number, kept) in masked.text.lines().enumerate() {
        if holds_a_planted_secret(kept) {
            wrong.push(format!("left: {kept}"));
        }
        if masked.may_hold_secret.contains(&(number + 1)) {
            wrong.push(format!("reported, though a rule should know it: {kept}"));
        }
    }
    let mut kept = masked.text.lines();
    let mut lines = text.lines();
    let mut in_block = false;
    while let Some(line) = lines.next() {
        if in_block {
            in_block = !line.contains("-----END ");
            continue;
        }
        if line.contains("-----BEGIN ") {
            in_block = true;
            while kept.next().is_some_and(|line| !line.contains("-----END ")) {}
            continue;
        }
        // RouterOS breaks a long line with a `\`: one line if it is masked.
        let mut whole = vec![line];
        while whole.last().is_some_and(|line| line.ends_with('\\')) {
            whole.extend(lines.next());
        }
        if whole.len() > 1 {
            let broken = whole.join("\n");
            let kept: Vec<_> = if holds_a_planted_secret(&broken) {
                kept.next().into_iter().collect()
            } else {
                kept.by_ref().take(whole.len()).collect()
            };
            if holds_a_planted_secret(&broken) != kept.join("\n").contains(MASK)
                || (kept.len() > 1 && kept != whole)
            {
                wrong.push(format!("{whole:?} became {kept:?}"));
            }
            continue;
        }
        let kept = kept.next().unwrap_or("(no line)");
        if holds_a_planted_secret(line) {
            if !kept.contains(MASK) {
                wrong.push(format!("not masked: {line:?} became {kept:?}"));
            }
        } else if line != kept {
            wrong.push(format!("held no secret: {line:?} became {kept:?}"));
        }
    }
    assert_eq!(kept.next(), None, "{name}: lines added");
    assert!(wrong.is_empty(), "{name}:\n{}", wrong.join("\n"));
    let again = mask_config(&masked.text, &MaskRules::default());
    assert_eq!(again.text, masked.text, "{name}: twice");
    assert!(again.may_hold_secret.is_empty(), "{name}: twice");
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
    let SaveOutcome::Saved { version, .. } = saved else {
        panic!("saved")
    };
    let to = TempDir::new().unwrap();

    let copy = store
        .export_masked(
            "ws",
            &host(),
            &version,
            to.path(),
            Some(&MaskRules::default()),
        )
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
    let SaveOutcome::Saved {
        version: second, ..
    } = store.save("ws", &host(), &changed, None).unwrap()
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
    let SaveOutcome::Saved { version, .. } = store.save("ws", &host(), CONFIG, None).unwrap()
    else {
        panic!("saved")
    };

    let real = store
        .read_for_export("ws", &host(), &version, None)
        .unwrap();
    assert_eq!(real, CONFIG);
    let masked = store
        .read_for_export("ws", &host(), &version, Some(&MaskRules::default()))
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

/// Several keys and certificates may share a line, and one may begin where
/// another ended: each is masked, and so is what stands beside them.
#[test]
fn every_key_and_certificate_of_a_line_is_masked() {
    let cert = "-----BEGIN CERTIFICATE-----";
    let cert_end = "-----END CERTIFICATE-----";
    let key = "-----BEGIN RSA PRIVATE KEY-----";
    let key_end = "-----END RSA PRIVATE KEY-----";
    masks(
        &format!("set local web \"{cert}\\nMIIa\\n{cert_end}\\n{key}\\nMIIb\\n{key_end}\\n\""),
        &format!("set local web \"{cert}{MASK}{cert_end}\\n{key}{MASK}{key_end}\\n\""),
    );
    masks(
        &format!("{{\"tls\":\"{cert}\\nMIIa\\n{cert_end}\\n\",\"password\":\"Hidden\"}}"),
        &format!("{{\"tls\":\"{cert}{MASK}{cert_end}\\n\",\"password\":{MASK}}}"),
    );
    masks(
        &format!("{cert}\nMIIa\n{cert_end}{key}\nPr0be\n{key_end}\nend"),
        &format!("{cert}\n{MASK}\n{cert_end}{key}\n{MASK}\n{key_end}\nend"),
    );
    masks(
        &format!("{cert}\nMIIa\n{cert_end}{key}\\nPr0be"),
        &format!("{cert}\n{MASK}\n{cert_end}{key}{MASK}\n{MASK}"),
    );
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
