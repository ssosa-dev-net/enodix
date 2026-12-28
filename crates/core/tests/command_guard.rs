//! The command guard (#120): a paste, a snippet's steps or a command window
//! line that runs a command that takes a device down (`reload`, `write
//! erase`) asks first, naming the line. What is guarded is a floor the app
//! ships (every host's commands, and each built-in platform's), which no
//! workspace can clear, and what a workspace's definition adds.

mod support;

use std::fs;
use std::time::{Duration, Instant};

use enodix_core::approvals::Approvals;
use enodix_core::guard::{asks, CommandGuard, GuardSource, GuardedCommand, EVERYWHERE};
use enodix_core::paste::{
    plan_guarded_paste, PasteGate, PasteRefused, PasteRules, PasteSafety, SessionNow,
};
use enodix_core::platform::{built_in_platforms, PlatformInUse, BUILT_IN_PLATFORMS};
use enodix_core::session::SessionId;
use enodix_core::steps::{Permission, StartError, Step, StepRuns, Steps};
use enodix_core::template::Variables;
use enodix_core::workspace::{Encoding, Environment, HostId, Workspace, PLATFORMS_FILE};
use tempfile::TempDir;

/// A workspace with `platforms` as its platforms file and a host for each
/// `(file, platform)` (`None`: no platform).
fn workspace(platforms: &str, hosts: &[(&str, Option<&str>)]) -> (TempDir, Workspace) {
    let temp = TempDir::new().unwrap();
    fs::write(temp.path().join(PLATFORMS_FILE), platforms).unwrap();
    for (file, platform) in hosts {
        let mut text = "address: 192.0.2.1\n".to_string();
        if let Some(platform) = platform {
            text.push_str(&format!("platform: {platform}\n"));
        }
        fs::write(temp.path().join(file), text).unwrap();
    }
    let workspace = Workspace::open(temp.path()).unwrap();
    (temp, workspace)
}

fn guard_of(workspace: &Workspace, host: &str) -> CommandGuard {
    workspace.command_guard(&HostId::new(host))
}

/// The command a line matches, if any.
fn matched(guard: &CommandGuard, line: &str) -> Option<String> {
    guard.matching(line).map(|command| command.command.clone())
}

const LAB: PasteSafety = PasteSafety {
    environment: None,
    line_delay_ms: 0,
    wait_prompt_secs: 0,
    encoding: Encoding::Utf8,
};

const PRODUCTION: PasteSafety = PasteSafety {
    environment: Some(Environment::Production),
    ..LAB
};

fn now(safety: PasteSafety, guard: CommandGuard) -> SessionNow {
    SessionNow {
        safety,
        guard,
        connection: Some(1),
    }
}

const R1: SessionId = SessionId(1);
const R2: SessionId = SessionId(2);

// --- What is guarded ---

#[test]
fn every_host_guards_the_common_commands_with_a_platform_or_without() {
    let (_temp, workspace) = workspace(
        "mine:\n  prompt: '>'\n",
        &[
            ("bare.yaml", None),
            ("own.yaml", Some("mine")),
            ("unknown.yaml", Some("no-such-platform")),
            ("ios.yaml", Some("cisco_ios")),
        ],
    );
    for host in ["bare.yaml", "own.yaml", "unknown.yaml", "ios.yaml"] {
        let guard = guard_of(&workspace, host);
        for line in [
            "reload",
            "write erase",
            "erase startup-config",
            "request system reboot",
            "format flash:",
        ] {
            assert!(matched(&guard, line).is_some(), "{host}: {line}");
        }
        assert_eq!(
            guard.commands()[..EVERYWHERE.len()]
                .iter()
                .map(|command| command.source)
                .collect::<Vec<_>>(),
            vec![GuardSource::Everywhere; EVERYWHERE.len()]
        );
    }
    // A platform's own commands only on that platform.
    assert_eq!(
        matched(
            &guard_of(&workspace, "ios.yaml"),
            "configure replace flash:a"
        ),
        Some("conf[igure] rep[lace]".into())
    );
    for host in ["bare.yaml", "own.yaml", "unknown.yaml"] {
        assert_eq!(
            matched(&guard_of(&workspace, host), "configure replace flash:a"),
            None,
            "{host}"
        );
    }
}

#[test]
fn abbreviations_and_commands_run_from_another_mode_are_caught() {
    let (_temp, workspace) = workspace(
        "",
        &[
            ("ios.yaml", Some("ios")),
            ("junos.yaml", Some("junos")),
            ("srl.yaml", Some("srlinux")),
        ],
    );
    let ios = guard_of(&workspace, "ios.yaml");
    for line in [
        "rel",
        "RELOAD in 5",
        "wr er",
        "wri era",
        "  do reload  ",
        "do wr er",
        "era start",
        "show clock; reload",
        "sudo reboot",
        "bash sudo reboot",
        "conf rep flash:base.cfg",
    ] {
        assert!(matched(&ios, line).is_some(), "{line:?} passed");
    }
    let junos = guard_of(&workspace, "junos.yaml");
    for line in [
        "req sys reb",
        "run request system reboot",
        "request vmhost power-off",
        "load factory-default",
    ] {
        assert!(matched(&junos, line).is_some(), "{line:?} passed");
    }
    assert!(matched(
        &guard_of(&workspace, "srl.yaml"),
        "/tools platform chassis reboot"
    )
    .is_some());
}

#[test]
fn lines_that_do_not_take_a_device_down_pass() {
    let (_temp, workspace) = workspace("", &[("ios.yaml", Some("ios"))]);
    let guard = guard_of(&workspace, "ios.yaml");
    for line in [
        "",
        "show reload",
        "show running-config | include reload",
        "write memory",
        "wr",
        "copy running-config startup-config",
        "re",
        "reloads",
        "description reload me later",
        "interface Gi1",
        "shutdown",
        "do show run",
        "do",
    ] {
        assert_eq!(matched(&guard, line), None, "{line:?} was guarded");
    }
    assert!(guard.check(["show version", "show clock"]).is_empty());
}

/// The review of #196: a workspace can offer a definition with nothing in
/// it and have it approved. The shipped commands are not in definitions, so
/// clearing what a definition holds clears only what the workspace added.
#[test]
fn the_built_in_floor_survives_a_workspace_that_tries_to_clear_it() {
    let (_temp, workspace) = workspace(
        "ios:\n  guarded_commands: ''\n  other_names: [mine-only]\njunos:\n  guarded_commands: []\n",
        &[
            ("ios.yaml", Some("ios")),
            ("renamed.yaml", Some("cisco_ios")),
            ("junos.yaml", Some("junos")),
        ],
    );
    assert!(
        workspace.problems().is_empty(),
        "{:?}",
        workspace.problems()
    );
    let ios = workspace.platform("ios").unwrap();
    assert_eq!(ios.guarded_commands, None);
    for host in ["ios.yaml", "renamed.yaml"] {
        let guard = guard_of(&workspace, host);
        // `cisco_ios` no longer finds the changed definition, but it is a
        // name the app ships for IOS: its commands stay guarded.
        assert_eq!(matched(&guard, "reload"), Some("rel[oad]".into()), "{host}");
        assert_eq!(
            matched(&guard, "erase flash:"),
            Some("er[ase] <what>".into()),
            "{host}"
        );
    }
    assert!(matched(&guard_of(&workspace, "junos.yaml"), "request vmhost reboot").is_some());

    // Approving the changed definition changes nothing about it either.
    let listed = workspace
        .platforms()
        .iter()
        .find(|listed| listed.definition.is_named("ios"))
        .unwrap();
    let approvals = Approvals::in_memory();
    approvals
        .approve_platform(&PlatformInUse::from(listed).definition)
        .unwrap();
    assert!(matched(&guard_of(&workspace, "ios.yaml"), "wr er").is_some());
}

#[test]
fn a_workspace_definition_adds_commands_which_count_in_its_digest() {
    let (_temp, workspace) = workspace(
        "mine:\n  prompt: '>'\n  guarded_commands: ['sys[tem] res[et]', 'clear all']\neos:\n  guarded_commands: 'kill all, power cy[cle]'\n",
        &[("own.yaml", Some("mine")), ("eos.yaml", Some("arista_eos"))],
    );
    assert!(
        workspace.problems().is_empty(),
        "{:?}",
        workspace.problems()
    );
    let own = guard_of(&workspace, "own.yaml");
    for line in ["system reset", "sys res", "SYSTEM RESET now", "clear all"] {
        let command = own.matching(line).expect(line);
        assert_eq!(command.source, GuardSource::Workspace, "{line}");
    }
    assert_eq!(matched(&own, "sy reset"), None);
    assert_eq!(matched(&own, "clear al"), None);
    // Every host's commands stay.
    assert!(matched(&own, "reload").is_some());

    let eos = guard_of(&workspace, "eos.yaml");
    assert!(matched(&eos, "kill all").is_some());
    assert!(matched(&eos, "power cy").is_some());
    // EOS's own commands are still there.
    assert!(matched(&eos, "zerotouch cancel").is_some());

    // An addition is part of the definition's digest: a workspace that
    // adds one is asked about again.
    let mine = workspace.platform("mine").unwrap().clone();
    let mut fewer = mine.clone();
    fewer.guarded_commands = None;
    assert_ne!(mine.digest(), fewer.digest());
}

