//! The workspace's configuration checks ([`crate::checks`]), in
//! [`CHECKS_FILE`] at its root: a mapping of rule names to what each asks.
//!
//! ```yaml
//! NTP servers:
//!   why: Logs are useless when clocks differ     # optional
//!   ios, nxos:                       # platforms, by name or other name
//!     must_have:                     # one line or a list
//!       - ntp server * 10.0.0.1 *    # `*` alone: any words, or none
//!       - ntp server * 10.0.0.2 *
//!     nothing_else: ntp server *     # such a line must be one of the above
//!   junos:
//!     must_have: set system ntp server 10.0.0.1 *
//! BPDU guard on access ports:
//!   folder: Europe/Madrid            # optional: or `filter`, a saved filter
//!   except:                          # optional: hosts it is not for, and why
//!     Europe/Madrid/lab-sw1.yaml: Lab switch, ports change every day
//!   ios:
//!     each: interface *              # each such block by itself
//!     when: switchport mode access   # only those with this line
//!     unless: shutdown               # and not those with this one
//!     must_have: spanning-tree bpduguard enable
//! No web server:
//!   enabled: false                   # optional; rules are on unless turned off
//!   ios:
//!     must_not_have: ip http server
//! ```
//!
//! A rule defined badly is a problem on the file and is left out. One whose
//! folder, filter, platform or host is gone still loads, and says so when it
//! is checked ([`crate::checks::rule_problem`]).

use std::collections::HashSet;

use serde_norway::{Mapping, Value};

use super::{plain, scalar_text, HostId};
use crate::checks::{CheckException, CheckPart, CheckRule, CheckScope};

/// The file at the workspace root holding its configuration checks.
pub const CHECKS_FILE: &str = "_checks.yaml";

const WHY: &str = "why";
const ENABLED: &str = "enabled";
const FOLDER: &str = "folder";
const FILTER: &str = "filter";
const EXCEPT: &str = "except";

const EACH: &str = "each";
const WHEN: &str = "when";
const UNLESS: &str = "unless";
const MUST_HAVE: &str = "must_have";
const MUST_NOT_HAVE: &str = "must_not_have";
const NOTHING_ELSE: &str = "nothing_else";

/// The most characters of one line of a rule: a line of a configuration is
/// matched against each.
const LONGEST_LINE: usize = 1000;

/// The rules of the checks file (`document`), in file order, and a message
/// for each one defined badly (it is left out).
pub(super) fn load(document: &Mapping) -> (Vec<CheckRule>, Vec<String>) {
    let mut rules: Vec<CheckRule> = Vec::new();
    let mut seen = HashSet::new();
    let mut errors = Vec::new();
    for (key, definition) in document {
        let Some(name) = scalar_text(key) else {
            errors.push("check names must be text".into());
            continue;
        };
        let name = name.trim();
        match parse(name, definition).and_then(|rule| clean(&rule)) {
            Ok(rule) if !seen.insert(crate::names::trimmed_key(&rule.name)) => {
                errors.push(format!("check `{name}` is defined twice"));
            }
            Ok(rule) => rules.push(rule),
            Err(message) => errors.push(format!("check `{name}`: {message}")),
        }
    }
    (rules, errors)
}

fn parse(name: &str, definition: &Value) -> Result<CheckRule, String> {
    let Value::Mapping(fields) = definition else {
        return Err("expected a platform and the lines it must have".into());
    };
    let mut rule = CheckRule {
        name: name.to_string(),
        enabled: true,
        ..CheckRule::default()
    };
    if fields.contains_key(FOLDER) && fields.contains_key(FILTER) {
        return Err(format!("give `{FOLDER}` or `{FILTER}`, not both"));
    }
    for (key, value) in fields {
        let key = scalar_text(key).ok_or("keys must be text")?;
        match key.as_str() {
            WHY if value.is_null() => {}
            WHY => rule.why = text(WHY, value)?,
            ENABLED if value.is_null() => {}
            ENABLED => {
                rule.enabled = plain(value)
                    .as_bool()
                    .ok_or_else(|| format!("`{ENABLED}` must be true or false"))?
            }
            // `folder:` alone is the root, as for a saved job.
            FOLDER if value.is_null() => {}
            FOLDER => {
                rule.scope = CheckScope::Folder {
                    path: text(FOLDER, value)?,
                }
            }
            FILTER => {
                rule.scope = CheckScope::Filter {
                    name: text(FILTER, value)?,
                }
            }
            EXCEPT => rule.exceptions = exceptions(value)?,
            platforms => {
                let part = part(platforms, value).map_err(|why| format!("`{platforms}`: {why}"))?;
                rule.parts.push(part);
            }
        }
    }
    Ok(rule)
}

