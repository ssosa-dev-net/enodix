//! Saved filters: named views of the inventory, kept in [`FILTERS_FILE`] at
//! the workspace root as a mapping of filter names to their conditions:
//!
//! ```yaml
//! Arista in Madrid:
//!   vendor: arista      # a built-in field, matched whole, ignoring case
//!   site: Madrid
//! Circuits:
//!   custom:             # custom fields by key
//!     circuit: CID-*    # `*` stands for any text
//! Spanish switches:
//!   tags: [spain]       # one tag or a list; inherited tags count
//!   name: "*-sw*"
//! Core:
//!   text: core north    # free text, searched as the palette does
//! ```
//!
//! A condition can also be written as a mapping, to say more than "equals":
//!
//! ```yaml
//! Not Cisco, in Madrid or Bilbao:
//!   vendor: {value: cisco, not: true}    # no value of the field matches
//!   site: [Madrid, Bilbao]               # a list: either (not for `tags`)
//! Lab:
//!   address: {value: 10.20.0.0/16, match: cidr}      # or `range` (a-b)
//!   name: {any: ["^lab-[0-9]+$", "^dev-"], match: regex}
//! ```
//!
//! `value` is one text, `any` a list of alternatives (either may be given);
//! `not` negates the whole condition; `match` is `glob` (the default),
//! `regex` (found anywhere in the value, ignoring case), `cidr` or `range`
//! (both only for `address`, IPv4 and IPv6).
//!
//! A host is in a filter's view when it meets every condition. A filter
//! defined badly is a problem on the file and is left out.

use std::collections::HashSet;

use serde::{Deserialize, Serialize};
use serde_norway::{Mapping, Value};

use super::patterns;
use super::{
    scalar_text, ADDRESS, BUILDING, CUSTOM, DESCRIPTION, MODEL, NAME, PLATFORM, RACK, RACK_UNIT,
    ROLE, ROOM, SERIAL_NUMBER, SITE, TAGS, VENDOR,
};
use crate::names;

/// The file at the workspace root holding the saved filters.
pub const FILTERS_FILE: &str = "_filters.yaml";

/// The condition field of a tag (`tags` in the file).
pub(super) const TAG: &str = "tag";
/// The condition field of free text, searched as the palette does.
pub(super) const TEXT: &str = "text";
/// Condition fields of custom fields are `custom.<key>`.
pub(super) const CUSTOM_PREFIX: &str = "custom.";

/// The built-in host fields a condition can test, as named in files.
const FIELDS: [&str; 13] = [
    NAME,
    ADDRESS,
    VENDOR,
    PLATFORM,
    MODEL,
    SERIAL_NUMBER,
    SITE,
    BUILDING,
    ROOM,
    RACK,
    RACK_UNIT,
    ROLE,
    DESCRIPTION,
];

/// A named view of the inventory: the hosts meeting every condition.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SavedFilter {
    pub name: String,
    pub conditions: Vec<Condition>,
}

/// How a condition's values are compared with a field's.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum MatchKind {
    /// The whole value, ignoring case, `*` standing for any text.
    #[default]
    Glob,
    /// A regular expression found anywhere in the value, ignoring case.
    Regex,
    /// An address within a prefix such as `10.20.0.0/16` or `2001:db8::/32`
    /// (`address` only).
    Cidr,
    /// An address from one to another, such as `10.0.0.10-10.0.0.50`
    /// (`address` only).
    Range,
}

impl MatchKind {
    fn is_default(&self) -> bool {
        *self == Self::Glob
    }

    fn name(self) -> &'static str {
        match self {
            Self::Glob => "glob",
            Self::Regex => "regex",
            Self::Cidr => "cidr",
            Self::Range => "range",
        }
    }
}

