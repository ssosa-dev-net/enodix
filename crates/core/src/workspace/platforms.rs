//! The workspace's platform definitions, in [`PLATFORMS_FILE`] at its root:
//! a mapping of definition names to their values.
//!
//! ```yaml
//! mikrotik:
//!   prompt: '\[\S+@\S+\] >'       # required: a regular expression
//!   other_names: [routeros]       # optional: a name or a list of names
//!   disable_paging: ...           # optional commands and patterns:
//!   privilege_command: enable     #   disable_paging, privilege_command,
//!   privilege_prompt: 'Password:' #   privilege_prompt, show_config,
//!   show_config: /export          #   ignored_lines, file_folder,
//!                                 #   error_patterns, pager_pattern,
//!                                 #   quiet_timeout, command_timeout,
//!                                 #   checksum_command,
//!                                 #   checksum_algorithm,
//!                                 #   username_prompt, password_prompt,
//!                                 #   logout_command,
//!                                 #   free_space_command, secret_patterns,
//!                                 #   config_end, config_min_lines
//!   file_folder: 'flash:'         # where files belong on the device
//!   error_patterns: '^% '         # lines that mean a command was refused
//!   pager_pattern: '--More--'     # a pager waiting for a key (answered)
//!   quiet_timeout: 120            # seconds quiet before a host fails
//!   command_timeout: 3600         # seconds one command may take
//!   checksum_command: 'md5sum {path}' # prints a file's checksum (#166)
//!   checksum_algorithm: md5       # md5 (default) or sha256
//!   guarded_commands: 'sys[tem] reset' # adds to what the guard asks (#120)
//!   username_prompt: 'Username:'  # telnet/serial login questions (#131)
//!   password_prompt: 'Password:'  #   answered from the credential profile
//!   logout_command: quit          # sent at the end of a job on a serial console (#134)
//!   free_space_command: 'dir {folder}' # says how much is free there (#686)
//!   secret_patterns: 'psk (\S+)'  # more secrets to mask (#346; group 1, or the match)
//!   config_end: '^end$'           # the last line of a whole configuration (#512)
//!   config_min_lines: 6           # the least lines a configuration has (#512)
//! eos:                            # a built-in name: changes only the keys
//!   disable_paging: terminal pager 0  # given ('' clears a built-in value)
//! ```
//!
//! `guarded_commands` only adds (a list, or text with one command per line
//! or separated by commas): the commands the app guards on a built-in
//! platform are not part of the definition, so `''` clears only what the
//! workspace added (`crate::guard`).
//!
//! The built-in definitions come first, then the workspace's own in file
//! order. A definition defined badly is a problem on the file and is left
//! out. A definition with a pattern that cannot be used is a problem too,
//! but stays listed (with why), so it can be fixed in the app; it is not
//! used.

use std::collections::hash_map::Entry;
use std::collections::{HashMap, HashSet};

use serde_norway::{Mapping, Value};

use super::{plain, scalar_text};
use crate::names::trimmed_key;
use crate::platform::{
    built_in_platform, built_in_platforms, same, BuiltInPlatform, ListedPlatform,
    PlatformDefinition, PlatformSource, CHECKSUM_ALGORITHM, CHECKSUM_COMMAND, COMMAND_TIMEOUT,
    CONFIG_END, CONFIG_MIN_LINES, DISABLE_PAGING, ERROR_PATTERNS, FILE_FOLDER, FREE_SPACE_COMMAND,
    GUARDED_COMMANDS, IGNORED_LINES, LOGOUT_COMMAND, OTHER_NAMES, PAGER_PATTERN,
    PASSWORD_PROMPT_KEY, PRIVILEGE_COMMAND, PRIVILEGE_PROMPT, PROMPT, QUIET_TIMEOUT,
    SECRET_PATTERNS, SHOW_CONFIG, USERNAME_PROMPT,
};

/// The file at the workspace root holding its platform definitions.
pub const PLATFORMS_FILE: &str = "_platforms.yaml";

/// The optional text values, in file order after the prompt.
const OPTIONAL: [&str; 20] = [
    DISABLE_PAGING,
    PRIVILEGE_COMMAND,
    PRIVILEGE_PROMPT,
    SHOW_CONFIG,
    IGNORED_LINES,
    FILE_FOLDER,
    ERROR_PATTERNS,
    PAGER_PATTERN,
    QUIET_TIMEOUT,
    COMMAND_TIMEOUT,
    CHECKSUM_COMMAND,
    CHECKSUM_ALGORITHM,
    GUARDED_COMMANDS,
    USERNAME_PROMPT,
    PASSWORD_PROMPT_KEY,
    LOGOUT_COMMAND,
    FREE_SPACE_COMMAND,
    SECRET_PATTERNS,
    CONFIG_END,
    CONFIG_MIN_LINES,
];