fn text(key: &str, value: &Value) -> Result<String, String> {
    scalar_text(value).ok_or_else(|| format!("`{key}` must be text"))
}

fn exceptions(value: &Value) -> Result<Vec<CheckException>, String> {
    let wrong = || format!("`{EXCEPT}` must give a reason for each host, as in `r1.yaml: Lab`");
    match value {
        Value::Null => Ok(Vec::new()),
        Value::Mapping(hosts) => hosts
            .iter()
            .map(|(host, reason)| {
                let (host, reason) = (scalar_text(host), scalar_text(reason));
                Ok(CheckException {
                    host: HostId::new(host.ok_or_else(wrong)?),
                    reason: reason.ok_or_else(wrong)?,
                })
            })
            .collect(),
        _ => Err(wrong()),
    }
}

fn part(platforms: &str, value: &Value) -> Result<CheckPart, String> {
    let Value::Mapping(fields) = value else {
        return Err(format!(
            "expected `{MUST_HAVE}` or `{MUST_NOT_HAVE}` with the lines"
        ));
    };
    let mut part = CheckPart {
        platforms: platforms.split(',').map(str::to_string).collect(),
        ..CheckPart::default()
    };
    for (key, value) in fields {
        let key = scalar_text(key).ok_or("keys must be text")?;
        let lines = match key.as_str() {
            EACH if value.is_null() => continue,
            EACH => {
                part.each = Some(text(EACH, value)?);
                continue;
            }
            WHEN => &mut part.when,
            UNLESS => &mut part.unless,
            MUST_HAVE => &mut part.must_have,
            MUST_NOT_HAVE => &mut part.must_not_have,
            NOTHING_ELSE => &mut part.nothing_else,
            other => return Err(format!("unknown key `{other}`")),
        };
        let wrong = || format!("`{key}` must be a line or a list of lines");
        *lines = match value {
            Value::Null => Vec::new(),
            Value::Sequence(items) => items
                .iter()
                .map(|item| scalar_text(item).ok_or_else(wrong))
                .collect::<Result<_, _>>()?,
            value => vec![scalar_text(value).ok_or_else(wrong)?],
        };
    }
    Ok(part)
}

/// `rule` as it is kept: every text without the blanks around it, no empty
/// line; or why it cannot be saved.
pub(crate) fn clean(rule: &CheckRule) -> Result<CheckRule, String> {
    let name = rule.name.trim();
    if name.is_empty() {
        return Err("it has no name".into());
    }
    one_line(&rule.name)?;
    let scope = match &rule.scope {
        CheckScope::Folder { path } => CheckScope::Folder {
            path: path.trim().replace('\\', "/").trim_matches('/').to_string(),
        },
        CheckScope::Filter { name } if name.trim().is_empty() => {
            return Err(format!("`{FILTER}` is empty"))
        }
        CheckScope::Filter { name } => CheckScope::Filter {
            name: name.trim().to_string(),
        },
    };
    let mut platforms = HashSet::new();
    let mut parts = Vec::new();
    for part in &rule.parts {
        let part = clean_part(part)?;
        for platform in &part.platforms {
            if !platforms.insert(crate::names::trimmed_key(platform)) {
                return Err(format!("`{platform}` is there twice"));
            }
        }
        parts.push(part);
    }
    if parts.is_empty() {
        return Err("it says nothing for any platform".into());
    }
    let mut hosts = HashSet::new();
    let mut exceptions = Vec::new();
    for exception in &rule.exceptions {
        let host = exception.host.as_str().trim().replace('\\', "/");
        let reason = exception.reason.trim();
        if host.is_empty() {
            return Err("an exception names no host".into());
        }
        if reason.is_empty() {
            return Err(format!("the exception of {host} has no reason"));
        }
        one_line(&host)?;
        if !hosts.insert(crate::names::trimmed_key(&host)) {
            return Err(format!("{host} is an exception twice"));
        }
        exceptions.push(CheckException {
            host: HostId::new(host),
            reason: reason.to_string(),
        });
    }
    Ok(CheckRule {
        name: name.to_string(),
        why: rule.why.trim().to_string(),
        enabled: rule.enabled,
        scope,
        parts,
        exceptions,
    })
}

