//! `tunnel <workspace> [limit] [--port <number>...] [--legacy-login]`: loopback tunnels to
//! the hosts behind jump hosts, for the Python bridge (see
//! `enodix_core::tunnel`).
//!
//! The hosts are those `inventory` would export with the same limit (a
//! script job's scope included). Each chain is connected through the core
//! with the jump hosts' stored logins (from the running app, the keychain
//! or the vault, as for `credentials`, whose master password may be asked
//! on the terminal) and the app's known host keys; no host-key or login
//! question is asked. A script job's process asks the running app first, with
//! its job's token (#125): the app opens the tunnels over the connections to
//! jump hosts it shares, so that nothing logs in again. One JSON line on stdout says, per host behind jump
//! hosts, where its tunnel listens (`127.0.0.1` and a port) with the
//! device's trusted host keys, or why it is not tunnelled. Each `--port`
//! is a device port tunnelled too, for every host: a listening entry then
//! has `extra_ports`, from device port to the loopback port serving it. With
//! `--legacy-login` the hosts with legacy crypto on are logged in to here,
//! those reached directly included, as SSH libraries lack their algorithms
//! (#667): a listening entry then has the `login` that the tunnel takes
//! instead, and in `host_keys` the tunnel's own key; `legacy_login_error`
//! says why a host is not. Where a script job's app refuses the tunnels, none
//! is logged in to here either. The tunnels then serve until stdin ends (the starting process closed it, ended or was
//! killed); what goes wrong meanwhile is reported on stderr, one line each.

use std::io::Read;

use enodix_core::approvals::Approvals;
use enodix_core::credentials::{AgentEndpoint, AgentToken, AgentTunnels, LoginPlaces, Profiles};
use enodix_core::known_hosts::KnownHosts;
use enodix_core::preferences::Preferences;
use enodix_core::session::{LoginMethods, SessionManager};
use enodix_core::tunnel::{self, Planned, TunnelOptions, TunnelPlan, Tunnels};
use enodix_core::workspace::{HostId, Workspace};

use crate::credentials::{approval_to_print, data_folder, open_store};
use crate::{option_and_value, print, scoped_export, Failure, END_OF_OPTIONS, NAME};

/// The version of the JSON line's format.
const FORMAT: u32 = 1;

pub fn run(args: &[String]) -> Result<(), Failure> {
    let (args, legacy_login) = legacy_login(args)?;
    let (args, ports) = ports(&args)?;
    let (workspace, exported) = scoped_export(&args)?;
    let ids: Vec<HostId> = exported.hosts.into_iter().map(|host| host.id).collect();
    let behind = if legacy_login {
        tunnel::tunnelled_logging_in(&workspace, &ids)
    } else {
        tunnel::behind_jump_hosts(&workspace, &ids)
    };
    let refusal = match from_the_app(&behind, &ports, legacy_login)? {
        FromTheApp::Open(tunnels) => {
            let asked = behind.iter().filter(|id| {
                let host = workspace.resolve_host(id);
                legacy_login && host.is_some_and(|host| tunnel::logs_in(&host))
            });
            return serve_from_the_app(tunnels, &asked.cloned().collect::<Vec<_>>());
        }
        FromTheApp::NotAsked => None,
        FromTheApp::Refused(reason) => Some(reason),
    };
    let settings = data_folder()?;
    let known_hosts = KnownHosts::in_data_folder(&settings);
    // The devices' logins share a gate (#488), and one login to each jump
    // host unless the app's preference is not to (#125).
    let manager = (legacy_login && refusal.is_none()).then(|| {
        let methods = LoginMethods::in_data_folder(&settings);
        let manager = SessionManager::new(known_hosts.clone()).with_login_methods(methods);
        let sharing = Preferences::load(&settings).jump_sharing();
        manager.shared_jumps().set_sharing(sharing);
        manager
    });
    // No store is opened (no master password asked) when nothing is behind
    // a jump host.
    let (plan, approval) = if behind.is_empty() {
        (TunnelPlan::default(), None)
    } else {
        let store = open_store()?;
        // A proxy command runs only if this user approved it in the app
        // (#127): never asked here.
        let lookups = store.secret_lookups(false)?;
        let profiles = Profiles::new(store.store(), &workspace)
            .for_command_line()
            .with_places(LoginPlaces::in_data_folder(&settings))
            .with_approvals(Approvals::in_data_folder(&settings))
            .with_secret_lookups(&lookups);
        let plan = match (&manager, &refusal) {
            (Some(manager), _) => {
                let jumps = manager.shared_jumps();
                let profiles = profiles.with_shared_jumps(&jumps);
                tunnel::plan_logging_in(&workspace, &profiles, &known_hosts, &behind, &ports)
            }
            (None, refusal) => {
                let mut plan = tunnel::plan(&workspace, &profiles, &known_hosts, &behind, &ports);
                if let (true, Some(reason)) = (legacy_login, refusal) {
                    say_not_logged_in(&mut plan, &workspace, &behind, reason);
                }
                plan
            }
        };
        (plan, approval_to_print(&store))
    };

    let runtime = tokio::runtime::Builder::new_multi_thread()
        .worker_threads(2)
        .enable_all()
        .build()
        .map_err(|error| Failure::Error(format!("cannot start: {error}")))?;
    let report = |event| eprintln!("{NAME}: tunnel: {event}");
    let options = TunnelOptions::default();
    let tunnels = runtime
        .block_on(async {
            match &manager {
                Some(manager) => Tunnels::open_with(manager, plan, options, report).await,
                None => Tunnels::open(plan, known_hosts, options, report).await,
            }
        })
        .map_err(|error| Failure::Error(format!("cannot listen on 127.0.0.1: {error}")))?;
    let mut line = serde_json::json!({ "format": FORMAT, "tunnels": tunnels.status() });
    if let Some(approval) = approval {
        line["approval"] = approval.as_str().into();
    }
    print(&format!("{line}\n"))?;

    until_let_go();
    drop(tunnels);
    runtime.shutdown_background();
    Ok(())
}