#[test]
fn a_badly_written_addition_is_a_problem_of_the_platforms_file() {
    let (_temp, workspace) = workspace(
        "mine:\n  prompt: '>'\n  guarded_commands: 'rel[oad'\n",
        &[("own.yaml", Some("mine"))],
    );
    assert!(
        workspace
            .problems()
            .iter()
            .any(|problem| problem.message.contains("guarded_commands")),
        "{:?}",
        workspace.problems()
    );
    // Its host keeps every host's commands.
    assert!(matched(&guard_of(&workspace, "own.yaml"), "reload").is_some());
}

/// A definition adds so many commands at most: more is a problem that says
/// so, those within the limit are guarded all the same, and a file full of
/// them makes nothing slow.
#[test]
fn too_many_additions_are_a_problem_and_make_nothing_slow() {
    let of = |count: usize| {
        let commands: String = (0..count).map(|n| format!("    - nuke{n}\n")).collect();
        workspace(
            &format!("mine:\n  prompt: '>'\n  guarded_commands:\n{commands}"),
            &[("own.yaml", Some("mine"))],
        )
    };
    let (_temp, most) = of(1_000);
    assert!(most.problems().is_empty(), "{:?}", most.problems());
    assert!(matched(&guard_of(&most, "own.yaml"), "nuke999").is_some());

    let (temp, _) = of(20_000);
    fs::write(
        temp.path().join("own.yaml"),
        "address: 192.0.2.1\nplatform: mine\nbreak_sequence: '~b'\nanti_idle: 60\nanti_idle_send: ' '\n",
    )
    .unwrap();
    let more = Workspace::open(temp.path()).unwrap();
    assert!(
        more.problems()
            .iter()
            .any(|p| p.message.contains("guarded_commands") && p.message.contains("1000")),
        "{:?}",
        more.problems()
    );
    let guard = guard_of(&more, "own.yaml");
    assert!(matched(&guard, "nuke999").is_some());
    assert!(matched(&guard, "reload").is_some());

    let own = HostId::new("own.yaml");
    let started = Instant::now();
    for _ in 0..20 {
        more.resolve_host(&own).unwrap();
    }
    let resolved = started.elapsed();
    let started = Instant::now();
    assert!(more.resolve_host(&own).unwrap().break_sequence().is_some());
    let checked = started.elapsed();
    println!("20 resolved in {resolved:?}, one checked in {checked:?}");
    assert!(resolved < Duration::from_secs(2), "{resolved:?}");
    assert!(checked < Duration::from_secs(1), "{checked:?}");
}

// --- Pastes ---

#[test]
fn a_paste_with_a_guarded_line_asks_once_naming_the_line() {
    let gate = PasteGate::new();
    let guard = CommandGuard::everywhere();
    // Multi-line questions off: the guard alone asks, outside production.
    let rules = PasteRules {
        guard_outside_production: true,
        ..PasteRules::OFF
    };
    let planned = gate.plan(R1, "show clock\nwr er\n", now(LAB, guard.clone()), rules);
    assert!(planned.plan.confirm);
    assert_eq!(planned.plan.guarded.len(), 1);
    let hit = &planned.plan.guarded[0];
    assert_eq!((hit.number, hit.line.as_str()), (2, "wr er"));
    assert_eq!(hit.command, "wr[ite] e[rase]");
    // Not sent before the yes (#116): the token covers the guard's answer.
    assert_eq!(
        gate.pasted(
            Some(&planned.token),
            R1,
            b"show clock\r",
            None,
            now(LAB, guard.clone())
        ),
        Err(PasteRefused::NotApproved)
    );
    // One yes sends every line: there is no second question.
    assert!(gate.approve(&planned.token));
    for line in [&b"show clock\r"[..], b"wr er\r"] {
        gate.pasted(
            Some(&planned.token),
            R1,
            line,
            None,
            now(LAB, guard.clone()),
        )
        .unwrap();
    }
}

#[test]
fn production_always_asks_and_elsewhere_the_preference_decides() {
    let gate = PasteGate::new();
    let guard = CommandGuard::everywhere();
    let off = PasteRules::OFF;
    let production = gate.plan(R1, "reload\n", now(PRODUCTION, guard.clone()), off);
    assert!(production.plan.confirm);
    assert_eq!(production.plan.guarded[0].line, "reload");
    let lab = gate.plan(R1, "reload\n", now(LAB, guard.clone()), off);
    assert!(
        !lab.plan.confirm,
        "the user turned it off outside production"
    );
    // Still listed: the question is the preference's, the match is not.
    assert_eq!(lab.plan.guarded.len(), 1);
    assert!(!asks(&lab.plan.guarded, None, false));
    assert!(asks(&lab.plan.guarded, None, true));
    // On by default.
    assert!(PasteRules::default().guard_outside_production);
    assert!(
        gate.plan(
            R1,
            "reload\n",
            now(LAB, guard.clone()),
            PasteRules::default()
        )
        .plan
        .confirm
    );
    // A line without its line break runs nothing (Enter is typed).
    let typed_after = gate.plan(R1, "reload", now(PRODUCTION, guard), off);
    assert!(typed_after.plan.guarded.is_empty());
    assert!(!typed_after.plan.confirm);
}

#[test]
fn a_paste_without_a_guarded_line_does_not_ask_for_it() {
    let gate = PasteGate::new();
    let planned = gate.plan(
        R1,
        "show version\nshow reload\n",
        now(LAB, CommandGuard::everywhere()),
        PasteRules::OFF,
    );
    assert!(planned.plan.guarded.is_empty());
    assert!(!planned.plan.confirm);
}

#[test]
fn a_guard_that_changed_since_the_plan_stops_the_paste() {
    let (_temp, workspace) = workspace(
        "mine:\n  prompt: '>'\n  guarded_commands: 'nuke'\n",
        &[("own.yaml", Some("mine"))],
    );
    let gate = PasteGate::new();
    let planned = gate.plan(
        R1,
        "show clock\n",
        now(LAB, CommandGuard::everywhere()),
        PasteRules::OFF,
    );
    assert!(!planned.plan.confirm);
    // The host's definition now guards more: what was planned is not what
    // would be asked now.
    assert_eq!(
        gate.pasted(
            Some(&planned.token),
            R1,
            b"show clock\r",
            None,
            now(LAB, guard_of(&workspace, "own.yaml"))
        ),
        Err(PasteRefused::SessionChanged)
    );
}

#[test]
fn a_paste_to_several_sessions_asks_once_for_each_ones_guard() {
    let (_temp, workspace) = workspace("", &[("ios.yaml", Some("ios")), ("eos.yaml", Some("eos"))]);
    let gate = PasteGate::new();
    let rules = PasteRules {
        guard_outside_production: true,
        ..PasteRules::OFF
    };
    // `erase flash:` is IOS's, not EOS's: the IOS member names it.
    let planned = gate.plan_sessions(
        &[
            (
                R1,
                "erase flash:\n",
                now(LAB, guard_of(&workspace, "ios.yaml")),
            ),
            (
                R2,
                "erase flash:\n",
                now(LAB, guard_of(&workspace, "eos.yaml")),
            ),
        ],
        rules,
    );
    assert!(planned.plan.confirm);
    assert_eq!(planned.plan.members[0].guarded.len(), 1);
    assert!(planned.plan.members[1].guarded.is_empty());
}

// --- Snippet steps ---

