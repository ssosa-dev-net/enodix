//! `netbox preview|apply <workspace> --url <address> --token-secret <name>`:
//! the devices of a NetBox (or Nautobot) as host files of a workspace, one
//! way (#145; see `enodix_core::import::netbox`).
//!
//! The API token is a named secret of the workspace, read as `secret` reads
//! it (the running app, else the keychain or the vault); it is never an
//! argument, a variable or a file, and never printed. `preview` writes
//! nothing and prints what `apply` would do; `apply` creates the new hosts
//! and, with `--update`, rewrites the hosts that carry a device's id with the
//! system's values (what the last sync wrote and the system no longer gives
//! is cleared; `--rename` also follows a device's new name). Nothing is ever
//! deleted: hosts whose device is gone are listed as `no_longer_in_netbox`.
//!
//! `preview` prints a `digest` of what it would write; `apply
//! --expect-digest <digest>` writes nothing when the system now answers
//! otherwise (#360), so a scheduled apply writes only what was reviewed.
//!
//! Stdout is one JSON document (`format` 1); a summary and every problem go
//! to stderr.

use std::path::{Path, PathBuf};

use enodix_core::app_state::resolved_path;
use enodix_core::credentials::{LoginPlaces, Secrets};
use enodix_core::import::netbox::{
    visible, Flavor, NetBoxApply, NetBoxFilters, NetBoxPreview, NetBoxQuery, NetBoxSync,
};
use enodix_core::import::{ImportReport, PreviewOutcome};
use enodix_core::job::script::ScriptTargets;
use enodix_core::workspace::Workspace;
use serde::Serialize;

use crate::credentials::open_store;
use crate::{option_and_value, option_value, print, unknown_option, Failure, END_OF_OPTIONS, NAME};

/// The version of the JSON document's format.
const FORMAT: u32 = 1;

#[derive(Clone, Copy, PartialEq, Eq)]
enum Command {
    Preview,
    Apply,
}

struct Options<'a> {
    command: Command,
    workspace: &'a str,
    url: &'a str,
    secret: &'a str,
    flavor: Flavor,
    filters: NetBoxFilters,
    folder: &'a str,
    ca_file: Option<PathBuf>,
    apply: NetBoxApply,
}

pub fn run(args: &[String]) -> Result<(), Failure> {
    let options = parse(args)?;
    // The sync writes the workspace: never on behalf of a script job, whose
    // reach is its own hosts.
    if ScriptTargets::from_environment().is_some() {
        return Err(Failure::Error(
            "netbox cannot run from a script job: it writes hosts into the workspace".into(),
        ));
    }
    let mut workspace = Workspace::open(resolved_path(Path::new(options.workspace)))
        .map_err(|error| Failure::Error(error.to_string()))?;
    if workspace.folder(options.folder).is_none() {
        return Err(Failure::Error(format!(
            "the folder {:?} is not in this workspace",
            options.folder
        )));
    }
    let token = {
        let store = open_store()?;
        let places = LoginPlaces::in_data_folder(&crate::credentials::data_folder()?);
        Secrets::new(store.store(), &workspace)
            .with_places(&places, &workspace)
            .get(options.secret)
            .map_err(|error| Failure::Error(error.to_string()))?
            .ok_or_else(|| {
                Failure::Error(format!(
                    "there is no secret called {} in this workspace: add it in the Credentials view",
                    options.secret
                ))
            })?
    };
    let mut query = NetBoxQuery::new(options.url, options.flavor);
    query.filters = options.filters.clone();
    query.ca_file = options.ca_file.clone();
    let runtime = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .map_err(|error| Failure::Error(format!("cannot start: {error}")))?;
    let devices = runtime
        .block_on(query.fetch(&token))
        .map_err(|error| Failure::Error(error.to_string()))?;
    drop(token);
    let sync = NetBoxSync::from_devices(options.flavor, &devices, options.folder)
        .with_source(query.source());
    let name = options.flavor.name();
    eprintln!("{NAME}: {name} gave {} device(s)", devices.len());

    match options.command {
        Command::Preview => {
            let preview = sync
                .preview(&workspace)
                .map_err(|error| Failure::Error(error.to_string()))?;
            summarise(&preview);
            show(&Previewed {
                format: FORMAT,
                flavor: options.flavor,
                devices: devices.len(),
                preview: &preview,
            })
        }
        Command::Apply => {
            let preview = sync
                .preview(&workspace)
                .map_err(|error| Failure::Error(error.to_string()))?;
            let would_rename = preview.renames_not_followed(&options.apply);
            let gone = preview.no_longer_in_netbox;
            let report = sync
                .apply(&mut workspace, &options.apply)
                .map_err(|error| Failure::Error(error.to_string()))?;
            for entry in &report.failed {
                eprintln!(
                    "{NAME}: warning: {}: {}",
                    visible(&entry.name),
                    visible(entry.reason.as_deref().unwrap_or("failed"))
                );
            }
            if let Some(reason) = &report.reload_error {
                eprintln!(
                    "{NAME}: warning: the hosts were written but not reloaded: {}",
                    visible(reason)
                );
            }
            for host in &gone {
                eprintln!(
                    "{NAME}: {} is no longer in {name} (kept)",
                    visible(host.id.as_str())
                );
            }
            for rename in &would_rename {
                eprintln!(
                    "{NAME}: {} would be renamed {}{}",
                    visible(&rename.from),
                    visible(&rename.to),
                    rename_hint(Some(&options.apply), 1)
                );
            }
            eprintln!(
                "{NAME}: {} created, {} updated, {} skipped, {} failed, {} no longer in {name}{}",
                report.created.len(),
                report.updated.len(),
                report.skipped.len(),
                report.failed.len(),
                gone.len(),
                renames_in_summary(Some(&options.apply), would_rename.len())
            );
            let would_rename: Vec<NotFollowed<'_>> = would_rename
                .iter()
                .map(|rename| NotFollowed {
                    from: &rename.from,
                    to: &rename.to,
                })
                .collect();
            show(&Applied {
                format: FORMAT,
                flavor: options.flavor,
                devices: devices.len(),
                report: &report,
                no_longer_in_netbox: &gone,
                would_rename: &would_rename,
                digest: &preview.digest,
            })
        }
    }
}