/// One condition of a filter.
///
/// `field` is a built-in host field (`name`, `address`, `vendor`, ...,
/// `role`, matched by role id or name), `tag`, `custom.<key>`, or `text`.
/// `value`, or any of `alternatives`, matches the field's value as `kind`
/// says (by default the whole value ignoring case, `*` standing for any
/// text); for `text` each is words that must each be part of some field.
/// With `negate` the condition holds when no value of the field matches
/// (so also for a host without the field).
#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub struct Condition {
    pub field: String,
    pub value: String,
    /// Other values, any of which does as well as `value`.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub alternatives: Vec<String>,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub negate: bool,
    #[serde(default, skip_serializing_if = "MatchKind::is_default")]
    pub kind: MatchKind,
}

impl Condition {
    pub fn new(field: impl Into<String>, value: impl Into<String>) -> Self {
        Self {
            field: field.into(),
            value: value.into(),
            alternatives: Vec::new(),
            negate: false,
            kind: MatchKind::Glob,
        }
    }

    /// This condition holding for none of its values.
    pub fn negated(mut self) -> Self {
        self.negate = true;
        self
    }

    /// This condition also holding for `value`.
    pub fn or(mut self, value: impl Into<String>) -> Self {
        self.alternatives.push(value.into());
        self
    }

    /// This condition comparing as `kind`.
    pub fn of_kind(mut self, kind: MatchKind) -> Self {
        self.kind = kind;
        self
    }

    /// Whether this is the plain form: one value, equal, not negated.
    fn is_plain(&self) -> bool {
        self.alternatives.is_empty() && !self.negate && self.kind == MatchKind::Glob
    }
}

/// The filters of the filters file (`document`), in file order, and a
/// message for each one defined badly (it is left out).
pub(super) fn load(document: &Mapping) -> (Vec<SavedFilter>, Vec<String>) {
    let mut filters = Vec::new();
    let mut errors = Vec::new();
    for (key, definition) in document {
        let Some(name) = scalar_text(key) else {
            errors.push("filter names must be text".into());
            continue;
        };
        match parse(&name, definition).and_then(|filter| clean(&filter)) {
            Ok(filter) => filters.push(filter),
            Err(message) => errors.push(format!("filter `{}`: {message}", name.trim())),
        }
    }
    (filters, errors)
}

fn parse(name: &str, definition: &Value) -> Result<SavedFilter, String> {
    let fields = match definition {
        Value::Mapping(fields) => fields,
        Value::Null => return Err("it has no conditions".into()),
        _ => return Err("expected a mapping of fields to values".into()),
    };
    let mut conditions = Vec::new();
    for (key, value) in fields {
        let key = scalar_text(key).ok_or("field names must be text")?;
        match key.as_str() {
            TAGS => match value {
                Value::Sequence(tags) => {
                    for tag in tags {
                        conditions.push(parse_condition(TAG, tag, false)?);
                    }
                }
                tag => conditions.push(parse_condition(TAG, tag, false)?),
            },
            CUSTOM => {
                let custom = value
                    .as_mapping()
                    .ok_or_else(|| format!("`{CUSTOM}` must map field names to values"))?;
                for (field, value) in custom {
                    let field = scalar_text(field).ok_or("field names must be text")?;
                    conditions.push(parse_condition(
                        &format!("{CUSTOM_PREFIX}{field}"),
                        value,
                        true,
                    )?);
                }
            }
            field if field == TEXT || FIELDS.contains(&field) => {
                conditions.push(parse_condition(field, value, true)?);
            }
            other => return Err(format!("unknown field `{other}`")),
        }
    }
    Ok(SavedFilter {
        name: name.to_string(),
        conditions,
    })
}