#[tokio::test]
async fn steps_with_a_guarded_line_ask_naming_it() {
    let (_temp, workspace) = workspace("", &[("ios.yaml", Some("ios"))]);
    let guard = guard_of(&workspace, "ios.yaml");
    let plan = Steps::new(vec![
        Step::send("show clock"),
        Step::send("{{command}} flash:"),
    ])
    .fill(&Variables::from_iter([("command", "erase")]), None)
    .unwrap();
    let hits = plan.guarded(&guard);
    assert_eq!(hits.len(), 1);
    assert_eq!((hits[0].number, hits[0].line.as_str()), (2, "erase flash:"));

    let permission = |safety: PasteSafety, outside: bool, confirmed: bool| Permission {
        safety,
        // The multi-line question is off: only the guard asks.
        confirm_multi_line: false,
        previewed: plan.digest(),
        confirmed,
        in_group: false,
        guard: guard.clone(),
        guard_outside_production: outside,
    };
    assert!(permission(PRODUCTION, false, false).asks(&plan));
    assert!(permission(LAB, true, false).asks(&plan));
    assert!(!permission(LAB, false, false).asks(&plan));

    // Unconfirmed, the core refuses to run it: nothing is sent.
    let manager = support::manager();
    let runs = StepRuns::new();
    assert_eq!(
        runs.start(
            &manager,
            SessionId(999),
            plan.clone(),
            &permission(PRODUCTION, false, false),
            |_| {}
        )
        .unwrap_err(),
        StartError::NotConfirmed
    );

    // Steps without one do not ask for it.
    let harmless = Steps::new(vec![Step::send("show clock")])
        .fill(&Variables::new(), None)
        .unwrap();
    assert!(harmless.guarded(&guard).is_empty());
    assert!(!Permission {
        previewed: harmless.digest(),
        ..permission(LAB, true, false)
    }
    .asks(&harmless));
}

// --- Where a paste's guard comes from ---

#[test]
fn a_session_is_guarded_as_its_host_is_and_keeps_it_when_the_workspace_closes() {
    use enodix_core::session::{SessionRecord, SessionRecords, Transport};
    let (_temp, workspace) = workspace("", &[("ios.yaml", Some("ios"))]);
    let records = SessionRecords::new();
    let record = SessionRecord::for_host(
        &workspace,
        &HostId::new("ios.yaml"),
        Transport::Ssh,
        "ios",
        "ios",
    )
    .unwrap();
    records.record(R1, record);
    let manager = support::manager();
    let ios = guard_of(&workspace, "ios.yaml");
    assert_eq!(
        SessionNow::of(&manager, &records, R1, Some(&workspace)).guard,
        ios
    );
    assert_eq!(SessionNow::of(&manager, &records, R1, None).guard, ios);
    // A session the core has no record of: every host's commands.
    assert_eq!(
        SessionNow::of(&manager, &records, R2, Some(&workspace)).guard,
        CommandGuard::everywhere()
    );
}

// --- From the review of #120 ---

#[test]
fn write_erase_is_caught_from_its_shortest_form_and_write_memory_is_not() {
    let guard = CommandGuard::everywhere();
    for line in ["wr e", "write e", "wr er", "WRITE ERASE", "do wr e"] {
        assert_eq!(
            matched(&guard, line).as_deref(),
            Some("wr[ite] e[rase]"),
            "{line:?}"
        );
    }
    for line in ["wr", "write", "write mem", "wr mem", "write memory", "wr t"] {
        assert_eq!(matched(&guard, line), None, "{line:?} was guarded");
    }
}

#[test]
fn removing_the_bgp_process_is_guarded_on_every_platform_that_has_it() {
    let (_temp, workspace) = workspace(
        "",
        &[
            ("ios.yaml", Some("ios")),
            ("nxos.yaml", Some("nxos")),
            ("eos.yaml", Some("eos")),
            ("frr.yaml", Some("frr")),
            ("bare.yaml", None),
        ],
    );
    for host in ["ios.yaml", "nxos.yaml", "eos.yaml", "frr.yaml", "bare.yaml"] {
        let guard = guard_of(&workspace, host);
        for line in [
            "no router bgp 65000",
            "No Rou bgp 1",
            "do no router bgp 65000",
            // EOS and FRR take it without the AS number (the re-review).
            "no router bgp",
        ] {
            assert!(matched(&guard, line).is_some(), "{line:?} passed on {host}");
        }
        for line in ["router bgp 65000", "no router ospf 1", "no router"] {
            assert_eq!(
                matched(&guard, line),
                None,
                "{line:?} was guarded on {host}"
            );
        }
    }
}

#[test]
fn linux_commands_are_caught_by_any_path_and_in_their_other_forms() {
    let guard = CommandGuard::everywhere();
    for line in [
        "/sbin/reboot",
        "/usr/sbin/shutdown -h now",
        "sudo /sbin/poweroff",
        "/usr/bin/sudo /usr/sbin/halt",
        "shutdown +5",
        "shutdown now",
        "shutdown -r 0",
        "systemctl reboot",
        "sudo systemctl poweroff",
        "systemctl halt",
        "telinit 0",
        "telinit 6",
        "init 0",
        "/sbin/init 6",
    ] {
        assert!(matched(&guard, line).is_some(), "{line:?} passed");
    }
    for line in [
        "shutdown",
        "systemctl status",
        "systemctl restart sshd",
        "telinit 3",
        "init 3",
        "/bin/ls /sbin/reboot",
    ] {
        assert_eq!(matched(&guard, line), None, "{line:?} was guarded");
    }
}

#[test]
fn cancelling_a_reload_a_soft_clear_and_an_output_format_send_without_a_question() {
    let (_temp, workspace) = workspace(
        "",
        &[("ios.yaml", Some("ios")), ("nxos.yaml", Some("nxos"))],
    );
    let gate = PasteGate::new();
    for host in ["ios.yaml", "nxos.yaml"] {
        let guard = guard_of(&workspace, host);
        for line in [
            "reload cancel",
            "do reload cancel",
            "rel can",
            "clear ip bgp * soft in",
            "clear bgp * soft",
            "show running-config | format flash:my.odm",
            "show run | form x",
        ] {
            assert_eq!(
                matched(&guard, line),
                None,
                "{line:?} was guarded on {host}"
            );
            let planned = gate.plan(
                R1,
                &format!("{line}\n"),
                now(LAB, guard.clone()),
                PasteRules::default(),
            );
            assert!(planned.plan.guarded.is_empty(), "{line:?} on {host}");
            assert!(!planned.plan.confirm, "{line:?} asked on {host}");
        }
        // What they are near is still asked.
        for line in [
            "reload in 5",
            "clear ip bgp *",
            "format flash:",
            "show clock; format flash:",
            "show clock || reload",
        ] {
            assert!(matched(&guard, line).is_some(), "{line:?} passed on {host}");
        }
    }
}

// --- From the re-review of #120 ---

#[test]
fn sudo_and_the_other_wrappers_lose_their_options_before_matching() {
    let guard = CommandGuard::everywhere();
    for line in [
        "sudo -u root reboot",
        "sudo -n reboot",
        "sudo -i reboot",
        "sudo -n -u root -g wheel /sbin/poweroff",
        "sudo -C 5 -D /tmp reboot",
        "sudo -h host -p prompt halt",
        "env reboot",
        "env -i PATH=/sbin LANG=C reboot",
        "exec reboot",
        "nohup shutdown -h now",
        "command reboot",
        "command -p reboot",
        "sudo env FOO=1 nohup reboot",
    ] {
        assert!(matched(&guard, line).is_some(), "{line:?} passed");
    }
    for line in ["sudo -u reboot ls", "env", "env FOO=reboot", "nohup"] {
        assert_eq!(matched(&guard, line), None, "{line:?} was guarded");
    }
}

// A line is matched in lower case, so `-H` (no value) reads as `-h` (a host
// follows): in doubt both readings are looked at, and one of them asks.
#[test]
fn an_option_that_may_take_a_value_never_hides_the_command() {
    let guard = CommandGuard::everywhere();
    for line in [
        "sudo -H reboot -f",
        "sudo -P reboot now",
        "sudo -A reboot -f",
        "sudo -nH reboot -f",
        "sudo -Hu root reboot -f",
        "sudo -uroot reboot -f",
        "sudo -U root -T 5 -R / reboot -f",
        "sudo --user root reboot -f",
        "sudo --user=root --set-home reboot -f",
        "sudo --set-home reboot -f",
        "sudo -H -u root -- reboot -f",
        "sudo LANG=C reboot -f",
        "env -u NAME reboot -f",
        "env -iu NAME reboot -f",
        "env --unset NAME reboot -f",
        "env -C /tmp LANG=C reboot -f",
        "env -S reboot -f",
        "exec -a name reboot -f",
        "bash -o posix -c reboot -f",
        "sudo -H env -u NAME nohup /sbin/reboot -f",
    ] {
        assert!(matched(&guard, line).is_some(), "{line:?} passed");
    }
    for line in [
        "sudo -u reboot -H ls /tmp",
        "sudo -n ls reboot",
        "sudo -uroot man reboot",
        "env -u reboot ls /tmp",
        "sudo -H reload cancel",
    ] {
        assert_eq!(matched(&guard, line), None, "{line:?} was guarded");
    }
}

#[test]
fn a_backslash_before_the_command_is_dropped() {
    let guard = CommandGuard::everywhere();
    for line in ["\\reboot", "sudo \\reboot", "\\/sbin/reboot now"] {
        assert!(matched(&guard, line).is_some(), "{line:?} passed");
    }
    // Inside the word or quoted: not caught (documented).
    for line in ["r\\eboot", "'reboot'", "\"reboot\""] {
        assert_eq!(matched(&guard, line), None, "{line:?}");
    }
}