fn clean_part(part: &CheckPart) -> Result<CheckPart, String> {
    let platforms: Vec<String> = part
        .platforms
        .iter()
        .map(|name| name.trim().to_string())
        .filter(|name| !name.is_empty())
        .collect();
    let Some(first) = platforms.first() else {
        return Err("a part names no platform".into());
    };
    for name in &platforms {
        // In the file these keys mean something else.
        let taken = [WHY, ENABLED, FOLDER, FILTER, EXCEPT].contains(&name.as_str());
        if (taken && platforms.len() == 1) || name.contains(',') {
            return Err(format!("`{name}` cannot be the name of a platform here"));
        }
        one_line(name)?;
    }
    let lines = |lines: &[String]| -> Result<Vec<String>, String> {
        lines
            .iter()
            .map(|line| line.trim())
            .filter(|line| !line.is_empty())
            .map(|line| one_line(line).map(|()| line.to_string()))
            .collect()
    };
    let cleaned = CheckPart {
        each: match part.each.as_deref().map(str::trim) {
            None | Some("") => None,
            Some(each) => Some(one_line(each).map(|()| each.to_string())?),
        },
        when: lines(&part.when)?,
        unless: lines(&part.unless)?,
        must_have: lines(&part.must_have)?,
        must_not_have: lines(&part.must_not_have)?,
        nothing_else: lines(&part.nothing_else)?,
        platforms: platforms.clone(),
    };
    if cleaned.must_have.is_empty() && !cleaned.nothing_else.is_empty() {
        return Err(format!(
            "`{first}`: `{NOTHING_ELSE}` needs `{MUST_HAVE}`, the lines that may be there"
        ));
    }
    if cleaned.must_have.is_empty() && cleaned.must_not_have.is_empty() {
        return Err(format!(
            "`{first}`: give the lines it `{MUST_HAVE}` or `{MUST_NOT_HAVE}`"
        ));
    }
    Ok(cleaned)
}

/// Refuses a text no line of a configuration can match.
fn one_line(text: &str) -> Result<(), String> {
    if text.trim().contains(['\n', '\r']) {
        return Err(format!(
            "give one line at a time, not {:?}",
            text.lines().next().unwrap_or_default()
        ));
    }
    if text.chars().count() > LONGEST_LINE {
        return Err(format!("a line is longer than {LONGEST_LINE} characters"));
    }
    Ok(())
}

fn to_value(rule: &CheckRule) -> Value {
    let mut definition = Mapping::new();
    if !rule.why.is_empty() {
        definition.insert(WHY.into(), Value::from(rule.why.as_str()));
    }
    if !rule.enabled {
        definition.insert(ENABLED.into(), false.into());
    }
    match &rule.scope {
        CheckScope::Folder { path } if path.is_empty() => {}
        CheckScope::Folder { path } => {
            definition.insert(FOLDER.into(), Value::from(path.as_str()));
        }
        CheckScope::Filter { name } => {
            definition.insert(FILTER.into(), Value::from(name.as_str()));
        }
    }
    if !rule.exceptions.is_empty() {
        let hosts = rule.exceptions.iter();
        let hosts: Mapping = hosts
            .map(|exception| {
                let host = Value::from(exception.host.as_str());
                (host, Value::from(exception.reason.as_str()))
            })
            .collect();
        definition.insert(EXCEPT.into(), Value::Mapping(hosts));
    }
    for part in &rule.parts {
        let mut fields = Mapping::new();
        if let Some(each) = &part.each {
            fields.insert(EACH.into(), Value::from(each.as_str()));
        }
        for (key, lines) in [
            (WHEN, &part.when),
            (UNLESS, &part.unless),
            (MUST_HAVE, &part.must_have),
            (MUST_NOT_HAVE, &part.must_not_have),
            (NOTHING_ELSE, &part.nothing_else),
        ] {
            match lines.as_slice() {
                [] => {}
                [line] => {
                    fields.insert(key.into(), Value::from(line.as_str()));
                }
                lines => {
                    let lines = lines
                        .iter()
                        .map(|line| Value::from(line.as_str()))
                        .collect();
                    fields.insert(key.into(), Value::Sequence(lines));
                }
            }
        }
        definition.insert(part.platforms.join(", ").into(), Value::Mapping(fields));
    }
    Value::Mapping(definition)
}