/// The definitions of the platforms file (`document`) and the built-in
/// ones, in order, and a message for each problem in it (file order).
pub(super) fn load(document: &Mapping) -> (Vec<ListedPlatform>, Vec<String>) {
    let mut listed = built_in_platforms();
    // Where the definition of each name is in the list.
    let mut named: HashMap<String, usize> = listed
        .iter()
        .enumerate()
        .map(|(at, listed)| (trimmed_key(&listed.definition.name), at))
        .collect();
    let mut errors = Vec::new();
    for (key, values) in document {
        let Some(name) = scalar_text(key).map(|name| name.trim().to_string()) else {
            errors.push("platform names must be text".into());
            continue;
        };
        if name.is_empty() {
            errors.push("a platform has an empty name".into());
            continue;
        }
        let original = built_in_platform(&name);
        let parsed = match original {
            Some(original) => changed(original, values),
            None => own(&name, values),
        };
        let definition = match parsed {
            Ok(definition) => definition,
            Err(message) => {
                errors.push(format!("platform `{name}`: {message}"));
                continue;
            }
        };
        let error = definition.check().err();
        if let Some(error) = &error {
            errors.push(format!("platform `{name}`: {error}"));
        }
        let entry = ListedPlatform {
            definition,
            source: if original.is_some() {
                PlatformSource::Changed
            } else {
                PlatformSource::Workspace
            },
            error,
            unverified: original.is_some_and(|original| original.unverified),
        };
        match named.entry(trimmed_key(&name)) {
            Entry::Occupied(at) if listed[*at.get()].source == PlatformSource::BuiltIn => {
                listed[*at.get()] = entry;
            }
            Entry::Occupied(_) => errors.push(format!("platform `{name}` is defined twice")),
            Entry::Vacant(at) => {
                at.insert(listed.len());
                listed.push(entry);
            }
        }
    }
    // Other names that find another definition (save refuses them): the one
    // of that name, or an earlier one that has it as an other name too.
    let mut answers: HashMap<String, usize> = HashMap::new();
    for (at, entry) in listed.iter().enumerate() {
        for other in &entry.definition.other_names {
            let key = trimmed_key(other);
            let called = named.get(&key).copied().filter(|&found| found != at);
            let first = *answers.entry(key).or_insert(at);
            let answering = (first < at).then_some(first);
            if let Some(taken) = called.into_iter().chain(answering).min() {
                errors.push(format!(
                    "platform `{}`: the other name `{other}` finds platform `{}`",
                    entry.definition.name, listed[taken].definition.name
                ));
            }
        }
    }
    (listed, errors)
}

/// The keys of a definition, refusing a non-mapping and unknown keys.
fn fields(values: &Value) -> Result<&Mapping, String> {
    let Value::Mapping(fields) = values else {
        return Err(format!("expected a mapping with at least `{PROMPT}`"));
    };
    for key in fields.keys() {
        match scalar_text(key).as_deref() {
            Some(key) if key == OTHER_NAMES || key == PROMPT || OPTIONAL.contains(&key) => {}
            Some(other) => return Err(format!("unknown key `{other}`")),
            None => return Err("keys must be text".into()),
        }
    }
    Ok(fields)
}

/// A text value (`None` for null); a blank one is `Some("")`.
fn text(fields: &Mapping, key: &str) -> Result<Option<String>, String> {
    let value = fields.get(key);
    match value.map(plain) {
        None | Some(Value::Null) => Ok(None),
        Some(Value::String(text)) => Ok(Some(text.clone())),
        Some(Value::Number(_)) => Ok(value.and_then(scalar_text)),
        // Guarded commands may be a list (#120): kept one per line.
        Some(Value::Sequence(items)) if key == GUARDED_COMMANDS => items
            .iter()
            .map(|item| scalar_text(item).ok_or(()))
            .collect::<Result<Vec<_>, _>>()
            .map(|commands| Some(commands.join("\n")))
            .map_err(|()| format!("`{key}` must be text or a list of commands")),
        Some(_) => Err(format!("`{key}` must be text")),
    }
}

/// The other names (`None` when not given): a name or a list of names.
fn other_names(fields: &Mapping) -> Result<Option<Vec<String>>, String> {
    let names = match fields.get(OTHER_NAMES) {
        None | Some(Value::Null) => return Ok(None),
        Some(Value::Sequence(items)) => items
            .iter()
            .map(|item| scalar_text(item).ok_or(()))
            .collect::<Result<Vec<_>, _>>()
            .map_err(|()| format!("`{OTHER_NAMES}` must be a name or a list of names"))?,
        Some(value) => vec![scalar_text(value)
            .ok_or_else(|| format!("`{OTHER_NAMES}` must be a name or a list of names"))?],
    };
    Ok(Some(clean_names(&names)))
}