#[test]
fn systemctl_options_are_skipped_and_its_targets_are_caught() {
    let guard = CommandGuard::everywhere();
    for line in [
        "systemctl -i reboot",
        "systemctl --force poweroff",
        "sudo systemctl --no-wall -i halt",
        "systemctl isolate reboot.target",
        "systemctl isolate poweroff.target",
        "systemctl start halt.target",
        "systemctl --no-block start reboot.target",
    ] {
        assert!(matched(&guard, line).is_some(), "{line:?} passed");
    }
    for line in [
        "systemctl -l status",
        "systemctl start sshd",
        "systemctl isolate multi-user.target",
    ] {
        assert_eq!(matched(&guard, line), None, "{line:?} was guarded");
    }
}

#[test]
fn a_workspace_command_cannot_begin_with_any_word() {
    let refused = GuardedCommand::parse("<anything> reload", GuardSource::Workspace).unwrap_err();
    assert!(refused.contains("angle brackets"), "{refused}");
    assert!(GuardedCommand::parse("no rou[ter] bgp <asn>", GuardSource::Workspace).is_ok());
    let (_temp, workspace) = workspace(
        "mine:\n  prompt: '>'\n  guarded_commands: '<x> y'\n",
        &[("own.yaml", Some("mine"))],
    );
    assert!(
        workspace
            .problems()
            .iter()
            .any(|problem| problem.message.contains("angle brackets")),
        "{:?}",
        workspace.problems()
    );
    // Nothing is asked before every line.
    assert_eq!(
        matched(&guard_of(&workspace, "own.yaml"), "show clock"),
        None
    );
}

#[test]
fn only_the_word_soft_outside_a_vrf_name_leaves_the_apps_clear_alone() {
    let (_temp, workspace) = workspace(
        "ios:\n  guarded_commands: 'cle[ar] bgp all soft'\n",
        &[("ios.yaml", Some("ios"))],
    );
    assert!(
        workspace.problems().is_empty(),
        "{:?}",
        workspace.problems()
    );
    let guard = guard_of(&workspace, "ios.yaml");
    assert_eq!(matched(&guard, "clear ip bgp * soft in"), None);
    // A prefix of soft is not soft.
    assert!(matched(&guard, "clear ip bgp * so in").is_some());
    assert!(matched(&guard, "clear ip bgp * sof").is_some());
    // A VRF named soft: the clear is a hard one.
    assert!(matched(&guard, "clear ip bgp * vrf soft").is_some());
    assert_eq!(matched(&guard, "clear ip bgp * vrf soft soft in"), None);
    // The workspace's own command is matched as written, soft or not.
    let added = guard.matching("clear bgp all soft").expect("the addition");
    assert_eq!(added.source, GuardSource::Workspace);
}

#[test]
fn nx_os_guards_removing_the_bgp_feature() {
    let (_temp, workspace) = workspace(
        "",
        &[("nxos.yaml", Some("nxos")), ("ios.yaml", Some("ios"))],
    );
    let nxos = guard_of(&workspace, "nxos.yaml");
    for line in ["no feature bgp", "no fea bgp", "do no feature bgp"] {
        assert!(matched(&nxos, line).is_some(), "{line:?} passed");
    }
    assert_eq!(matched(&nxos, "feature bgp"), None);
    assert_eq!(matched(&nxos, "no feature ospf"), None);
    assert_eq!(
        matched(&guard_of(&workspace, "ios.yaml"), "no feature bgp"),
        None
    );
}

// --- #354: the shortest forms, and hosts with no built-in platform ---

/// The line made of the shortest form of each word of `command` (a word
/// in angle brackets becomes `x`, a number `1`).
fn shortest_line(command: &str) -> String {
    command
        .split_whitespace()
        .map(|word| {
            if word == "<number>" {
                "1"
            } else if word.len() > 2 && word.starts_with('<') && word.ends_with('>') {
                "x"
            } else {
                word.split('[').next().unwrap()
            }
        })
        .collect::<Vec<_>>()
        .join(" ")
}

#[test]
fn every_shipped_command_is_caught_from_its_shortest_form_and_not_below_it() {
    let listed = built_in_platforms();
    let mut lists = vec![(None, EVERYWHERE)];
    lists.extend(
        BUILT_IN_PLATFORMS
            .iter()
            .map(|platform| (Some(platform.name), platform.guarded_commands)),
    );
    for (platform, commands) in lists {
        let guard = CommandGuard::for_platform(platform, &listed);
        for command in commands.iter().copied() {
            let line = shortest_line(command);
            assert_eq!(
                matched(&guard, &line).as_deref(),
                Some(command),
                "{platform:?}: {line:?}"
            );
            assert_eq!(
                matched(&guard, &line.to_uppercase()).as_deref(),
                Some(command),
                "{platform:?}: {line:?} in capitals"
            );
            // One letter short of the shortest form, in each word that has
            // one: not this command.
            let words: Vec<&str> = command.split_whitespace().collect();
            for (at, word) in words.iter().enumerate() {
                let Some((least, _)) = word.split_once('[') else {
                    continue;
                };
                if least.chars().count() < 2 {
                    continue;
                }
                let mut short: Vec<String> = words.iter().map(|word| shortest_line(word)).collect();
                short[at] = least[..least.len() - 1].to_string();
                let short = short.join(" ");
                assert_ne!(
                    matched(&guard, &short).as_deref(),
                    Some(command),
                    "{platform:?}: {short:?} is shorter than the shortest form"
                );
            }
        }
    }
}

#[test]
fn a_host_without_a_built_in_platform_gets_every_platforms_erase_format_reload_and_write() {
    let (_temp, workspace) = workspace(
        "mine:\n  prompt: '>'\n",
        &[
            ("bare.yaml", None),
            ("own.yaml", Some("mine")),
            ("unknown.yaml", Some("no-such-platform")),
            ("ios.yaml", Some("ios")),
            ("eos.yaml", Some("eos")),
        ],
    );
    let destructive = ["erase", "format", "reload", "write"];
    let union: Vec<&str> = BUILT_IN_PLATFORMS
        .iter()
        .flat_map(|platform| platform.guarded_commands.iter().copied())
        .filter(|command| {
            let first = command
                .split_whitespace()
                .next()
                .unwrap()
                .replace(['[', ']'], "");
            destructive.contains(&first.as_str())
        })
        .collect();
    assert!(union.contains(&"er[ase] <what>"), "{union:?}");
    assert!(union.contains(&"fo[rmat]"), "{union:?}");
    for host in ["bare.yaml", "own.yaml", "unknown.yaml"] {
        let guard = guard_of(&workspace, host);
        for command in &union {
            // `format` from `form` there (decided on #354): such a host
            // may be a shell, where `fo` is also a `for` loop.
            if command.starts_with("fo[") {
                assert_eq!(matched(&guard, "fo flash:"), None, "{host}");
                assert_eq!(
                    matched(&guard, "form flash:").as_deref(),
                    Some("form[at]"),
                    "{host}"
                );
                continue;
            }
            let line = shortest_line(command);
            assert_eq!(
                matched(&guard, &line).as_deref(),
                Some(*command),
                "{host}: {line:?}"
            );
        }
        for line in [
            "erase /all nvram:",
            "erase flash:",
            "era boo",
            "er st",
            "er nv",
        ] {
            assert!(matched(&guard, line).is_some(), "{host}: {line:?} passed");
        }
        for line in ["for x in a b; do echo $x; done", "for host in $(cat hosts)"] {
            assert_eq!(matched(&guard, line), None, "{host}: {line:?} was guarded");
        }
        // Only those words: another platform's other commands stay its own.
        assert_eq!(matched(&guard, "configure replace flash:a"), None, "{host}");
        assert_eq!(matched(&guard, "load factory-default"), None, "{host}");
    }
    // The same as a guard made for no host.
    assert_eq!(
        guard_of(&workspace, "bare.yaml"),
        CommandGuard::everywhere()
    );
    // A built-in platform keeps to its own list.
    assert_eq!(
        matched(&guard_of(&workspace, "eos.yaml"), "erase /all nvram:"),
        None
    );
    assert_eq!(
        matched(&guard_of(&workspace, "ios.yaml"), "erase /all nvram:").as_deref(),
        Some("er[ase] <what>")
    );
}