#[derive(Serialize)]
struct Previewed<'a> {
    format: u32,
    flavor: Flavor,
    devices: usize,
    preview: &'a NetBoxPreview,
}

#[derive(Serialize)]
struct Applied<'a> {
    format: u32,
    flavor: Flavor,
    devices: usize,
    report: &'a ImportReport,
    no_longer_in_netbox: &'a [enodix_core::import::netbox::MissingHost],
    /// The hosts whose device has another name in the system, which kept
    /// their own because the apply did not follow renames (`--update
    /// --rename` does). A rename a host cannot take is not here: the
    /// preview says why.
    would_rename: &'a [NotFollowed<'a>],
    /// The digest of the plan that was written.
    digest: &'a str,
}

/// A rename an apply did not follow: the host's name and the device's.
/// (Never refused, so without the preview's `refused`.)
#[derive(Serialize)]
struct NotFollowed<'a> {
    from: &'a str,
    to: &'a str,
}

fn show(value: &impl Serialize) -> Result<(), Failure> {
    let mut json = serde_json::to_string_pretty(value)
        .map_err(|error| Failure::Error(format!("cannot write the answer: {error}")))?;
    json.push('\n');
    print(&json)
}

/// What makes an apply follow the `count` renames that `apply` (`None`: a
/// preview) leaves for later, with a space before it; nothing when `apply`
/// follows them already, so no switch already given is suggested.
fn rename_hint(apply: Option<&NetBoxApply>, count: usize) -> &'static str {
    match apply {
        None if count == 1 => " (apply --update --rename follows it)",
        None => " (apply --update --rename follows them)",
        Some(apply) if apply.update && apply.rename => "",
        Some(apply) if apply.update => " (run with --rename)",
        Some(_) => " (run with --update --rename)",
    }
}

/// The end of a summary line for `count` renames not followed: nothing
/// when there are none.
fn renames_in_summary(apply: Option<&NetBoxApply>, count: usize) -> String {
    if count == 0 {
        return String::new();
    }
    format!(", {count} would be renamed{}", rename_hint(apply, count))
}

/// One line of what a preview shows, and every host it cannot write.
fn summarise(preview: &NetBoxPreview) {
    let (mut create, mut exists, mut synced, mut skip, mut fail) = (0, 0, 0, 0, 0);
    let mut renamed = 0;
    for host in &preview.hosts {
        match &host.outcome {
            PreviewOutcome::Create { .. } => create += 1,
            PreviewOutcome::Exists { .. } => {
                exists += 1;
                synced += usize::from(host.synced);
                if let Some(clears) = &host.clears_on_update {
                    let mut what: Vec<String> = Vec::new();
                    what.extend(clears.fields.iter().map(|key| key.replace('_', " ")));
                    what.extend(
                        clears
                            .tags
                            .iter()
                            .map(|tag| format!("tag {}", visible(tag))),
                    );
                    what.extend(
                        clears
                            .custom
                            .iter()
                            .map(|key| format!("custom field {}", visible(key))),
                    );
                    eprintln!(
                        "{NAME}: {}: apply --update would clear {} (the system no longer gives them)",
                        visible(&host.name),
                        what.join(", ")
                    );
                }
                if let Some(rename) = &host.rename {
                    match &rename.refused {
                        None => {
                            renamed += 1;
                            eprintln!(
                                "{NAME}: {} would be renamed {}{}",
                                visible(&rename.from),
                                visible(&rename.to),
                                rename_hint(None, 1)
                            );
                        }
                        Some(reason) => eprintln!(
                            "{NAME}: {} is renamed {} in the system, kept here: {}",
                            visible(&rename.from),
                            visible(&rename.to),
                            visible(reason)
                        ),
                    }
                }
            }
            PreviewOutcome::Skip { reason } => {
                skip += 1;
                eprintln!(
                    "{NAME}: warning: {}: {}",
                    visible(&host.name),
                    visible(reason)
                );
            }
            PreviewOutcome::Fail { reason } => {
                fail += 1;
                eprintln!(
                    "{NAME}: warning: {}: {}",
                    visible(&host.name),
                    visible(reason)
                );
            }
        }
    }
    eprintln!(
        "{NAME}: {create} to create, {exists} existing ({synced} of them from the system: apply --update would rewrite those), {skip} skipped, {fail} failing, {} no longer in the system (never deleted){}",
        preview.no_longer_in_netbox.len(),
        renames_in_summary(None, renamed)
    );
    eprintln!(
        "{NAME}: digest {} (apply --expect-digest writes only this)",
        preview.digest
    );
}