/// One condition from its YAML `value`: a text, a list of alternatives
/// (when `list_is_any`), or a mapping with `value`, `any`, `not` and
/// `match`.
fn parse_condition(field: &str, value: &Value, list_is_any: bool) -> Result<Condition, String> {
    let label = field.strip_prefix(CUSTOM_PREFIX).unwrap_or(field);
    let text = |value: &Value| scalar_text(value).ok_or_else(|| format!("`{label}` must be text"));
    let texts = |value: &Value| -> Result<Vec<String>, String> {
        match value {
            Value::Sequence(items) => items.iter().map(text).collect(),
            other => Ok(vec![text(other)?]),
        }
    };
    let (values, negate, kind) = match value {
        Value::Mapping(map) => {
            let mut values = Vec::new();
            let (mut negate, mut kind) = (false, MatchKind::Glob);
            for (key, value) in map {
                match scalar_text(key).as_deref() {
                    Some("value") => values.insert(0, text(value)?),
                    Some("any") => values.extend(texts(value)?),
                    Some("not") => {
                        negate = value
                            .as_bool()
                            .ok_or_else(|| format!("`not` of `{label}` must be true or false"))?;
                    }
                    Some("match") => {
                        kind = match scalar_text(value).as_deref() {
                            Some("glob") => MatchKind::Glob,
                            Some("regex") => MatchKind::Regex,
                            Some("cidr") => MatchKind::Cidr,
                            Some("range") => MatchKind::Range,
                            _ => {
                                return Err(format!(
                                    "`match` of `{label}` must be glob, regex, cidr or range"
                                ))
                            }
                        };
                    }
                    other => {
                        return Err(format!(
                            "`{label}` has an unknown key `{}` (use value, any, not, match)",
                            other.unwrap_or("?")
                        ))
                    }
                }
            }
            (values, negate, kind)
        }
        Value::Sequence(_) if list_is_any => (texts(value)?, false, MatchKind::Glob),
        Value::Sequence(_) => return Err(format!("`{label}` cannot be a list here")),
        other => (vec![text(other)?], false, MatchKind::Glob),
    };
    let mut values = values.into_iter();
    let first = values
        .next()
        .ok_or_else(|| format!("`{label}` has no value"))?;
    let mut condition = Condition::new(field, first);
    condition.alternatives = values.collect();
    condition.negate = negate;
    condition.kind = kind;
    Ok(condition)
}

/// `filter` with its name and values trimmed and repeated tags dropped, if
/// it is a valid filter; else why not.
pub(super) fn clean(filter: &SavedFilter) -> Result<SavedFilter, String> {
    let name = filter.name.trim();
    if name.is_empty() {
        return Err("the filter has no name".into());
    }
    let mut conditions: Vec<Condition> = Vec::new();
    let mut tags = HashSet::new();
    let mut fields = HashSet::new();
    for condition in &filter.conditions {
        let field = match condition.field.trim() {
            field if field == TAG || field == TEXT || FIELDS.contains(&field) => field.to_string(),
            field => match field.strip_prefix(CUSTOM_PREFIX).map(str::trim) {
                Some(key) if !key.is_empty() => format!("{CUSTOM_PREFIX}{key}"),
                _ => return Err(format!("unknown field `{field}`")),
            },
        };
        let field = field.as_str();
        let mut values: Vec<String> = Vec::new();
        let mut seen = HashSet::new();
        for value in std::iter::once(&condition.value).chain(&condition.alternatives) {
            let value = value.trim();
            if !value.is_empty() && seen.insert(value) {
                values.push(value.to_string());
            }
        }
        if values.is_empty() {
            return Err(format!("`{field}` has no value"));
        }
        let mut values = values.into_iter();
        let mut cleaned = Condition::new(field, values.next().unwrap_or_default());
        cleaned.alternatives = values.collect();
        cleaned.negate = condition.negate;
        cleaned.kind = condition.kind;
        patterns::compile(&cleaned)?;
        let condition = cleaned;
        if field == TAG {
            if tags.insert(condition.clone()) {
                conditions.push(condition);
            }
        } else if !fields.insert(field.to_string()) {
            return Err(format!("`{field}` appears twice"));
        } else {
            conditions.push(condition);
        }
    }
    if conditions.is_empty() {
        return Err("it has no conditions".into());
    }
    Ok(SavedFilter {
        name: name.to_string(),
        conditions,
    })
}