// #375 review: a line with control characters in it is read the ways a
// device may take them, and never fewer ways than before: every shipped
// command, from its shortest form, is still caught with vertical tabs or
// form feeds between its words (blanks to `split_whitespace`), with a
// control character before it, after it, or in place of a blank, and with
// a line kill before it.
#[test]
fn every_shipped_command_is_still_caught_with_control_characters_around_it() {
    let listed = built_in_platforms();
    let mut lists = vec![(None, EVERYWHERE)];
    lists.extend(
        BUILT_IN_PLATFORMS
            .iter()
            .map(|platform| (Some(platform.name), platform.guarded_commands)),
    );
    for (platform, commands) in lists {
        let guard = CommandGuard::for_platform(platform, &listed);
        for command in commands.iter().copied() {
            let line = shortest_line(command);
            let mut variants = vec![
                line.replace(' ', "\x0b"),
                line.replace(' ', "\x0c"),
                line.replace(' ', " \x0b"),
                line.replace(' ', "\x01"),
                format!("\x15{line}"),
                format!("junk\x15{line}"),
                format!("show ver\x03{line}"),
                format!("\x1b{line}"),
                format!("{line}\x0f"),
                format!("{line}\x1a"),
                format!("{line} \x0b"),
            ];
            if line.ends_with(char::is_alphabetic) {
                variants.push(format!("{line}x\x08"));
            }
            for variant in variants {
                // What matched on the raw line before still does.
                let before = guard.matching(&variant).is_some();
                let hits = guard.check([variant.as_str()]);
                assert!(
                    !hits.is_empty(),
                    "{platform:?}: {variant:?} (raw match before: {before})"
                );
                assert!(
                    !hits[0].line.chars().any(char::is_control),
                    "{platform:?}: {:?}",
                    hits[0].line
                );
            }
        }
    }
}

// #354: each built-in platform's shortest forms, as its vendor's
// documentation gives them (the source is noted beside each list in
// `platform.rs`). Every one is caught from that form; the same line on a
// host with no platform, or another platform, is caught only where that
// host's own lists take it.
#[test]
fn each_platform_guards_its_own_shortest_forms_from_its_documentation() {
    let (_temp, workspace) = workspace(
        "",
        &[
            ("bare.yaml", None),
            ("ios.yaml", Some("ios")),
            ("nxos.yaml", Some("nxos")),
            ("junos.yaml", Some("junos")),
            ("eos.yaml", Some("eos")),
        ],
    );
    let cases: &[(&str, &[(&str, &str)])] = &[
        (
            "ios.yaml",
            &[
                ("er st", "er[ase] <what>"),
                ("er nv", "er[ase] <what>"),
                ("er /all nvram:", "er[ase] <what>"),
                ("er flash:", "er[ase] <what>"),
                ("fo flash:", "fo[rmat]"),
                ("fa all", "fa[ctory-reset]"),
                ("in ac", "in[stall] ac[tivate]"),
                ("conf rep flash:base.cfg", "conf[igure] rep[lace]"),
            ],
        ),
        (
            "nxos.yaml",
            &[
                ("ins al nxos bootflash:n9k.bin", "ins[tall] al[l]"),
                ("fo bootflash:", "fo[rmat]"),
                ("ini sys", "ini[t] sys[tem]"),
            ],
        ),
        (
            "junos.yaml",
            &[
                ("req sy reb", "req[uest] sy[stem] r[eboot]"),
                ("req sy h", "req[uest] sy[stem] h[alt]"),
                ("req sy pow", "req[uest] sy[stem] po[wer-off]"),
                ("req sy z", "req[uest] sy[stem] z[eroize]"),
                ("req vm reb", "req[uest] vm[host] reb[oot]"),
                (
                    "req sy sof add /var/tmp/x.tgz",
                    "req[uest] sy[stem] so[ftware] ad[d]",
                ),
                ("lo fa", "l[oad] f[actory-default]"),
            ],
        ),
        (
            "eos.yaml",
            &[
                ("z c", "z[erotouch] c[ancel]"),
                ("conf re flash:base.cfg", "conf[igure] r[eplace]"),
            ],
        ),
    ];
    for (host, lines) in cases {
        let guard = guard_of(&workspace, host);
        for (line, command) in lines.iter() {
            assert_eq!(
                matched(&guard, line).as_deref(),
                Some(*command),
                "{host}: {line:?}"
            );
        }
    }
    // Junos's short forms stay Junos's: on IOS and on a bare host
    // `req sy reb` is not `request system reboot` (`sys` is every host's).
    for host in ["bare.yaml", "ios.yaml"] {
        assert_eq!(
            matched(&guard_of(&workspace, host), "req sy reb"),
            None,
            "{host}"
        );
        assert!(
            matched(&guard_of(&workspace, host), "req sys reb").is_some(),
            "{host}"
        );
    }
    // IOS's `er` is not EOS's: there every host's `era[se]` holds.
    let eos = guard_of(&workspace, "eos.yaml");
    assert_eq!(matched(&eos, "er st"), None);
    assert_eq!(
        matched(&eos, "era st").as_deref(),
        Some("era[se] st[artup-config]")
    );
    // On IOS `fo` is `format` (it has no `for` loop); a soft filter still
    // passes.
    let ios = guard_of(&workspace, "ios.yaml");
    assert_eq!(matched(&ios, "show run | format"), None);
}

// #354: the shortest forms the lab's devices took, with `?` help, on
// 2026-12-20 (cEOS 4.36.0.1F, FRR 10.2.1 vtysh, cJunos Evolved
// 25.4R1.13-EVO). Each is caught from that form, and the soft resets FRR
// takes from `c` and `cl` still pass.
#[test]
fn each_platform_guards_the_shortest_forms_its_lab_device_takes() {
    let (_temp, workspace) = workspace(
        "",
        &[
            ("bare.yaml", None),
            ("eos.yaml", Some("eos")),
            ("frr.yaml", Some("frr")),
            ("junos.yaml", Some("junos")),
        ],
    );
    let cases: &[(&str, &[(&str, &str)])] = &[
        (
            "junos.yaml",
            &[
                ("req sy r", "req[uest] sy[stem] r[eboot]"),
                ("req sy r in 5", "req[uest] sy[stem] r[eboot]"),
                ("req sy h", "req[uest] sy[stem] h[alt]"),
                ("req sy po", "req[uest] sy[stem] po[wer-off]"),
                ("req sy z", "req[uest] sy[stem] z[eroize]"),
                (
                    "req sy so ad /var/tmp/x.tgz",
                    "req[uest] sy[stem] so[ftware] ad[d]",
                ),
                ("l f", "l[oad] f[actory-default]"),
                ("res ro", "res[tart] ro[uting]"),
            ],
        ),
        (
            "eos.yaml",
            &[
                ("z c", "z[erotouch] c[ancel]"),
                ("z d", "z[erotouch] d[isable]"),
                ("conf r flash:base.cfg", "conf[igure] r[eplace]"),
                ("cle ip bg *", "cle[ar] ip bg[p] *"),
                ("cle bg *", "cle[ar] bg[p] *"),
                ("no rou bg", "no rou[ter] bg[p]"),
                ("no router bg 65000", "no rou[ter] bg[p]"),
            ],
        ),
        (
            "frr.yaml",
            &[
                ("c ip b *", "c[lear] ip b[gp] *"),
                ("cl i b *", "cl[ear] i[p] b[gp] *"),
                ("cl b *", "cl[ear] b[gp] *"),
                ("no router bg", "no rou[ter] bg[p]"),
            ],
        ),
    ];
    for (host, lines) in cases {
        let guard = guard_of(&workspace, host);
        for (line, command) in lines.iter() {
            assert_eq!(
                matched(&guard, line).as_deref(),
                Some(*command),
                "{host}: {line:?}"
            );
        }
    }
    // Shorter than the devices take: not asked.
    let junos = guard_of(&workspace, "junos.yaml");
    for line in [
        "re sy r",
        "req s r",
        "req sy p",
        "req sy s ad x",
        "req sy so a x",
        "res r",
    ] {
        assert_eq!(matched(&junos, line), None, "{line:?}");
    }
    let eos = guard_of(&workspace, "eos.yaml");
    assert_eq!(matched(&eos, "cle b *"), None);
    assert_eq!(matched(&eos, "cle i bg *"), None);
    let frr = guard_of(&workspace, "frr.yaml");
    assert_eq!(matched(&frr, "c b *"), None);
    // A soft reset from FRR's short forms is left alone, as `clear` is.
    for line in ["cl b * soft", "c ip b * soft in"] {
        assert_eq!(matched(&frr, line), None, "{line:?}");
    }
    assert!(matched(&frr, "cl b * vrf soft").is_some());
    // Those short forms are the platforms' own: a bare host keeps every
    // host's `no rou[ter] bgp` and has no `clear`.
    let bare = guard_of(&workspace, "bare.yaml");
    assert_eq!(matched(&bare, "no router bg"), None);
    assert_eq!(matched(&bare, "cl b *"), None);
}

// --- #446: the help question mark ---

/// The command a line sent as written matches, if any, and how the guard
/// names the line.
fn asked_about(guard: &CommandGuard, line: &str) -> Option<(String, String)> {
    let hit = guard.check([line]).into_iter().next()?;
    Some((hit.command, hit.line))
}