/// Names trimmed, blank ones dropped, each once (ignoring case).
fn clean_names(names: &[String]) -> Vec<String> {
    let mut seen = HashSet::new();
    names
        .iter()
        .map(|name| name.trim())
        .filter(|name| !name.is_empty() && seen.insert(trimmed_key(name)))
        .map(str::to_string)
        .collect()
}

/// A blank value is none.
fn optional(value: Option<String>) -> Option<String> {
    value.filter(|text| !text.trim().is_empty())
}

/// Optional value `key` as kept: none when blank; the file folder, a
/// path, without surrounding blanks (never meant), whoever wrote it.
fn optional_value(key: &str, value: Option<String>) -> Option<String> {
    // An empty logout (or free space) command clears the built-in default
    // supplied in code (#134, #686): kept, as nothing else would say so.
    if key == LOGOUT_COMMAND || key == FREE_SPACE_COMMAND {
        return value.map(|text| {
            if text.trim().is_empty() {
                String::new()
            } else {
                text
            }
        });
    }
    let value = optional(value)?;
    Some(if key == FILE_FOLDER {
        value.trim().to_string()
    } else {
        value
    })
}

/// The optional values of `definition`, in [`OPTIONAL`] order.
fn optional_values(definition: &mut PlatformDefinition) -> [&mut Option<String>; 20] {
    [
        &mut definition.disable_paging,
        &mut definition.privilege_command,
        &mut definition.privilege_prompt,
        &mut definition.show_config,
        &mut definition.ignored_lines,
        &mut definition.file_folder,
        &mut definition.error_patterns,
        &mut definition.pager_pattern,
        &mut definition.quiet_timeout,
        &mut definition.command_timeout,
        &mut definition.checksum_command,
        &mut definition.checksum_algorithm,
        &mut definition.guarded_commands,
        &mut definition.username_prompt,
        &mut definition.password_prompt,
        &mut definition.logout_command,
        &mut definition.free_space_command,
        &mut definition.secret_patterns,
        &mut definition.config_end,
        &mut definition.config_min_lines,
    ]
}

/// A workspace definition: the prompt required.
fn own(name: &str, values: &Value) -> Result<PlatformDefinition, String> {
    let fields = fields(values)?;
    let prompt = optional(text(fields, PROMPT)?).ok_or_else(|| format!("missing `{PROMPT}`"))?;
    let mut definition = PlatformDefinition {
        name: name.to_string(),
        other_names: other_names(fields)?.unwrap_or_default(),
        prompt,
        disable_paging: None,
        privilege_command: None,
        privilege_prompt: None,
        show_config: None,
        ignored_lines: None,
        file_folder: None,
        error_patterns: None,
        pager_pattern: None,
        quiet_timeout: None,
        command_timeout: None,
        checksum_command: None,
        checksum_algorithm: None,
        guarded_commands: None,
        username_prompt: None,
        password_prompt: None,
        logout_command: None,
        free_space_command: None,
        secret_patterns: None,
        config_end: None,
        config_min_lines: None,
    };
    for (key, value) in OPTIONAL.into_iter().zip(optional_values(&mut definition)) {
        *value = optional_value(key, text(fields, key)?);
    }
    Ok(definition)
}

/// A built-in definition with what the file changes.
fn changed(original: &BuiltInPlatform, values: &Value) -> Result<PlatformDefinition, String> {
    let mut definition = original.definition();
    if values.is_null() {
        return Ok(definition);
    }
    let fields = fields(values)?;
    if let Some(names) = other_names(fields)? {
        definition.other_names = names;
    }
    if let Some(prompt) = text(fields, PROMPT)? {
        if prompt.trim().is_empty() {
            return Err(format!("`{PROMPT}` cannot be cleared"));
        }
        definition.prompt = prompt;
    }
    for (key, value) in OPTIONAL.into_iter().zip(optional_values(&mut definition)) {
        if let Some(given) = text(fields, key)? {
            *value = optional_value(key, Some(given));
        }
    }
    Ok(definition)
}

