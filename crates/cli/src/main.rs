//! The headless binary: the core from the command line, with no window. It
//! needs no running app, but asks it for credentials while it runs (see
//! `credentials`). Its command line is a contract (the Python bridge
//! builds on it, `tests/` checks it); see `usage`.
//!
//! Exit status: 0 done, 1 refused or failed (the reason on stderr), 2 a
//! command line it does not understand; `run` and `backup` add 3 to 5,
//! `session expect` 6 (see `usage`).

use std::io::{self, Write};
use std::process::ExitCode;

use enodix_core::app_state::same_folder;
use enodix_core::credentials::AGENT_TOKEN_VARIABLE;
use enodix_core::import::netbox::visible;
use enodix_core::inventory::{export_within, hosts_within, ExportError, InventoryExport, Limit};
use enodix_core::job::script::{ScriptTargets, TARGETS_VARIABLE};
use enodix_core::known_hosts::KnownHosts;
use enodix_core::schedule::LATEST_START_MINUTES;
use enodix_core::workspace::{folder_kind, FolderKind, HostId, Workspace};
use serde::Serialize;

mod approvals;
mod checks;
mod credentials;
mod jobs;
mod logs;
mod netbox;
mod policy;
mod schedules;
mod sessions;
mod tunnel;

use credentials::PRODUCT;

pub(crate) const NAME: &str = env!("CARGO_BIN_NAME");