// On IOS `?` shows help at once and leaves the line without it, so
// `reload?` and Enter run `reload`. Read that way on every host: one more
// question does no harm, and a session can end on another device than its
// host says.
#[test]
fn a_help_question_mark_does_not_hide_a_guarded_command() {
    let (_temp, workspace) = workspace(
        "mine:\n  prompt: '>'\n",
        &[
            ("bare.yaml", None),
            ("ios.yaml", Some("ios")),
            ("eos.yaml", Some("eos")),
            ("junos.yaml", Some("junos")),
            ("own.yaml", Some("mine")),
        ],
    );
    for host in [
        "bare.yaml",
        "ios.yaml",
        "eos.yaml",
        "junos.yaml",
        "own.yaml",
    ] {
        let guard = guard_of(&workspace, host);
        for (line, run) in [
            ("reload?", "reload"),
            ("?reload", "reload"),
            ("rel?oad", "reload"),
            ("r?e?l?o?a?d???", "reload"),
            ("do rel?oad", "do reload"),
            ("show clock; rel?oad", "show clock; reload"),
            ("write ?erase", "write erase"),
            ("wr? e?", "wr e"),
            ("write ? erase", "write  erase"),
            ("request system? reb?oot", "request system reboot"),
            // With the control characters a line editor takes (#375),
            // before the help or after it.
            ("show ver\x15rel?oad", "reload"),
            ("rel?x\x08oad", "reload"),
            ("reloadx?\x08", "reload"),
        ] {
            let Some((_, named)) = asked_about(&guard, line) else {
                panic!("{line:?} passed on {host}");
            };
            assert_eq!(named, run, "{line:?} on {host}");
        }
    }
}

// A `?` on an empty line lists every command, more than a screen holds:
// the device stops at `--More--`, where blanks show the next screens and
// the next key ends the list, and what follows is a new line (#446).
#[test]
fn a_key_that_ends_the_help_of_an_empty_line_does_not_hide_a_guarded_command() {
    let guard = CommandGuard::everywhere();
    for (line, run) in [
        ("?qreload", "reload"),
        ("? qreload", "reload"),
        (" ?  qreload in 5", "reload in 5"),
        ("?Qwrite erase", "write erase"),
        ("?qrel?oad", "reload"),
        ("?q?qreload", "reload"),
        ("show ver\x15?qreload", "reload"),
        ("?q\x15reload", "reload"),
    ] {
        let Some((_, named)) = asked_about(&guard, line) else {
            panic!("{line:?} passed");
        };
        assert_eq!(named, run, "{line:?}");
    }
    // The line keeps what stands before its `?`: this one is
    // `show reload`. And a pager's key alone is no command.
    for line in ["show ?qreload", "?q", "? ", "?qshow reload", "?"] {
        assert_eq!(asked_about(&guard, line), None, "{line:?}");
    }
}

// The question names the line as the device runs it, also when the line
// matches as written.
#[test]
fn a_line_that_matches_with_its_question_mark_is_named_without_it() {
    let guard = CommandGuard::everywhere();
    for (line, named) in [
        ("reload i?n 5", "reload in 5"),
        ("reload in 5?", "reload in 5"),
        ("write erase ?", "write erase"),
        // `reload cancel` is left alone, so this is the line as written.
        // It still asks: a device whose help stops at `--More--` takes
        // the `c` as its answer and runs `reload ancel`.
        ("reload ?cancel", "reload ?cancel"),
    ] {
        let (_, read) = asked_about(&guard, line).unwrap();
        assert_eq!(read, named, "{line:?}");
    }
}

// Every shipped command, from its shortest form, with the question mark
// after it, before it, after each of its words and inside its first.
#[test]
fn every_shipped_command_is_still_caught_with_a_question_mark_in_it() {
    let listed = built_in_platforms();
    let mut lists = vec![(None, EVERYWHERE)];
    lists.extend(
        BUILT_IN_PLATFORMS
            .iter()
            .map(|platform| (Some(platform.name), platform.guarded_commands)),
    );
    for (platform, commands) in lists {
        let guard = CommandGuard::for_platform(platform, &listed);
        for command in commands.iter().copied() {
            let line = shortest_line(command);
            for variant in [
                format!("{line}?"),
                format!("?{line}"),
                format!("{}?", line.replace(' ', "? ")),
                format!("{}?{}", &line[..1], &line[1..]),
            ] {
                assert!(
                    asked_about(&guard, &variant).is_some(),
                    "{platform:?}: {variant:?} passed"
                );
            }
        }
    }
}

#[test]
fn an_ordinary_line_with_a_question_mark_sends_without_a_question() {
    let (_temp, workspace) = workspace(
        "",
        &[
            ("bare.yaml", None),
            ("ios.yaml", Some("ios")),
            ("junos.yaml", Some("junos")),
        ],
    );
    let gate = PasteGate::new();
    for host in ["bare.yaml", "ios.yaml", "junos.yaml"] {
        let guard = guard_of(&workspace, host);
        for line in [
            "?",
            "show ?",
            "show rel?oad",
            "wr?ite memory",
            "sh?ow ip int br",
            "ls file?.txt",
            "copy http://192.0.2.1/a?b=reload flash:",
            // The device runs `reload cancel`.
            "reload? cancel",
        ] {
            assert_eq!(asked_about(&guard, line), None, "{line:?} on {host}");
            let planned = gate.plan(
                R1,
                &format!("{line}\n"),
                now(LAB, guard.clone()),
                PasteRules::default(),
            );
            assert!(planned.plan.guarded.is_empty(), "{line:?} on {host}");
            assert!(!planned.plan.confirm, "{line:?} asked on {host}");
        }
    }
}

#[test]
fn a_paste_a_group_paste_and_steps_ask_about_a_command_with_a_question_mark() {
    let gate = PasteGate::new();
    let guard = CommandGuard::everywhere();
    let rules = PasteRules {
        guard_outside_production: true,
        ..PasteRules::OFF
    };
    let planned = gate.plan(R1, "show clock\nreload?\n", now(LAB, guard.clone()), rules);
    assert!(planned.plan.confirm);
    assert_eq!(planned.plan.guarded.len(), 1);
    let hit = &planned.plan.guarded[0];
    assert_eq!((hit.number, hit.line.as_str()), (2, "reload"));
    assert_eq!(
        gate.pasted(
            Some(&planned.token),
            R1,
            b"reload?\r",
            None,
            now(LAB, guard.clone())
        ),
        Err(PasteRefused::NotApproved)
    );
    // Its Enter is what runs it: with none, nothing to ask.
    let no_enter = gate.plan(R1, "reload?", now(LAB, guard.clone()), rules);
    assert!(!no_enter.plan.confirm);

    let group = gate.plan_group(
        &[
            (R1, Some("rel?oad\n"), now(LAB, guard.clone())),
            (R2, Some("show clock\n"), now(LAB, guard.clone())),
        ],
        rules,
        1,
    );
    assert!(group.plan.confirm);
    assert_eq!(group.plan.members[0].guarded.len(), 1);
    assert!(group.plan.members[1].guarded.is_empty());

    let steps = Steps::new(vec![Step::send("show clock"), Step::send("{{command}}?")])
        .fill(&Variables::from_iter([("command", "reload")]), None)
        .unwrap();
    let hits = steps.guarded(&guard);
    assert_eq!(hits.len(), 1);
    assert_eq!((hits[0].number, hits[0].line.as_str()), (2, "reload"));
}

// --- #462: tabs ---