/// `definition` with its name and other names trimmed and blank values
/// dropped, if it can be saved; else why not.
pub(super) fn clean(definition: &PlatformDefinition) -> Result<PlatformDefinition, String> {
    let name = definition.name.trim();
    if name.is_empty() {
        return Err("the platform has no name".into());
    }
    let mut clean = PlatformDefinition {
        name: built_in_platform(name)
            .map_or(name, |built| built.name)
            .to_string(),
        other_names: clean_names(&definition.other_names)
            .into_iter()
            .filter(|other| !same(other, name))
            .collect(),
        ..definition.clone()
    };
    for (key, value) in OPTIONAL.into_iter().zip(optional_values(&mut clean)) {
        *value = optional_value(key, value.take());
    }
    if clean.prompt.trim().is_empty() {
        return Err(format!("the platform {name} needs a prompt pattern"));
    }
    clean
        .check()
        .map_err(|error| format!("the platform {name} cannot be saved: {error}"))?;
    Ok(clean)
}

/// What [`write`] over `previous` with a definition called `name` takes the
/// place of in `document`: every entry of either name, each as a workspace
/// holding only it would list it, `None` for one that cannot be read as a
/// definition.
pub(super) fn replaced(
    document: &Mapping,
    previous: &str,
    name: &str,
) -> Vec<Option<ListedPlatform>> {
    document
        .iter()
        .filter(|(key, _)| same_key(key, previous) || same_key(key, name))
        .map(|(key, values)| {
            let mut alone = Mapping::new();
            alone.insert(key.clone(), values.clone());
            load(&alone)
                .0
                .into_iter()
                .find(|listed| listed.source != PlatformSource::BuiltIn)
        })
        .collect()
}

/// Writes `definition` into the platforms file's `document`: in place of
/// the entry called `previous` (or `definition`'s own name), else after the
/// others. A built-in definition gets only what differs from the built-in
/// one (a cleared value as `''`), and no entry when nothing does.
pub(super) fn write(document: &mut Mapping, previous: &str, definition: &PlatformDefinition) {
    let mut values = Mapping::new();
    let mut definition = definition.clone();
    let name = definition.name.clone();
    match built_in_platform(&name) {
        Some(original) => {
            let mut original = original.definition();
            if definition.other_names != original.other_names {
                values.insert(OTHER_NAMES.into(), names_value(&definition.other_names));
            }
            if definition.prompt != original.prompt {
                values.insert(PROMPT.into(), definition.prompt.as_str().into());
            }
            for ((key, value), built) in OPTIONAL
                .into_iter()
                .zip(optional_values(&mut definition))
                .zip(optional_values(&mut original))
            {
                if value != built {
                    values.insert(key.into(), value.as_deref().unwrap_or("").into());
                }
            }
            if values.is_empty() {
                remove(document, previous);
                return;
            }
        }
        None => {
            if !definition.other_names.is_empty() {
                values.insert(OTHER_NAMES.into(), names_value(&definition.other_names));
            }
            values.insert(PROMPT.into(), definition.prompt.as_str().into());
            for (key, value) in OPTIONAL.into_iter().zip(optional_values(&mut definition)) {
                if let Some(value) = value {
                    values.insert(key.into(), value.as_str().into());
                }
            }
        }
    }
    let key = Value::from(name.as_str());
    let values = Value::Mapping(values);
    if !document.keys().any(|key| same_key(key, previous)) {
        document.insert(key, values);
        return;
    }
    *document = std::mem::take(document)
        .into_iter()
        .map(|(old, old_values)| {
            if same_key(&old, previous) {
                (key.clone(), values.clone())
            } else {
                (old, old_values)
            }
        })
        .collect();
}

fn names_value(names: &[String]) -> Value {
    Value::Sequence(names.iter().map(|name| name.as_str().into()).collect())
}

/// The definition called `name` among `listed`, what [`load`] lists of
/// `document`; `Err` if the file has an entry for it that cannot be read as
/// one.
pub(super) fn find<'a>(
    document: &Mapping,
    listed: &'a [ListedPlatform],
    name: &str,
) -> Result<Option<&'a ListedPlatform>, ()> {
    let found = listed
        .iter()
        .find(|listed| listed.definition.is_named(name));
    let read = found.is_some_and(|found| found.source != PlatformSource::BuiltIn);
    if !read && has(document, name) {
        return Err(());
    }
    Ok(found)
}

/// Whether `document` has an entry called `name`, readable or not.
pub(super) fn has(document: &Mapping, name: &str) -> bool {
    document.keys().any(|key| same_key(key, name))
}

/// Removes the entry called `name` (ignoring case); false if there is none.
pub(super) fn remove(document: &mut Mapping, name: &str) -> bool {
    let key = document.keys().find(|key| same_key(key, name)).cloned();
    key.is_some_and(|key| document.shift_remove(&key).is_some())
}

fn same_key(key: &Value, name: &str) -> bool {
    scalar_text(key).is_some_and(|key| same(&key, name))
}
