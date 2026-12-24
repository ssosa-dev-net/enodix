//! The built-in error patterns, against lines real devices print: the ones
//! that mean a command was refused stop a host (#156); informational lines
//! (warnings, syslog, a `%` note) do not.

use enodix_core::platform::built_in_platform;
use regex::Regex;

fn matches(platform: &str, line: &str) -> bool {
    let patterns = built_in_platform(platform)
        .unwrap_or_else(|| panic!("no built-in platform {platform}"))
        .error_patterns
        .unwrap_or_else(|| panic!("{platform} has no error patterns"));
    Regex::new(patterns).unwrap().is_match(line.trim())
}

#[test]
fn lines_that_refuse_a_command_match() {
    let errors: &[(&str, &[&str])] = &[
        (
            "ios",
            &[
                "% Invalid input detected at '^' marker.",
                "% Incomplete command.",
                "% Ambiguous command:  \"sh i\"",
                "% Unknown command or computer name, or unable to find computer address",
                "% Bad IP address or host name",
                "Command rejected: Bad mask",
                "% Please define a domain-name first.",
                "Command authorization failed.",
                "% Authorization failed.",
                "Unable to get configuration. Try again later.",
            ],
        ),
        (
            "eos",
            &[
                "% Invalid input",
                "% Incomplete command",
                "% Unavailable command (not supported on this hardware platform)",
                "% Authorization denied for command 'show running-config'",
            ],
        ),
        (
            "frr",
            &[
                "% Unknown command: foo",
                "% Command incomplete",
                "% Specify remote-as or peer-group commands first",
                "% Malformed address",
                "% Can't find route-map foo",
            ],
        ),
        (
            "nxos",
            &[
                "% Invalid command at '^' marker.",
                "Syntax error while parsing 'x'",
                "% Permission denied for the role",
                "Error: AAA authorization failed AAA_AUTHOR_STATUS_METHOD=17(0x11)",
            ],
        ),
        (
            "srlinux",
            &[
                "Parsing error: Unknown token 'x'",
                "Error: something failed",
            ],
        ),
        (
            "junos",
            &[
                "syntax error.",
                "unknown command.",
                "error: commit failed: (statements constraint check failed)",
            ],
        ),
    ];
    for (platform, lines) in errors {
        for line in *lines {
            assert!(
                matches(platform, line),
                "{platform} should stop at {line:?}"
            );
        }
    }
}

#[test]
fn informational_lines_do_not_match() {
    let info = [
        "% Interface GigabitEthernet1 IPv4 disabled and address(es) removed due to enabling VRF X",
        "% Warning: use /31 mask on non point-to-point interface cautiously",
        "% Generating 2048 bit RSA keys, keys will be non-exportable...",
        "% Network not in table",
        "% CDP is not enabled",
        "aaa authorization commands 15 default group tacacs+ local",
        "authorization failed 3 times in the last hour",
        "%LINK-3-UPDOWN: Interface GigabitEthernet1, changed state to up",
        "%Warning: something",
        "! warning text",
        "Warning: something",
        "warning: statement not found",
    ];
    for platform in ["srlinux", "eos", "frr", "ios", "nxos", "junos"] {
        for line in info {
            assert!(
                !matches(platform, line),
                "{platform} must not stop at {line:?}"
            );
        }
    }
}