// On IOS a tab after an ambiguous start of a word leaves the line as it
// was, so `re`, a tab, `load` and Enter run `reload`.
#[test]
fn a_tab_inside_a_word_does_not_hide_a_guarded_command() {
    let (_temp, workspace) = workspace(
        "mine:\n  prompt: '>'\n",
        &[
            ("bare.yaml", None),
            ("ios.yaml", Some("ios")),
            ("eos.yaml", Some("eos")),
            ("junos.yaml", Some("junos")),
            ("own.yaml", Some("mine")),
        ],
    );
    for host in [
        "bare.yaml",
        "ios.yaml",
        "eos.yaml",
        "junos.yaml",
        "own.yaml",
    ] {
        let guard = guard_of(&workspace, host);
        for (line, run) in [
            ("re\tload", "reload"),
            ("\tre\t\tload in 5", "reload in 5"),
            ("r\te\tl\to\ta\td", "reload"),
            ("do re\tload", "do reload"),
            ("show clock; re\tload", "show clock; reload"),
            ("w\trite er\tase", "write erase"),
            ("request sy\tstem re\tboot", "request system reboot"),
            // With IOS's help (#446).
            ("re?\tload", "reload"),
            ("re\t?load", "reload"),
            ("?qre\tload", "reload"),
            // With the control characters a line editor takes (#375): a
            // tab that did nothing is not there to be rubbed out.
            ("show ver\x15re\tload", "reload"),
            ("rex\t\x08load", "reload"),
            ("re\t\x1bload", "reload"),
            // The word `soft` or `cancel` saves only the command it is in.
            (
                "clear ip bgp * soft\tin; re\tload",
                "clear ip bgp * soft in; reload",
            ),
            ("reload cancel\t; re\tload", "reload cancel ; reload"),
        ] {
            let Some((_, named)) = asked_about(&guard, line) else {
                panic!("{line:?} passed on {host}");
            };
            assert_eq!(named, run, "{line:?} on {host}");
        }
    }
    // Nor does it save what follows a key that drops it.
    let bare = guard_of(&workspace, "bare.yaml");
    for line in [
        "reload cancel\t\x03re\tload",
        "clear ip bgp * soft\t\x15re\tload",
    ] {
        assert!(asked_about(&bare, line).is_some(), "{line:?} passed");
    }
    // Words that begin as `soft` does, and a VRF named soft.
    let junos = guard_of(&workspace, "junos.yaml");
    assert!(asked_about(&junos, "request system soft\tware add /var/tmp/x.tgz").is_some());
    let ios = guard_of(&workspace, "ios.yaml");
    assert!(asked_about(&ios, "clear ip bgp * vr\tf soft").is_some());
}

// Every shipped command, from its shortest form, with a tab inside its
// first word, and between its words.
#[test]
fn every_shipped_command_is_still_caught_with_tabs_in_it() {
    let listed = built_in_platforms();
    let mut lists = vec![(None, EVERYWHERE)];
    lists.extend(
        BUILT_IN_PLATFORMS
            .iter()
            .map(|platform| (Some(platform.name), platform.guarded_commands)),
    );
    for (platform, commands) in lists {
        let guard = CommandGuard::for_platform(platform, &listed);
        for command in commands.iter().copied() {
            let line = shortest_line(command);
            for variant in [
                format!("{}\t{}", &line[..1], &line[1..]),
                line.replace(' ', "\t"),
                format!("\t{line}\t"),
            ] {
                assert!(
                    asked_about(&guard, &variant).is_some(),
                    "{platform:?}: {variant:?} passed"
                );
            }
        }
    }
}

// Tabs are ordinary in what is pasted: none of this gets a question it
// would not get with blanks in their place.
#[test]
fn ordinary_text_with_tabs_sends_without_a_question() {
    let text = "\
Interface\tStatus\tProtocol\tDescription
GigabitEthernet0/1\tup\tup\tuplink to core
GigabitEthernet0/2\tadministratively down\tdown\treload pending
Gi1/0/1\tconnected\t10\ta-full\ta-1000\t10/100/1000BaseTX
Fa0/1\tnotconnect\t1\tauto\tauto
Eth1/1\t--\teth\taccess\tup\tnone
ge-0/0/0\tup\tup\tinet\t192.0.2.1/30
ethernet-1/1\tenable\tup\t100G
Host\tAddress\tSite\tLast reload
r1\t192.0.2.1\tams\t2026-12-01
fw1\t192.0.2.7\tfra\terase planned
192.0.2.0/24\t10\tformat\tyes
VLAN\tName\tStatus\tPorts
10\tusers\tactive\tGi1/0/1, Gi1/0/2
1\ta\tb\tc
Neighbor\tV\tAS\tMsgRcvd\tMsgSent\tUp/Down
no\tyes\tno
in\tout\terrors
interface GigabitEthernet0/1
\tdescription uplink\tto core
\tip address 192.0.2.1 255.255.255.252
\tno shutdown
\t\tservice-policy output\tQOS
router bgp 65000
\tneighbor 192.0.2.2 remote-as 65001
\taddress-family ipv4 unicast
\t\tneighbor 192.0.2.2 activate
\tshutdown
system {
\thost-name r1;
\tservices {
\t\tssh;
\t}
}
while read host; do
\tif ping -c1 $host; then
\t\techo\t$host\tup
\tfi
done
all:\tbuild test
\tcargo build
clear ip bgp * soft\tin
clear ip bgp 192.0.2.1 soft\tout
reload cancel\t! the change is confirmed
reload can\tcel
show running-config |\tformat\tjson
show run | format\tjson
write\tmemory
wr\tmem
show\treload
";
    let listed = built_in_platforms();
    let platforms: Vec<Option<&str>> = std::iter::once(None)
        .chain(BUILT_IN_PLATFORMS.iter().map(|shipped| Some(shipped.name)))
        .collect();
    let gate = PasteGate::new();
    let rules = PasteRules {
        guard_outside_production: true,
        ..PasteRules::OFF
    };
    for platform in platforms {
        let guard = CommandGuard::for_platform(platform, &listed);
        // The text asks nothing with blanks, so nothing below hides a
        // question that was there before.
        assert_eq!(
            guard.check(text.replace('\t', " ").lines()),
            [],
            "{platform:?}"
        );
        let planned = gate.plan(R1, text, now(LAB, guard), rules);
        assert_eq!(planned.plan.guarded, [], "{platform:?}");
        assert!(!planned.plan.confirm, "{platform:?}");
    }
}

#[test]
fn a_paste_and_a_group_paste_ask_about_a_command_with_a_tab_in_it() {
    let gate = PasteGate::new();
    let guard = CommandGuard::everywhere();
    let rules = PasteRules {
        guard_outside_production: true,
        ..PasteRules::OFF
    };
    let planned = gate.plan(R1, "show clock\nre\tload\n", now(LAB, guard.clone()), rules);
    assert!(planned.plan.confirm);
    assert_eq!(planned.plan.guarded.len(), 1);
    let hit = &planned.plan.guarded[0];
    assert_eq!((hit.number, hit.line.as_str()), (2, "reload"));
    assert_eq!(
        gate.pasted(
            Some(&planned.token),
            R1,
            b"re\tload\r",
            None,
            now(LAB, guard.clone())
        ),
        Err(PasteRefused::NotApproved)
    );

    let group = gate.plan_group(
        &[
            (R1, Some("re\tload\n"), now(LAB, guard.clone())),
            (R2, Some("Gi0/1\tup\n"), now(LAB, guard.clone())),
        ],
        rules,
        1,
    );
    assert!(group.plan.confirm);
    assert_eq!(group.plan.members[0].guarded.len(), 1);
    assert!(group.plan.members[1].guarded.is_empty());
}

// A pasted line can hold any number of tabs, and the plan is made while the
// window waits: a run of tabs, or a tab in every word after a long row of
// words that run another command, costs no more than the line's length.
#[test]
fn many_tabs_in_a_line_do_not_hold_the_window() {
    let guard = CommandGuard::everywhere();
    let wrappers = "env ".repeat(248);
    let started = std::time::Instant::now();
    let run_of_tabs = format!("{wrappers}re{}load", "\t".repeat(100_000));
    assert!(asked_about(&guard, &run_of_tabs).is_some());
    let no_wrappers = format!("re{}load", "\t".repeat(1_000_000));
    assert!(asked_about(&guard, &no_wrappers).is_some());
    // The same after a command that is left alone.
    let left_alone = format!("reload cancel{}! done", "\t".repeat(100_000));
    assert_eq!(asked_about(&guard, &left_alone), None);
    // Every option may take the word after it, or not.
    for option in ["-h x ", "-h systemctl ", "-h clear "] {
        let options = format!("sudo {}re{}load", option.repeat(20_000), "\t".repeat(100));
        assert!(asked_about(&guard, &options).is_some());
    }
    let many_lines = format!("{}re\tload\n", "env \t".repeat(198)).repeat(200);
    assert_eq!(guard.check(many_lines.lines()).len(), 200);
    let took = started.elapsed();
    assert!(took < std::time::Duration::from_secs(20), "{took:?}");
}

// --- #470: a line full of control characters, a command between two of
// them, and a tab that completes a word ---