fn parse(args: &[String]) -> Result<Options<'_>, Failure> {
    let mut args = args.iter();
    let command = match args.next().map(String::as_str) {
        Some("preview") => Command::Preview,
        Some("apply") => Command::Apply,
        Some(other) => {
            return Err(Failure::Usage(format!(
                "netbox takes preview or apply, not {other:?}"
            )))
        }
        None => return Err(Failure::Usage("netbox takes preview or apply".into())),
    };
    let mut workspace: Option<&str> = None;
    let mut url: Option<&str> = None;
    let mut secret: Option<&str> = None;
    let mut folder: Option<&str> = None;
    let mut ca_file: Option<&str> = None;
    let mut flavor = Flavor::NetBox;
    let mut update = false;
    let mut rename = false;
    let mut expect_digest: Option<&str> = None;
    let mut filters = NetBoxFilters::default();
    let mut options_ended = false;
    while let Some(arg) = args.next() {
        if options_ended || !arg.starts_with('-') {
            if workspace.replace(arg.as_str()).is_some() {
                return Err(Failure::Usage(format!("unexpected argument {arg:?}")));
            }
            continue;
        }
        if arg == END_OF_OPTIONS {
            options_ended = true;
            continue;
        }
        let (option, attached) = option_and_value(arg);
        let flag = |attached: Option<&str>| match attached {
            None => Ok(()),
            Some(_) => Err(Failure::Usage(format!("{option} takes no value"))),
        };
        let mut value = || option_value(option, attached, &mut args);
        match option {
            "--url" => set_once(&mut url, option, value()?)?,
            "--token-secret" => set_once(&mut secret, option, value()?)?,
            "--folder" => set_once(&mut folder, option, value()?)?,
            "--ca-file" => set_once(&mut ca_file, option, value()?)?,
            "--site" => filters.sites.push(value()?.to_owned()),
            "--role" => filters.roles.push(value()?.to_owned()),
            "--tag" => filters.tags.push(value()?.to_owned()),
            "--status" => filters.statuses.push(value()?.to_owned()),
            "--nautobot" => {
                flag(attached)?;
                flavor = Flavor::Nautobot;
            }
            "--update" => {
                flag(attached)?;
                if command == Command::Preview {
                    return Err(Failure::Usage(
                        "--update belongs to apply: a preview writes nothing".into(),
                    ));
                }
                update = true;
            }
            "--rename" => {
                flag(attached)?;
                if command == Command::Preview {
                    return Err(Failure::Usage(
                        "--rename belongs to apply --update: a preview writes nothing".into(),
                    ));
                }
                rename = true;
            }
            "--expect-digest" => {
                if command == Command::Preview {
                    return Err(Failure::Usage(
                        "--expect-digest belongs to apply: a preview prints the digest".into(),
                    ));
                }
                set_once(&mut expect_digest, option, value()?)?;
            }
            _ => return Err(unknown_option(arg)),
        }
    }
    if rename && !update {
        return Err(Failure::Usage(
            "--rename needs --update: only an update rewrites existing hosts".into(),
        ));
    }
    Ok(Options {
        command,
        workspace: need(workspace, "a workspace folder")?,
        url: need(url, "--url")?,
        secret: need(secret, "--token-secret")?.trim(),
        flavor,
        filters,
        folder: folder.unwrap_or("").trim_matches(['/', '\\']),
        ca_file: ca_file.map(PathBuf::from),
        apply: NetBoxApply {
            update,
            rename,
            expect_digest: expect_digest.map(str::to_string),
        },
    })
}

fn set_once<'a>(slot: &mut Option<&'a str>, option: &str, value: &'a str) -> Result<(), Failure> {
    if slot.replace(value).is_some() {
        return Err(Failure::Usage(format!("{option} given twice")));
    }
    Ok(())
}

fn need<'a>(value: Option<&'a str>, what: &str) -> Result<&'a str, Failure> {
    value.ok_or_else(|| Failure::Usage(format!("{what} is needed")))
}