/// Waits until whoever started it lets go of stdin.
fn until_let_go() {
    let mut sink = [0u8; 256];
    let mut stdin = std::io::stdin().lock();
    while matches!(stdin.read(&mut sink), Ok(n) if n > 0) {}
}

/// Says of the hosts of `plan` with legacy crypto on that they are not logged
/// in to for the script (#667), as the app gave `reason` against the job's
/// tunnels: what the app refuses is not done around it.
fn say_not_logged_in(plan: &mut TunnelPlan, workspace: &Workspace, hosts: &[HostId], reason: &str) {
    let error = format!("the app did not open the job's tunnels: {reason}");
    let host = |id: &HostId| workspace.resolve_host(id);
    for planned in &mut plan.hosts {
        if let Planned::Ready(request) = planned {
            if host(&request.host).is_some_and(|host| tunnel::logs_in(&host)) {
                request.login_error = Some(error.clone());
            }
        }
    }
    let direct = hosts
        .iter()
        .filter(|id| !plan.hosts.iter().any(|planned| planned.host() == *id))
        .map(|id| Planned::Direct {
            host: id.clone(),
            reason: error.clone(),
        })
        .collect::<Vec<_>>();
    plan.hosts.extend(direct);
}

/// What became of asking the running app for a script job's tunnels.
enum FromTheApp {
    Open(AgentTunnels),
    /// This is no script job's process, or no app listens.
    NotAsked,
    /// It opens none, for this reason.
    Refused(String),
}

/// The tunnels the running app opens for the script job this process is of
/// (#125). Those it does not open are opened here.
fn from_the_app(
    hosts: &[HostId],
    ports: &[u16],
    legacy_login: bool,
) -> Result<FromTheApp, Failure> {
    let Some(token) = AgentToken::from_environment().filter(|_| !hosts.is_empty()) else {
        return Ok(FromTheApp::NotAsked);
    };
    let endpoint = AgentEndpoint::for_data_folder(&data_folder()?);
    Ok(
        match AgentTunnels::open(&endpoint, &token, hosts, ports, legacy_login) {
            Ok(Some(tunnels)) => FromTheApp::Open(tunnels),
            Ok(None) => FromTheApp::NotAsked,
            Err(error) => {
                // An older app does not know the request.
                eprintln!("{NAME}: tunnel: not opened by the app, so opened here: {error}");
                FromTheApp::Refused(error.to_string())
            }
        },
    )
}