/// Writes `filter` into the filters file's `document`: in place of the entry
/// called `previous`, else after the others. Refused (with the name) when
/// another entry has its name.
pub(super) fn write(
    document: &mut Mapping,
    previous: Option<&str>,
    filter: &SavedFilter,
) -> Result<(), String> {
    // An entry of that name that is not the one replaced (one defined badly,
    // so not loaded) is never written over.
    let taken = document.keys().any(|key| {
        same_name(key, &filter.name) && previous.is_none_or(|previous| !same_name(key, previous))
    });
    if taken {
        return Err(filter.name.clone());
    }
    let name = Value::from(filter.name.as_str());
    let definition = to_value(filter);
    let Some(previous) =
        previous.filter(|previous| document.keys().any(|key| same_name(key, previous)))
    else {
        document.insert(name, definition);
        return Ok(());
    };
    *document = std::mem::take(document)
        .into_iter()
        .map(|(key, value)| {
            if same_name(&key, previous) {
                (name.clone(), definition.clone())
            } else {
                (key, value)
            }
        })
        .collect();
    Ok(())
}

/// The filter called `name` in the filters file's `document`, as [`load`]
/// lists it; `Err` if its entry cannot be read as one.
pub(super) fn find(document: &Mapping, name: &str) -> Result<Option<SavedFilter>, ()> {
    let filter = load(document)
        .0
        .into_iter()
        .find(|filter| names::same_trimmed_name(&filter.name, name));
    match filter {
        None if document.keys().any(|key| same_name(key, name)) => Err(()),
        found => Ok(found),
    }
}

/// Removes the filter called `name` (ignoring case) from the filters
/// file's `document`; false if it has none.
pub(super) fn remove(document: &mut Mapping, name: &str) -> bool {
    let key = document.keys().find(|key| same_name(key, name)).cloned();
    key.is_some_and(|key| document.shift_remove(&key).is_some())
}

/// A filter's definition as written in the filters file: tags go in one
/// `tags` list and custom fields in one `custom` mapping, each where its
/// first condition is. A plain condition is its value; any other is a
/// mapping (see the module's documentation).
fn to_value(filter: &SavedFilter) -> Value {
    let mut document = Mapping::new();
    for condition in &filter.conditions {
        let value = condition_value(condition);
        if condition.field == TAG {
            let tags = document
                .entry(TAGS.into())
                .or_insert_with(|| Value::Sequence(Vec::new()));
            if let Value::Sequence(tags) = tags {
                tags.push(value);
            }
        } else if let Some(key) = condition.field.strip_prefix(CUSTOM_PREFIX) {
            let custom = document
                .entry(CUSTOM.into())
                .or_insert_with(|| Value::Mapping(Mapping::new()));
            if let Value::Mapping(custom) = custom {
                custom.insert(key.into(), value);
            }
        } else {
            document.insert(condition.field.as_str().into(), value);
        }
    }
    Value::Mapping(document)
}

/// One condition's YAML value.
fn condition_value(condition: &Condition) -> Value {
    if condition.is_plain() {
        return Value::from(condition.value.as_str());
    }
    let mut map = Mapping::new();
    if condition.alternatives.is_empty() {
        map.insert("value".into(), Value::from(condition.value.as_str()));
    } else {
        let any = std::iter::once(&condition.value)
            .chain(&condition.alternatives)
            .map(|value| Value::from(value.as_str()))
            .collect();
        map.insert("any".into(), Value::Sequence(any));
    }
    if condition.negate {
        map.insert("not".into(), Value::Bool(true));
    }
    if condition.kind != MatchKind::Glob {
        map.insert("match".into(), Value::from(condition.kind.name()));
    }
    Value::Mapping(map)
}

/// Whether the filters file key `key` names the filter `name`, ignoring case.
fn same_name(key: &Value, name: &str) -> bool {
    scalar_text(key).is_some_and(|key| names::same_trimmed_name(&key, name))
}