/// Writes `rule` into the checks file's `document`: in place of the entry
/// called `previous`, else after the others. Refused (with the name) when
/// another entry has its name.
pub(super) fn write(
    document: &mut Mapping,
    previous: Option<&str>,
    rule: &CheckRule,
) -> Result<(), String> {
    // An entry of that name that is not the one replaced (one defined badly,
    // so not loaded) is never written over.
    let taken = document.keys().any(|key| {
        same_key(key, &rule.name) && previous.is_none_or(|previous| !same_key(key, previous))
    });
    if taken {
        return Err(rule.name.clone());
    }
    let name = Value::from(rule.name.as_str());
    let definition = to_value(rule);
    let Some(previous) =
        previous.filter(|previous| document.keys().any(|key| same_key(key, previous)))
    else {
        document.insert(name, definition);
        return Ok(());
    };
    *document = std::mem::take(document)
        .into_iter()
        .map(|(key, value)| {
            if same_key(&key, previous) {
                (name.clone(), definition.clone())
            } else {
                (key, value)
            }
        })
        .collect();
    Ok(())
}

/// The rule called `name` in the checks file's `document`, as [`load`] lists
/// it; `Err` if its entry cannot be read as one.
pub(super) fn find(document: &Mapping, name: &str) -> Result<Option<CheckRule>, ()> {
    let rule = load(document)
        .0
        .into_iter()
        .find(|rule| same(&rule.name, name));
    match rule {
        None if document.keys().any(|key| same_key(key, name)) => Err(()),
        found => Ok(found),
    }
}

/// Removes the entry called `name` (ignoring case); false if there is none.
pub(super) fn remove(document: &mut Mapping, name: &str) -> bool {
    let key = document.keys().find(|key| same_key(key, name)).cloned();
    key.is_some_and(|key| document.shift_remove(&key).is_some())
}

/// Points the rules of the checks file's `document` at the new path of what
/// moved: the hosts they make an exception of, and their folder. `host` and
/// `folder` give it, if the value moved. Returns whether anything changed.
pub(super) fn retarget(
    document: &mut Mapping,
    host: impl Fn(&str) -> Option<String>,
    folder: impl Fn(&str) -> Option<String>,
) -> bool {
    let mut changed = false;
    for (_, rule) in document.iter_mut() {
        let Value::Mapping(rule) = rule else {
            continue;
        };
        if let Some(to) = rule
            .get(FOLDER)
            .and_then(scalar_text)
            .and_then(|path| folder(&path))
        {
            rule.insert(FOLDER.into(), to.into());
            changed = true;
        }
        let Some(Value::Mapping(hosts)) = rule.get_mut(EXCEPT) else {
            continue;
        };
        let moved = |key: &Value| scalar_text(key).and_then(|key| host(&key));
        if hosts.keys().any(|key| moved(key).is_some()) {
            *hosts = std::mem::take(hosts)
                .into_iter()
                .map(|(key, reason)| (moved(&key).map_or(key, Value::from), reason))
                .collect();
            changed = true;
        }
    }
    changed
}

fn same_key(key: &Value, name: &str) -> bool {
    scalar_text(key).is_some_and(|key| same(&key, name))
}

/// Rule names are the same ignoring case and surrounding blanks.
pub(super) fn same(a: &str, b: &str) -> bool {
    crate::names::same_trimmed_name(a, b)
}