// `^O` runs the line in readline and `^Z` in IOS configuration mode, so
// what stands between two of them is a command of its own.
#[test]
fn a_command_between_two_control_characters_is_guarded() {
    let guard = CommandGuard::everywhere();
    for (line, run) in [
        ("x\x0freload\x0fy", "reload"),
        ("x\x0freload in 5\x0fy", "reload in 5"),
        ("x\x0fhalt\x0fy\x0fz", "halt"),
        ("x\x0f\x0fwrite erase\x1ay", "write erase"),
        // A key that does nothing or rubs out, in the line that runs.
        ("x\x0fre\x00load\x0fy", "reload"),
        ("x\x0frelx\x08oad\x0fy", "reload"),
        // The first line runs too, whatever is left alone after it.
        ("reload\x0fcancel", "reload"),
        // With IOS's help and a tab that does nothing.
        ("x\x0frel?oad\x0fy", "reload"),
        ("x\x0f?qreload\x0fy", "reload"),
        ("x\x0fre\tload\x0fy", "reload"),
    ] {
        let Some((_, named)) = asked_about(&guard, line) else {
            panic!("{line:?} passed");
        };
        assert_eq!(named, run, "{line:?}");
    }
    for line in ["x\x0fshow reload\x0fy", "x\x0fshow ver\x0fy", "\x01\x01b"] {
        assert_eq!(asked_about(&guard, line), None, "{line:?}");
    }

    // Named in a paste (a key the user mapped: `user_keymap.rs`).
    let rules = PasteRules {
        guard_outside_production: true,
        ..PasteRules::OFF
    };
    let plan = plan_guarded_paste("x\x0freload\x0fy", &LAB, rules, &guard);
    assert!(plan.confirm);
    assert_eq!(plan.guarded.len(), 1, "{:?}", plan.guarded);
    assert_eq!(plan.guarded[0].line, "reload");
}

// A binary file pasted by mistake: a megabyte on one line, much of it
// control characters. The window waits for the plan.
#[test]
fn a_line_full_of_control_characters_does_not_hold_the_window() {
    const MEGABYTE: usize = 1_000_000;
    let guard = CommandGuard::everywhere();
    let full_of = |piece: &str| piece.repeat(MEGABYTE / piece.len());
    // Bytes in no order, as a program file has them.
    let mut state = 1_u32;
    let noise: String = std::iter::repeat_with(|| {
        state = state.wrapping_mul(1_103_515_245).wrapping_add(12_345);
        char::from((state >> 16) as u8 & 0x7f)
    })
    .filter(|c| !matches!(c, '\r' | '\n'))
    .take(MEGABYTE)
    .collect();
    let mut numbered = String::new();
    while numbered.len() < MEGABYTE {
        numbered.push_str(&format!("do {}\x01", numbered.len()));
    }
    for (name, line) in [
        ("a letter and ^A", full_of("a\x01")),
        ("^A alone", full_of("\x01")),
        ("^A and a tab", full_of("a\x01\t")),
        ("^A and a question mark", full_of("?\x01")),
        ("all three", full_of("r?\x01\t")),
        ("^O", full_of("a\x0f")),
        ("words that run another command", full_of("do \x01")),
        ("the same, each another", numbered),
        ("commands cut short", full_of("re \x01")),
        ("blanks and ^W", full_of("a \x17")),
        ("noise", noise),
        // With no control character in it.
        ("words alone", full_of("do ")),
        ("parts", full_of("a;")),
    ] {
        let started = std::time::Instant::now();
        let hit = asked_about(&guard, &line);
        let took = started.elapsed();
        eprintln!("{name}: {took:?}");
        // Noise this long has a word such as `er` in it somewhere.
        assert!(hit.is_none() || name == "noise", "{name}: {hit:?}");
        // Without optimisation and beside other tests; the figure of a
        // release build is in the pull request.
        assert!(
            took < std::time::Duration::from_secs(20),
            "{name}: {took:?}"
        );
        // What runs at its end is still seen.
        let last = format!("{line}\x15reload");
        assert!(asked_about(&guard, &last).is_some(), "{name}");
    }
}

// In a Linux shell a tab completes the word when it is the start of one
// command only: `rebo`, a tab and Enter run `reboot`.
#[test]
fn a_tab_that_completes_a_guarded_command_is_guarded() {
    let guard = CommandGuard::everywhere();
    for (line, command) in [
        ("rebo\t", "reboot"),
        ("reb\t", "reboot"),
        ("reb\t\t ", "reboot"),
        ("powero\t", "poweroff"),
        ("hal\t", "halt"),
        ("sudo rebo\t", "reboot"),
        ("/sbin/rebo\t", "reboot"),
        ("sync; rebo\t", "reboot"),
        ("rebo\t; exit", "reboot"),
        ("rebo\t-f", "reboot"),
        ("systemctl rebo\t", "systemctl reboot"),
        ("systemc\treboot", "systemctl reboot"),
        ("systemc\trebo\t", "systemctl reboot"),
        ("systemctl isolate reb\t", "systemctl isolate reboot.target"),
        ("shutdow\tnow", "shutdown <when>"),
        ("show ver\x15rebo\t", "reboot"),
        ("x\x0frebo\t\x0fy", "reboot"),
    ] {
        assert_eq!(
            asked_about(&guard, line)
                .map(|(command, _)| command)
                .as_deref(),
            Some(command),
            "{line:?}"
        );
    }
    for line in [
        // No tab, so it completes nothing; too short; not the command.
        "rebo",
        "re\t",
        "rebo now\t",
        "echo rebo\t",
        "reboo-notes\t",
        // Rows of a table.
        "power\tok",
        "power\t-5",
        "system\treboot",
        "hal\t9000",
        "tel\t0",
        "ini\t6",
    ] {
        assert_eq!(asked_about(&guard, line), None, "{line:?}");
    }
    let rules = PasteRules {
        guard_outside_production: true,
        ..PasteRules::OFF
    };
    let gate = PasteGate::new();
    assert!(
        gate.plan(R1, "rebo\t\n", now(LAB, guard.clone()), rules)
            .plan
            .confirm
    );
    assert!(!gate.plan(R1, "rebo\t", now(LAB, guard), rules).plan.confirm);
}

// --- #541: a trunk's VLAN list replaced, and `<number>` ---

#[test]
fn replacing_a_trunks_vlan_list_is_guarded_and_adding_to_it_is_not() {
    let listed = built_in_platforms();
    for platform in ["ios", "nxos", "eos"] {
        let guard = CommandGuard::for_platform(Some(platform), &listed);
        for line in [
            "switchport trunk allowed vlan 10",
            " switchport trunk allowed vlan 10,20-30",
            "sw tr al vl 10",
            "SW TRUNK ALL VLAN 1-4094",
            "interface Gi1/0/1 ; switchport trunk allowed vlan 10",
            "switchport\ttrunk\tallowed\tvlan\t10",
            "switchport trunk allowed vlan 10?",
        ] {
            let hits = guard.check([line]);
            assert_eq!(hits.len(), 1, "{platform}: {line:?} passed");
            assert_eq!(hits[0].source, GuardSource::Platform);
            let note = hits[0].note.expect("what the line does");
            assert!(
                note.contains("replaces the list") && note.contains("write add"),
                "{note}"
            );
        }
        for line in ["switchport trunk allowed vlan none", "sw tr al vl no"] {
            let hits = guard.check([line]);
            assert_eq!(hits.len(), 1, "{platform}: {line:?} passed");
            let note = hits[0].note.expect("what the line does");
            assert!(note.contains("every VLAN"), "{note}");
        }
        for line in [
            "switchport trunk allowed vlan add 10",
            "sw tr al vl ad 10",
            "switchport\ttrunk\tallowed\tvlan\tadd\t10",
            "switchport trunk allowed vlan remove 10",
            "switchport trunk allowed vlan except 10",
            "switchport trunk allowed vlan all",
            "switchport trunk allowed vlan",
            "no switchport trunk allowed vlan",
            "switchport trunk native vlan 10",
            "switchport access vlan 10",
            "show interfaces trunk | include 10",
        ] {
            assert_eq!(guard.check([line]), vec![], "{platform}: {line:?}");
        }
    }
    // Where the command is not the platform's, it is not asked about, and
    // the other commands say no more than their name.
    for platform in [None, Some("junos"), Some("frr")] {
        let guard = CommandGuard::for_platform(platform, &listed);
        assert_eq!(
            matched(&guard, "switchport trunk allowed vlan 10"),
            None,
            "{platform:?}"
        );
        assert_eq!(guard.check(["reload"])[0].note, None);
    }
}

#[test]
fn a_workspace_command_can_ask_for_a_number() {
    let (_temp, workspace) = workspace(
        "mine:\n  prompt: '>'\n  guarded_commands: ['vlan set <Number>', 'port <name> off']\n",
        &[("own.yaml", Some("mine"))],
    );
    assert!(
        workspace.problems().is_empty(),
        "{:?}",
        workspace.problems()
    );
    let guard = guard_of(&workspace, "own.yaml");
    for line in ["vlan set 7", "vlan set 7,9-12 now", "port uplink off"] {
        let hits = guard.check([line]);
        assert_eq!(hits.len(), 1, "{line:?} passed");
        assert_eq!(hits[0].note, None);
    }
    for line in ["vlan set", "vlan set add 7", "vlan set x7", "vlan set -7"] {
        assert_eq!(matched(&guard, line), None, "{line:?} was guarded");
    }
    let first = GuardedCommand::parse("<number> off", GuardSource::Workspace);
    assert!(first.is_err(), "{first:?}");
}