fn usage() -> String {
    format!(
        "\
Usage:
  {NAME} inventory <workspace folder> [--folder <path> | --filter <name> | --host <id>...]
  {NAME} credentials <workspace folder> <host id>
  {NAME} credentials <workspace folder> --host <id>...
  {NAME} secret <workspace folder> <name>
  {NAME} tunnel <workspace folder> [--folder <path> | --filter <name> | --host <id>...]
                [--port <number>...] [--legacy-login]
  {NAME} netbox preview|apply <workspace folder> --url <address> --token-secret <name>
                [--nautobot] [--site <slug>...] [--role <slug>...] [--tag <slug>...]
                [--status <name>...] [--folder <path>] [--ca-file <pem file>]
                [--update [--rename]] [--expect-digest <digest>]
  {NAME} run <workspace folder> <saved job> [--folder <path> | --filter <name> | --host <id>...]
                [--production] [--plan] [--expect-digest <digest> [--confirm-guarded]]
                [--allow-skipped] [--go-on-anyway | --scheduled <name> [--due <when>]] [--json]
  {NAME} backup <workspace folder> [--folder <path> | --filter <name> | --host <id>...]
                [--production] [--plan] [--expect-digest <digest> [--confirm-guarded]]
                [--allow-skipped] [--go-on-anyway | --scheduled <name> [--due <when>]] [--json]
  {NAME} check <workspace folder> [--folder <path> | --filter <name> | --host <id>...]
                [--rule <name>...] [--json | --csv]
  {NAME} logins list <workspace folder> [--profile <name>...] [--proxy-login <secret>...]
                [--json]
  {NAME} logins accept <workspace folder> [--profile <name>...] [--proxy-login <secret>...]
                [--expect-digest <digest>]
  {NAME} proxy-login list <workspace folder> [--json]
  {NAME} proxy-login mark <workspace folder> <secret> [--yes]
  {NAME} proxy-login unmark <workspace folder> <secret>
  {NAME} session list
  {NAME} session ask [<host>...]
  {NAME} session send <session> [--no-enter] [<text> | -]
  {NAME} session read <session>
  {NAME} session expect <session> <pattern> [--timeout <seconds>]
  {NAME} logs check [<log folder>] [--copy] [--expect <hash>] [--json]
  {NAME} policy [--json]
  {NAME} policy check <file>
  {NAME} policy template <folder>
  {NAME} clear-keychain --yes
  {NAME} unregister-schedules --yes
  {NAME} [--test-run] [--approval-from-stdin] <command> <arguments>
  {NAME} --help | --version

inventory   prints the workspace's hosts as JSON, each with the settings that
            apply to it, its jump hosts, folders, tags and custom fields (no
            secrets). Limit it to the hosts in a folder and below
            (--folder), to a saved filter's (--filter), or to host ids
            (--host, repeated). Problems with workspace files go to stderr
            and into the JSON's \"problems\"; they do not stop the export.
credentials prints, as JSON, the login of the credential profile a host
            uses: username, then password, private key file and passphrase,
            or nothing for the SSH agent; and any enable secret. With
            --host (repeated) it answers for many hosts in one run, as JSON
            {{\"format\": 1, \"hosts\": [...]}}: for each host (in the order
            given, once each) \"host\", and either \"login\" (what the
            one-host form prints) or \"refused\" (why, as the one-host form
            says it), the other null. Each host is checked by itself: one
            refused does not stop the others, and the exit status is 0. An
            unknown host, or a store that cannot be read, is status 1 and
            prints nothing.
secret      prints, as JSON, the value of the workspace's named secret.
tunnel      opens a loopback tunnel to each host behind jump hosts (in the
            same limits as inventory), through its jump chain as {PRODUCT}
            would connect, with the jump hosts' stored logins and the host
            keys {PRODUCT} trusts; it asks no host-key or login question
            (only the vault's master password, as for credentials). Prints one JSON line: for
            each such host, the 127.0.0.1 port that reaches its SSH port
            and its trusted host keys, or why it is not tunnelled. Then
            serves the ports, reporting failures on stderr, until its
            standard input ends: keep it open while the tunnels are used.
            Each --port (repeated, 1 to 65535: NETCONF's 830, an API's
            443) is a device port tunnelled too, for every host, through
            the same jump hosts; a listening host then has \"extra_ports\",
            from device port to the 127.0.0.1 port that reaches it. Nothing
            checks that the device listens on it. With --legacy-login the
            hosts with legacy crypto on, those reached directly included, are
            logged in to by {PRODUCT} with their stored login, for SSH
            libraries that lack the outdated algorithms they need: a
            listening host then has \"login\", the username and password its
            port takes instead, while \"host_keys\" is the tunnel's own key
            and \"device_host_keys\" the device's; \"legacy_login_error\"
            says why a host is not logged in to.
netbox      reads the devices of a NetBox (or, with --nautobot, a Nautobot) at
            --url and writes them as host files into the workspace, one way:
            the site (Nautobot: the location) is the folder; the name, primary
            IP address, vendor, model, platform, role, rack, serial number,
            tags and custom fields become the host's. The API token is the
            workspace's named secret --token-secret, read as `secret` reads it.
            preview writes nothing and prints, as JSON, what apply would do;
            apply creates the new hosts and, with --update, takes the system's
            values into the hosts that carry a device's id (netbox_id, or
            nautobot_id, found anywhere in the workspace: a host of the same
            name that someone wrote is never replaced). What the last sync
            wrote and the system no longer gives (a tag, a serial, a custom
            field) is cleared; tags and fields added by hand are kept.
            --rename also gives a host its device's new name. The preview
            lists what an update would clear and prints a digest; apply
            --expect-digest <digest> writes nothing when the system's answer
            or a host it would rewrite changed since. The digest does not
            cover --url or the switches (--update, --rename). Nothing is ever deleted:
            hosts whose device is gone or no longer matches the filters are
            listed as no_longer_in_netbox.
            --site, --role, --tag and --status (repeated: any of them) narrow
            the devices; --folder is the workspace folder the site folders go
            into. The address must be https (plain http only for this
            computer) and its certificate is always checked: --ca-file adds a
            PEM file of certificates to trust.
run         runs a saved job of the workspace (a snippet, with lines or with
            steps; not a Python script) as {PRODUCT} would, with no window:
            on its own target, or on those of its hosts the limit names.
backup      backs up the configuration of the hosts in the limit (all of
            them without one), as {PRODUCT}'s config backup does.
            Both keep the run with {PRODUCT}'s runs and the configurations in
            its config history, and print a summary (--json: as JSON). Nobody
            is asked anything: production hosts are left out unless
            --production is given, and hosts the command guard would ask about
            unless --confirm-guarded is, which is only taken with
            --expect-digest. One host is sent a profile's password first: if
            it refuses it, the others with that profile are not tried, as a
            wrong password sent to all of them can lock a shared account;
            --go-on-anyway tries every host (for devices that each have an
            account of their own). A host whose key {PRODUCT} has not trusted, or
            whose key changed, fails with the reason. --plan only shows what
            would run (each host's lines) and the plan's digest, connecting to
            nothing; --expect-digest <digest> refuses a run whose plan has
            another (a snippet, the job, the hosts or how any of them is
            reached changed): give it to every scheduled run. Exit status:
              0  every host ran and finished
              1  a host failed, was not tried or was cancelled, nothing could
                 run, the git store failed, the digest differs, or the run
                 was refused
              2  the command line is not understood
              3  every host that ran finished, but hosts were left out
                 (skipped, as the summary says why); --allow-skipped makes
                 this 0
              4  every host that ran finished, but the run could not be kept
                 whole with {PRODUCT}'s runs (not changed by --allow-skipped)
              5  with --scheduled: nothing ran, because the logins are in the
                 vault (nobody is there to unlock it) or none can be read,
                 the digest differs, it started too late (--due), or it
                 could not be planned (its saved job is gone, say) or
                 started; kept with {PRODUCT}'s runs as a run that did not
                 run, saying why (a run that cannot be written is 1 with
                 nothing kept)
            The first that applies, in the order 5, 1, 4, 3. --plan exits 0
            (or 1 when the digest differs).
            --scheduled <name> is for a run a schedule starts: it needs
            --expect-digest, names the schedule in the kept run, and never
            asks anyone: logins come from the keychain only, never from the
            running {PRODUCT} or the vault. When a host refused a profile's
            password in the job's last run, no host is logged in to with it
            until the profile is changed, or until the job is started by hand
            and lets it in. --due <when> (with --scheduled only) says when that
            schedule is due, on this computer's clock: 02:00, 06:00,18:00 or
            Mon,Fri 02:00. A run that starts more than {LATEST_START_MINUTES} minutes after
            the last of those times, as after a night the computer slept
            through, runs nothing.
check       checks the newest backup of the hosts in the limit (all of them
            without one) against the workspace's configuration checks that
            are turned on, or only those named with --rule (repeated). It
            reads the backups {PRODUCT} keeps on this computer: it connects
            to nothing. Prints each check with how many hosts passed, failed
            and were not checked, and what is wrong on which line, secrets
            masked; --json prints it as JSON {{\"format\": 1, \"ok\": ...,
            \"rules\": [...]}}, --csv as a table. Exit status 1: a host
            failed, or a check names something the workspace does not have.
            Hosts that could not be checked (no backup yet, say) are listed
            and change nothing about the exit status.
logins      the stored logins that wait for a yes before they go anywhere
            (as {PRODUCT}'s card of them shows them): a host file this
            computer has not seen, a changed address, port, proxy, way
            (SSH, telnet, serial), TLS turned off or another profile, and a
            proxy login's first use at a proxy. Until confirmed, run,
            backup, credentials and tunnel refuse them. list prints them
            (control and invisible characters as \\u{{..}}; --json: as JSON)
            and the digest of the listing; --profile and --proxy-login
            (repeated) narrow it. accept confirms them: it shows them on the
            terminal and asks; with nobody to ask it takes only
            --expect-digest, the digest list printed for the same
            narrowing, and refuses if anything changed since. A login that
            changed after it was listed is never confirmed.
proxy-login lists the workspace's named secrets and which are proxy logins
            (only a marked one is ever sent to a proxy), and the hosts that
            name each; mark marks one, after showing the hosts and proxies
            that name it and asking on the terminal (with nobody to ask,
            --yes); unmark takes the mark away. Its first use at each proxy
            still waits for logins accept.
            logins and proxy-login are only for a workspace folder approved
            on this computer, never in a script job, and are refused while
            {PRODUCT} runs here (give these approvals in it).
session     drives the sessions open in {PRODUCT} that the user lets a
            script drive, for a script {PRODUCT} runs as a job only
            (with the job's token, {AGENT_TOKEN_VARIABLE}); anything else is
            refused. ask asks the user, in {PRODUCT}, to let this run drive
            the open sessions of the hosts named (none named: any of the
            workspace's), and waits for the answer; list lists what this run
            was granted, an ended grant with why (the user typed into the
            session, took it back, the session closed). Both print JSON
            {{\"format\": 1, \"sessions\": [...]}}, each with \"session\" (the
            number the other calls take), \"name\", \"host\", \"environment\"
            and \"ended\". send types the text into the session, each line
            followed by Enter (the last too, unless --no-enter), as a paste
            of it would go: the command guard, the production question (the
            lines shown and confirmed in {PRODUCT} first) and the paste
            preferences apply; control characters are refused; a session in
            the multi-send group takes nothing. Without a text, or with -,
            the text is read from standard input (keep a password off the
            command line). read prints what the session showed since the
            last read; expect waits until the pattern (text, or a regular
            expression between slashes) shows, at most --timeout seconds
            (30 unless given), and prints what showed up to it, as
            {{\"format\": 1, \"text\": ..., \"dropped\": ...}} (dropped: older
            output was lost unread). Exit status 6: expect timed out.
logs        check reads a folder of session logs (without one, the folder
            {PRODUCT} logs to on this computer, but for one a workspace
            suggests) and compares each log, and each job run kept on this
            computer, with the record of hashes {PRODUCT} keeps in its
            \"integrity\" folder. It names every log that is missing, changed
            or added, every job run that is missing or changed and every
            place where the record itself does not hold together, lists the
            logs and runs that were never finished, and prints the hash of
            the record's last entry. The record is not signed: who can write
            the folder can change a log and write a record that fits. Keep
            that hash somewhere they cannot reach, and give it later with
            --expect: it must still be in the record. --copy: the folder is
            one {PRODUCT} copies logs to, where logs that were never
            finished are not missing. Exit status 0: all as
            recorded; 1: something is not, or there is no record. --json
            prints {{\"format\": 1, \"passed\": ..., \"findings\": [...], ...}}.
policy      prints what an administrator has decided for everybody who uses
            this computer, what of the policy is not applied and why, and
            who else can change it (--json: as JSON). Exit status 1 when the
            policy is not applied as it should be; a setting this version does
            not know is named and is no failure. Any other command says what is
            wrong with the policy on stderr and goes on.
            check reads a policy file anywhere, before it is rolled out:
            status 1 for anything wrong with it, an unknown setting too. It
            does not check who can change the file.
            template writes the settings for the Group Policy editor of
            Windows to a folder, as an ADMX and an ADML file.
clear-keychain
            removes every credential profile and named secret {PRODUCT}
            keeps in the system keychain, of every workspace, and says how
            many it removed. Without --yes it only says how many it would
            remove, and removes nothing. The vault is not touched. The
            logins of a data folder of its own (ENODIX_DATA_DIR) have
            names of their own there and stay; run with that folder, it
            removes those only, or nothing if the folder has none or was
            moved or copied and {PRODUCT} not started with it since.
            Uninstalling {PRODUCT} with its data deleted runs it.
unregister-schedules
            removes from the system's scheduler (Task Scheduler on Windows,
            the user's systemd timers on Linux) every task {PRODUCT}
            registered on this computer for its schedules, of every
            workspace, and every other task in {PRODUCT}'s own place there
            (its Task Scheduler folder, its systemd units named
            <product>-schedule-<id>), set from another data folder say;
            nothing outside it. The schedules themselves stay in the data
            folder, and {PRODUCT} registers them again when it next starts.
            Without --yes it only says how many it would remove.
            Uninstalling {PRODUCT} runs it; on Linux, run it before
            removing the package.

A value that starts with - goes after --, which ends the options
(`{NAME} secret -- <workspace folder> -ro`); an option's value can always be
given as --folder=<value> (likewise --filter=, --host= and --port=).

Credentials come from {PRODUCT} while it runs and its vault, if it has
one, is unlocked. Otherwise they are read here: from the keychain, or from
the vault after asking for its master password on the terminal. With a
vault and neither {PRODUCT} unlocked nor a terminal, they are refused.

Run by a script job of {PRODUCT} ({TARGETS_VARIABLE} names the job's
hosts), every command reads only that job's workspace, inventory shows only
the job's hosts, and credentials are given only for them (the workspace's
named secrets stay readable). {PRODUCT} itself enforces this for what
it gives out: a job's processes ask with the job's token ({AGENT_TOKEN_VARIABLE})
and get only its hosts' logins; any other program is answered only for the
workspace open in {PRODUCT}, and only after the user says yes there: run by
hand, every run asks. --approval-from-stdin, before the command, is for a
program that runs {NAME} many times (the Python package does): the first
line of standard input is the approval an earlier yes handed out (an empty
line: none), and when {PRODUCT} hands out one the JSON has \"approval\". A
valid approval is answered with no question; keep it in memory only and
give it to the next run the same way, never in an argument, a variable or
a file.

--test-run, before the command (with --approval-from-stdin in either
order), marks a run of {PRODUCT}'s own tests: only then are
ENODIX_KEYCHAIN_PREFIX and ENODIX_FORMER_KEYCHAIN_PREFIXES (keychain entries
under another name than {PRODUCT}'s) honoured, and stderr says a test prefix
is in use. Set without it, they are ignored, with a warning on stderr, and
clear-keychain refuses to run (status 2). ENODIX_POLICY_FILE (a policy file,
for a computer that has no policy) is honoured in a test run only too. In one,
unregister-schedules removes the task files a test wrote in the data
folder's test-scheduled-tasks folder, never a task of the system's
scheduler. ENODIX_DATA_DIR (another data folder) is always honoured.
"
    )
}

/// What went wrong, and the exit status it gives.
pub(crate) enum Failure {
    /// The command line makes no sense: status 2, with a hint.
    Usage(String),
    /// The command was understood but cannot be done: status 1.
    Error(String),
    /// `run` or `backup` (#362): every host that ran finished, but hosts
    /// were left out ([`jobs::SKIPPED_STATUS`]) or the run is not kept
    /// whole ([`jobs::NOT_KEPT_STATUS`]); the summary was printed. Or
    /// `session expect` waited in vain ([`sessions::TIMED_OUT_STATUS`]).
    Incomplete { status: u8, message: String },
}

fn main() -> ExitCode {
    // Who is running this, asked of the system off this thread (#363).
    enodix_core::logging::start_operator_lookup();
    let args: Vec<String> = std::env::args().skip(1).collect();
    match run(&args) {
        Ok(()) => ExitCode::SUCCESS,
        Err(Failure::Usage(message)) => {
            let message = visible_lines(&message);
            eprintln!("{NAME}: {message}\nRun `{NAME} --help` for how to use it.");
            ExitCode::from(2)
        }
        Err(Failure::Error(message)) => {
            eprintln!("{NAME}: error: {}", visible_lines(&message));
            ExitCode::from(1)
        }
        Err(Failure::Incomplete { status, message }) => {
            eprintln!("{NAME}: error: {}", visible_lines(&message));
            ExitCode::from(status)
        }
    }
}

fn run(args: &[String]) -> Result<(), Failure> {
    // The options before the command, in any order, each once (see
    // `credentials`).
    let mut args = args;
    let mut test_run = false;
    loop {
        match args.first().map(String::as_str) {
            Some(credentials::APPROVAL_OPTION) => credentials::read_approval()?,
            Some(credentials::TEST_RUN_OPTION) if test_run => {
                return Err(Failure::Usage(format!(
                    "{} given twice",
                    credentials::TEST_RUN_OPTION
                )));
            }
            Some(credentials::TEST_RUN_OPTION) => test_run = true,
            _ => break,
        }
        args = &args[1..];
    }
    let test_variables = credentials::read_test_variables(test_run);
    // Ignored, they would make it remove the app's own entries in place of
    // those they name: refused before any store opens.
    if args.first().map(String::as_str) == Some("clear-keychain") {
        test_variables.refuse_clearing()?;
    }
    for line in test_variables.said() {
        eprintln!("{NAME}: {line}");
    }
    // The administrator's policy (#176). The core asks it by itself; here it
    // is said what is wrong with it, but where nothing is done or the
    // command says it.
    policy::start(test_run);
    if !matches!(
        args.first().map(String::as_str),
        None | Some("--help" | "-h" | "help" | "--version" | "-V" | "policy")
    ) {
        policy::say_notices();
    }
    command(args, test_run)
}

fn command(args: &[String], test_run: bool) -> Result<(), Failure> {
    match args.first().map(String::as_str) {
        None => Err(Failure::Usage("no command given".into())),
        Some("--help" | "-h" | "help") => print(&usage()),
        Some("--version" | "-V") => print(&format!("{NAME} {}\n", env!("CARGO_PKG_VERSION"))),
        Some("inventory") => inventory(&args[1..]),
        Some("credentials") => credentials::host(&args[1..]),
        Some("secret") => credentials::secret(&args[1..]),
        Some("tunnel") => tunnel::run(&args[1..]),
        Some("netbox") => netbox::run(&args[1..]),
        Some("run") => jobs::run(&args[1..]),
        Some("backup") => jobs::backup(&args[1..]),
        Some("check") => checks::run(&args[1..]),
        Some("clear-keychain") => credentials::clear_keychain(&args[1..]),
        Some("unregister-schedules") => schedules::unregister(&args[1..], test_run),
        Some("logins") => approvals::logins(&args[1..]),
        Some("proxy-login") => approvals::proxy_login(&args[1..]),
        Some("session") => sessions::run(&args[1..]),
        Some("logs") => logs::run(&args[1..]),
        Some("policy") => policy::run(&args[1..]),
        Some(other) => Err(Failure::Usage(format!("unknown command {other:?}"))),
    }
}

/// `inventory <workspace> [limit]`.
fn inventory(args: &[String]) -> Result<(), Failure> {
    let (workspace, exported) = scoped_export(args)?;
    // Only read, never made a workspace (#131): say why it lists nothing.
    if folder_kind(workspace.root()).is_ok_and(|kind| kind == FolderKind::Other) {
        eprintln!(
            "{NAME}: warning: {} is not a workspace: no host files and no _workspace.yaml there \
             (nothing was written into it)",
            workspace.root().display()
        );
    }
    for problem in &exported.problems {
        warn(problem);
    }
    print_pretty(&with_host_keys(exported), "inventory")
}

/// The export with each host's `host_keys`: the keys the app trusts for its
/// address and port (`algorithm base64`, as a known-hosts line has them;
/// none for a host whose key it has not trusted, or a serial one). A script
/// reaching a host by itself checks its key against these (the Python
/// package does), as the app does for every unattended connection. A
/// known-hosts file that cannot be read gives none, and a warning.
fn with_host_keys(exported: InventoryExport) -> serde_json::Value {
    let mut value = serde_json::to_value(&exported).expect("the export serialises");
    let known_hosts = match credentials::data_folder() {
        // Read once: an inventory can have thousands of hosts.
        Ok(folder) => Some(KnownHosts::in_data_folder(&folder).snapshot()),
        Err(_) => None,
    };
    let mut warned = false;
    let hosts = value["hosts"].as_array_mut().expect("hosts is a list");
    for (host, exported) in hosts.iter_mut().zip(&exported.hosts) {
        let keys = match (&known_hosts, exported.settings.port) {
            (Some(known), Some(port)) => {
                let trusted = match known {
                    Ok(known) => known.trusted(&exported.address, port),
                    Err(error) => Err(error.clone()),
                };
                trusted.unwrap_or_else(|error| {
                    if !warned {
                        warn(format!("{error}: no host keys are given"));
                        warned = true;
                    }
                    Vec::new()
                })
            }
            _ => Vec::new(),
        };
        let texts: Vec<String> = keys
            .iter()
            .filter_map(|key| key.to_openssh().ok())
            .map(|text| {
                text.split_whitespace()
                    .take(2)
                    .collect::<Vec<_>>()
                    .join(" ")
            })
            .collect();
        host["host_keys"] = serde_json::json!(texts);
    }
    value
}

/// The workspace and the export of `<workspace> [limit]` (`args`), within
/// the script job's hosts if this runs for one.
fn scoped_export(args: &[String]) -> Result<(Workspace, InventoryExport), Failure> {
    scoped(args, export_within)
}

/// The workspace and only the ids of the hosts [`scoped_export`] has.
pub(crate) fn scoped_hosts(args: &[String]) -> Result<(Workspace, Vec<HostId>), Failure> {
    scoped(args, hosts_within)
}

fn scoped<T>(
    args: &[String],
    of: impl FnOnce(&Workspace, &Limit, Option<&[HostId]>) -> Result<T, ExportError>,
) -> Result<(Workspace, T), Failure> {
    let ([root], limit) = arguments_and_limit(args, ["workspace folder"])?;
    let workspace = credentials::open_workspace(root)?;
    let scope = job_scope(&workspace)?;
    let scope = scope.as_ref().map(|targets| targets.hosts.as_slice());
    let found = of(&workspace, &limit, scope).map_err(|error| Failure::Error(error.to_string()))?;
    Ok((workspace, found))
}

/// `N` arguments (named `names`, in order) and a limit
/// (`[--folder <path> | --filter <name> | --host <id>...]`), in any order.
pub(crate) fn arguments_and_limit<'a, const N: usize>(
    args: &'a [String],
    names: [&str; N],
) -> Result<([&'a str; N], Limit), Failure> {
    let mut given: Vec<&str> = Vec::with_capacity(N);
    let mut folder: Option<&str> = None;
    let mut filter: Option<&str> = None;
    let mut hosts: Vec<String> = Vec::new();
    let mut options_ended = false;
    let mut args = args.iter();
    while let Some(arg) = args.next() {
        if options_ended || !arg.starts_with('-') {
            if given.len() == N {
                return Err(Failure::Usage(format!("unexpected argument {arg:?}")));
            }
            given.push(arg.as_str());
            continue;
        }
        if arg == END_OF_OPTIONS {
            options_ended = true;
            continue;
        }
        let (option, attached) = option_and_value(arg);
        let mut value = || option_value(option, attached, &mut args);
        match option {
            "--folder" => set_once(&mut folder, "--folder", value()?)?,
            "--filter" => set_once(&mut filter, "--filter", value()?)?,
            "--host" => hosts.push(value()?.to_owned()),
            _ => return Err(unknown_option(arg)),
        }
    }
    if let Some(missing) = names.get(given.len()) {
        return Err(Failure::Usage(format!("no {missing} given")));
    }
    let given: [&str; N] = given.try_into().expect("exactly N arguments");
    let limit = match (folder, filter, hosts.is_empty()) {
        (None, None, true) => Limit::All,
        (Some(folder), None, true) => Limit::Folder(folder.to_owned()),
        (None, Some(filter), true) => Limit::Filter(filter.to_owned()),
        (None, None, false) => Limit::Hosts(hosts),
        _ => {
            return Err(Failure::Usage(
                "give only one of --folder, --filter and --host".into(),
            ))
        }
    };
    Ok((given, limit))
}

/// The hosts of the script job this process runs for, if it runs for one
/// ([`TARGETS_VARIABLE`] set); refused for another workspace than the
/// job's, or when the job's file cannot be read (never more than the job's
/// hosts by mistake).
pub(crate) fn job_scope(workspace: &Workspace) -> Result<Option<ScriptTargets>, Failure> {
    let Some(targets) = ScriptTargets::from_environment() else {
        return Ok(None);
    };
    let targets = targets.map_err(|error| Failure::Error(error.to_string()))?;
    if !same_folder(&targets.workspace, workspace.root()) {
        return Err(Failure::Error(format!(
            "this runs for a script job of the workspace {}, and reads no other workspace",
            targets.workspace.display()
        )));
    }
    Ok(Some(targets))
}

/// Ends the options: every argument after it is a value, even one that
/// starts with `-` (a secret called `-ro`, a workspace folder `-lab`).
pub(crate) const END_OF_OPTIONS: &str = "--";

/// `--name=value` as the option and its value; any other argument as
/// itself, with no value.
pub(crate) fn option_and_value(arg: &str) -> (&str, Option<&str>) {
    match arg.split_once('=') {
        Some((option, value)) if option.starts_with("--") => (option, Some(value)),
        _ => (arg, None),
    }
}

/// The value of `option`: `attached` (from `--option=<value>`, any value
/// but an empty one), else the next argument, which must not start with
/// `-` (it would be an option given by mistake).
pub(crate) fn option_value<'a>(
    option: &str,
    attached: Option<&'a str>,
    rest: &mut std::slice::Iter<'a, String>,
) -> Result<&'a str, Failure> {
    if let Some(value) = attached {
        return Some(value)
            .filter(|value| !value.is_empty())
            .ok_or_else(|| Failure::Usage(format!("{option} needs a value")));
    }
    match rest.next() {
        Some(value) if !value.starts_with('-') => Ok(value),
        Some(_) => Err(Failure::Usage(format!(
            "{option} needs a value (one that starts with - is given as {option}=<value>)"
        ))),
        None => Err(Failure::Usage(format!("{option} needs a value"))),
    }
}

pub(crate) fn unknown_option(arg: &str) -> Failure {
    Failure::Usage(format!(
        "unknown option {arg:?} (a value that starts with - goes after {END_OF_OPTIONS})"
    ))
}

pub(crate) fn set_once<T>(slot: &mut Option<T>, option: &str, value: T) -> Result<(), Failure> {
    if slot.replace(value).is_some() {
        return Err(Failure::Usage(format!("{option} given twice")));
    }
    Ok(())
}

/// Takes a command's own options out of `args`, up to the end of the options
/// (`--`), and gives the rest. `take` gets each option, the value attached to
/// it and the arguments after it, and says whether the option is its own.
pub(crate) fn take_options<'a>(
    args: &'a [String],
    mut take: impl FnMut(
        &'a str,
        Option<&'a str>,
        &mut std::slice::Iter<'a, String>,
    ) -> Result<bool, Failure>,
) -> Result<Vec<String>, Failure> {
    let mut rest = Vec::with_capacity(args.len());
    let mut args = args.iter();
    while let Some(arg) = args.next() {
        if arg == END_OF_OPTIONS {
            rest.push(arg.clone());
            rest.extend(args.by_ref().cloned());
            break;
        }
        let (option, attached) = option_and_value(arg);
        if !take(option, attached, &mut args)? {
            rest.push(arg.clone());
        }
    }
    Ok(rest)
}

/// Whether `args`, of a command that takes only `--yes`, has it.
pub(crate) fn confirmed(args: &[String]) -> Result<bool, Failure> {
    match args {
        [] => Ok(false),
        [yes] if yes == "--yes" => Ok(true),
        [yes, extra, ..] if yes == "--yes" => {
            Err(Failure::Usage(format!("unexpected argument {extra:?}")))
        }
        [option, ..] if option.starts_with('-') => Err(unknown_option(option)),
        [extra, ..] => Err(Failure::Usage(format!("unexpected argument {extra:?}"))),
    }
}

/// Says `problem` as a warning on standard error, in one line. It may quote a
/// workspace, a server or a device.
pub(crate) fn warn(problem: impl std::fmt::Display) {
    eprintln!("{NAME}: warning: {}", visible(&problem.to_string()));
}

/// `text` of several lines for a terminal: its line breaks stay, any other
/// control or invisible character is written out as [`visible`] does it.
pub(crate) fn visible_lines(text: &str) -> String {
    let mut shown = String::with_capacity(text.len());
    for c in text.chars() {
        match c {
            '\n' => shown.push(c),
            c => shown.push_str(&visible(c.encode_utf8(&mut [0; 4]))),
        }
    }
    shown
}

/// Writes `value`, called `what`, to stdout as indented JSON.
pub(crate) fn print_pretty(value: &impl Serialize, what: &str) -> Result<(), Failure> {
    let mut json = serde_json::to_string_pretty(value)
        .map_err(|error| Failure::Error(format!("cannot write the {what}: {error}")))?;
    json.push('\n');
    print(&json)
}

/// Writes `text` to stdout. A reader that went away (`| head`) is no error.
pub(crate) fn print(text: &str) -> Result<(), Failure> {
    let mut stdout = io::stdout().lock();
    match stdout
        .write_all(text.as_bytes())
        .and_then(|()| stdout.flush())
    {
        Err(error) if error.kind() != io::ErrorKind::BrokenPipe => Err(Failure::Error(format!(
            "cannot write to the output: {error}"
        ))),
        _ => Ok(()),
    }
}
