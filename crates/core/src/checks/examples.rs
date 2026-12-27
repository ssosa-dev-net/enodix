//! Rules to start from. The app never checks them by itself: the user picks
//! one, changes what it says and saves it as their own.

use super::{CheckPart, CheckRule};

fn part(platforms: &[&str]) -> CheckPart {
    CheckPart {
        platforms: all(platforms),
        ..CheckPart::default()
    }
}

fn all(texts: &[&str]) -> Vec<String> {
    texts.iter().map(ToString::to_string).collect()
}

fn rule(name: &str, why: &str, parts: Vec<CheckPart>) -> CheckRule {
    CheckRule {
        name: name.into(),
        why: why.into(),
        enabled: true,
        parts,
        ..CheckRule::default()
    }
}

/// Rules to start from, the ones that need the user's own values first.
pub fn example_rules() -> Vec<CheckRule> {
    vec![
        rule(
            "NTP servers",
            "Logs of different devices can only be compared when their clocks agree",
            vec![
                CheckPart {
                    must_have: all(&["ntp server * 10.0.0.1 *", "ntp server * 10.0.0.2 *"]),
                    nothing_else: all(&["ntp server *"]),
                    ..part(&["ios", "nxos", "eos"])
                },
                CheckPart {
                    must_have: all(&[
                        "set system ntp server 10.0.0.1 *",
                        "set system ntp server 10.0.0.2 *",
                    ]),
                    nothing_else: all(&["set system ntp server *"]),
                    ..part(&["junos"])
                },
            ],
        ),
        rule(
            "Syslog server",
            "Messages kept only on the device are lost with it",
            vec![
                CheckPart {
                    must_have: all(&["logging host * 10.0.0.5 *"]),
                    ..part(&["ios", "eos"])
                },
                CheckPart {
                    must_have: all(&["logging server 10.0.0.5 *"]),
                    ..part(&["nxos"])
                },
                CheckPart {
                    must_have: all(&["set system syslog host 10.0.0.5 *"]),
                    ..part(&["junos"])
                },
            ],
        ),
        rule(
            "SSH only",
            "Telnet sends passwords in clear text",
            vec![
                CheckPart {
                    each: Some("line vty *".into()),
                    must_have: all(&["transport input ssh"]),
                    ..part(&["ios"])
                },
                CheckPart {
                    must_not_have: all(&["feature telnet"]),
                    ..part(&["nxos"])
                },
                // Telnet is off there until this block turns it on.
                CheckPart {
                    must_not_have: all(&["management telnet"]),
                    ..part(&["eos"])
                },
                CheckPart {
                    must_not_have: all(&["set system services telnet *"]),
                    ..part(&["junos"])
                },
            ],
        ),
        rule(
            "No default SNMP communities",
            "`public` and `private` are the first ones anyone tries",
            vec![
                CheckPart {
                    must_not_have: all(&[
                        "snmp-server community public *",
                        "snmp-server community private *",
                    ]),
                    ..part(&["ios", "nxos", "eos"])
                },
                CheckPart {
                    must_not_have: all(&[
                        "set snmp community public *",
                        "set snmp community private *",
                    ]),
                    ..part(&["junos"])
                },
            ],
        ),
        rule(
            "BPDU guard on access ports",
            "A switch plugged into a user's socket must not change the spanning tree",
            vec![CheckPart {
                each: Some("interface *".into()),
                when: all(&["switchport mode access"]),
                unless: all(&["shutdown"]),
                must_have: all(&["spanning-tree bpduguard enable"]),
                ..part(&["ios"])
            }],
        ),
        rule(
            "No web server",
            "An interface nobody uses is one more to keep patched",
            vec![CheckPart {
                must_not_have: all(&["ip http server", "ip http secure-server"]),
                ..part(&["ios"])
            }],
        ),
    ]
}