/// Prints where the app's tunnels listen, and keeps them open until stdin
/// ends: they end with this process's connection to the app. `logs_in`: the
/// hosts it was asked to log in to (#667).
fn serve_from_the_app(mut tunnels: AgentTunnels, logs_in: &[HostId]) -> Result<(), Failure> {
    let mut status = tunnels.status().clone();
    say_the_app_is_older(&mut status, logs_in);
    let line = serde_json::json!({ "format": FORMAT, "tunnels": status });
    print(&format!("{line}\n"))?;
    std::thread::spawn(move || {
        while let Some(event) = tunnels.next_event() {
            eprintln!("{NAME}: tunnel: {event}");
        }
        eprintln!("{NAME}: tunnel: the app closed the tunnels");
    });
    until_let_go();
    Ok(())
}

/// Says so of the hosts of `logs_in` where the app did not answer that it was
/// to log in to them: one from before #667, still running.
fn say_the_app_is_older(status: &mut serde_json::Value, logs_in: &[HostId]) {
    let error = "the enodix app that is running is an older version, which does not log in for \
                 scripts: start it again";
    let Some(entries) = status.as_array_mut() else {
        return;
    };
    for host in logs_in {
        let entry = entries
            .iter_mut()
            .find(|entry| entry["host"] == *host.as_str());
        match entry {
            None => entries.push(serde_json::json!({
                "host": host,
                "status": "direct",
                "legacy_login_error": error,
            })),
            Some(entry) => {
                let answered = ["login", "legacy_login_error"]
                    .iter()
                    .any(|field| !entry[*field].is_null());
                if entry["status"] == "listening" && !answered {
                    entry["legacy_login_error"] = error.into();
                }
            }
        }
    }
}

/// Takes the `--legacy-login` options out of `args`, up to the end of the
/// options (`--`): the rest, and whether there was one.
fn legacy_login(args: &[String]) -> Result<(Vec<String>, bool), Failure> {
    let options = args.iter().position(|arg| arg == END_OF_OPTIONS);
    let (options, others) = args.split_at(options.unwrap_or(args.len()));
    let mut rest = Vec::with_capacity(args.len());
    let mut given = false;
    for arg in options {
        match option_and_value(arg) {
            ("--legacy-login", None) => given = true,
            ("--legacy-login", Some(_)) => {
                return Err(Failure::Usage("--legacy-login takes no value".into()))
            }
            _ => rest.push(arg.clone()),
        }
    }
    rest.extend(others.iter().cloned());
    Ok((rest, given))
}

/// Takes the `--port <number>` (or `--port=<number>`) options out of
/// `args`, up to the end of the options (`--`): the rest, and the ports in
/// the order given. A value that is not a port (1 to 65535, in digits) is a
/// usage error.
fn ports(args: &[String]) -> Result<(Vec<String>, Vec<u16>), Failure> {
    let mut rest = Vec::with_capacity(args.len());
    let mut ports = Vec::new();
    let mut args = args.iter();
    while let Some(arg) = args.next() {
        if arg == END_OF_OPTIONS {
            rest.push(arg.clone());
            rest.extend(args.by_ref().cloned());
            break;
        }
        let (option, attached) = option_and_value(arg);
        if option != "--port" {
            rest.push(arg.clone());
            continue;
        }
        let value = match attached {
            // Checked as a port below, the empty value too.
            Some(value) => value,
            None => args
                .next()
                .map(String::as_str)
                .filter(|value| !value.starts_with('-'))
                .ok_or_else(|| Failure::Usage("--port needs a value".into()))?,
        };
        let port = Some(value)
            .filter(|value| !value.is_empty() && value.bytes().all(|b| b.is_ascii_digit()))
            .and_then(|value| value.parse::<u16>().ok())
            .filter(|&port| port != 0)
            .ok_or_else(|| {
                Failure::Usage(format!(
                    "--port takes a port from 1 to 65535, not {value:?}"
                ))
            })?;
        ports.push(port);
    }
    Ok((rest, ports))
}
