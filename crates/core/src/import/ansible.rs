//! Ansible inventories (#144), read on the Nornir path: an inventory in YAML
//! (`all`, groups with `hosts`, `vars` and `children`) or in INI (`[group]`
//! with a host and its `key=value` variables per line, `[group:vars]`,
//! `[group:children]`) becomes the hosts, groups and defaults of a Nornir
//! simple inventory, so grouping, folders, tags, custom fields and the
//! report are those of [`super::nornir`].
//!
//! What maps: the host's name is its address unless `ansible_host` says
//! another; `ansible_port` is the port, `ansible_network_os` the platform,
//! `ansible_connection` an SSH or Telnet transport when it names one; a
//! group's `children` are groups that have it as parent; `all`'s variables
//! are the defaults. `ansible_user` is a username (never imported, as in
//! Nornir inventories). Every other variable is host data (a custom
//! field); a variable named like a secret is removed and reported, as
//! everywhere. Ansible's own precedence between group variables is not
//! reproduced: a host's variables win, then its groups' in the order the
//! host lists them, then the defaults, as in Nornir. A numeric or
//! single-letter range in a host name (`web[01:03].example.com`) is
//! expanded; Vault-encrypted values (`!vault`) are never decrypted and never
//! kept: they are removed and reported like any secret.

use std::collections::{HashMap, HashSet};
use std::path::Path;

use serde_norway::{Mapping, Value};

use super::nornir::{
    mapping, read_text, scalar_text, yaml_value, Entry, NornirError, NornirFile, NornirInventory,
};
use super::{Budget, TooMuch, VALUE};

/// The most hosts one range makes, and the deepest `children` followed.
const MAX_RANGE: usize = 4096;
/// The most hosts an inventory may make (the session imports' limit).
const MAX_HOSTS: usize = 200_000;
const MAX_DEPTH: usize = 64;

impl NornirInventory {
    /// Reads the Ansible inventory file at `path` (YAML or INI).
    pub fn read_ansible(path: &Path) -> Result<Self, NornirError> {
        Self::parse_ansible(&read_text(path, NornirFile::Ansible)?)
    }

    /// Reads the text of an Ansible inventory, YAML or INI.
    pub fn parse_ansible(text: &str) -> Result<Self, NornirError> {
        let text = text.trim_start_matches('\u{FEFF}');
        let parsed = matches!(yaml_value(text), Ok(Value::Mapping(_)) | Ok(Value::Null))
            && !text.trim_start().starts_with('[');
        // Text that is not YAML is read as INI only when it looks like INI;
        // else the YAML error is the answer.
        if !parsed && !looks_like_ini(text) {
            mapping(text, NornirFile::Ansible)?;
        }
        let is_yaml = parsed;
        let mut builder = Builder::default();
        if is_yaml {
            for (key, body) in mapping(text, NornirFile::Ansible)? {
                if let Some(name) = scalar_text(&key) {
                    builder.visit(&name, &body, None, 0);
                }
            }
        } else {
            builder.ini(text);
        }
        if builder.too_many {
            return Err(NornirError::TooManyHosts {
                file: NornirFile::Ansible,
                max: MAX_HOSTS,
            });
        }
        if let Some(reason) = builder.too_much {
            return Err(NornirError::TooMuch {
                file: NornirFile::Ansible,
                reason,
            });
        }
        Ok(builder.finish())
    }
}

/// Whether text that is not YAML is an INI inventory: no line of it,
/// read without its comment as Ansible reads it, is YAML's (a `key:` or
/// `key: value`, a `- item`, a flow `{...}` or `[a, b]`). A bracketed line
/// alone does not make it INI: broken YAML can hold a flow list, and is then
/// refused with its YAML error instead of being read as hosts named after
/// its lines. A host written `[2001:db8::1]:22` is an INI line.
fn looks_like_ini(text: &str) -> bool {
    let yaml_key = |line: &str| {
        line.find(':').is_some_and(|at| {
            at > 0
                && !line[..at].contains('=')
                && (line[at + 1..].is_empty() || line[at + 1..].starts_with(' '))
        })
    };
    for line in text.lines().map(str::trim) {
        if line.is_empty() || line.starts_with('#') || line.starts_with(';') {
            continue;
        }
        // Group names have no comma: `[a, b]` is a YAML list.
        if let Some(name) = section_header(line) {
            if name.contains(',') {
                return false;
            }
            continue;
        }
        let line = without_comment(line);
        if line.is_empty() {
            continue;
        }
        let yaml = if line.starts_with('[') {
            // A bracketed host (IPv6), closed, with no list in it.
            line.find(']').is_none_or(|end| line[..end].contains(','))
        } else {
            line.starts_with('{') || line == "-" || line.starts_with("- ") || yaml_key(line)
        };
        if yaml {
            return false;
        }
    }
    true
}

/// The name of an INI section header (`[web]`, `[web:vars]`), which may
/// have a comment right after it (`[web]# front`, as Ansible's `\s*#`);
/// `None` for any other line, a host such as `[2001:db8::1]:22` included.
fn section_header(line: &str) -> Option<&str> {
    let rest = line.trim().strip_prefix('[')?;
    let end = rest.find(']')?;
    let after = rest[end + 1..].trim_start();
    (after.is_empty() || after.starts_with('#')).then(|| rest[..end].trim())
}

/// An INI line without its comment, as Ansible reads one: from a `#` that
/// starts a word (at the start, or after white space) outside quotes.
fn without_comment(line: &str) -> &str {
    let mut quote: Option<char> = None;
    let mut after_space = true;
    for (at, c) in line.char_indices() {
        match quote {
            Some(q) if c == q => quote = None,
            Some(_) => {}
            None if c == '"' || c == '\'' => quote = Some(c),
            None if c == '#' && after_space => return line[..at].trim_end(),
            None => {}
        }
        after_space = c.is_whitespace();
    }
    line.trim_end()
}

/// A host being collected.
struct HostEntry {
    name: String,
    line: Option<usize>,
    vars: Mapping,
    groups: Vec<String>,
}

/// A group being collected.
struct GroupEntry {
    name: String,
    vars: Mapping,
    parents: Vec<String>,
}

#[derive(Default)]
struct Builder {
    hosts: Vec<HostEntry>,
    host_index: HashMap<String, usize>,
    groups: Vec<GroupEntry>,
    group_index: HashMap<String, usize>,
    defaults: Mapping,
    /// The groups each host is in, and the parents each group has, by their
    /// places.
    members: HashSet<(usize, usize)>,
    parents: HashSet<(usize, usize)>,
    /// More hosts than [`MAX_HOSTS`] were named; the rest are not kept.
    too_many: bool,
    /// What the copies that ranges make may still take, and that they took
    /// more: the rest are not kept.
    budget: Budget,
    too_much: Option<TooMuch>,
}

impl Builder {
    fn host(&mut self, name: &str, line: Option<usize>) -> Option<usize> {
        if let Some(&at) = self.host_index.get(name) {
            return Some(at);
        }
        if self.hosts.len() >= MAX_HOSTS {
            self.too_many = true;
            return None;
        }
        self.hosts.push(HostEntry {
            name: name.to_string(),
            line,
            vars: Mapping::new(),
            groups: Vec::new(),
        });
        self.host_index
            .insert(name.to_string(), self.hosts.len() - 1);
        Some(self.hosts.len() - 1)
    }

    fn group(&mut self, name: &str) -> usize {
        if let Some(&at) = self.group_index.get(name) {
            return at;
        }
        self.groups.push(GroupEntry {
            name: name.to_string(),
            vars: Mapping::new(),
            parents: Vec::new(),
        });
        self.group_index
            .insert(name.to_string(), self.groups.len() - 1);
        self.groups.len() - 1
    }

    /// Puts a host in a group (`all` and `ungrouped` are no groups) with the
    /// variables it is given there; the first value of a variable stays.
    fn place(&mut self, host: &str, line: Option<usize>, group: &str, vars: &Mapping) {
        let place = (!matches!(group, "all" | "ungrouped")).then(|| self.group(group));
        let vars: Vec<(&Value, &Value, usize)> = vars
            .iter()
            .map(|(key, value)| (key, value, held(key) + held(value)))
            .collect();
        for (copy, name) in expand(host).into_iter().enumerate() {
            let Some(at) = self.host(&name, line) else {
                return;
            };
            let mut copied = name.len();
            for (key, value, size) in &vars {
                if !self.hosts[at].vars.contains_key(*key) {
                    copied += size;
                    self.hosts[at].vars.insert((*key).clone(), (*value).clone());
                }
            }
            if place.is_some_and(|place| self.members.insert((at, place))) {
                copied += VALUE + group.len();
                self.hosts[at].groups.push(group.to_string());
            }
            // The first is as long as the file has it.
            if copy > 0 {
                if let Err(all) = self.budget.take(copied) {
                    self.too_much = Some(all);
                    return;
                }
            }
        }
    }

    fn vars(&mut self, group: &str, vars: &Mapping) {
        let target = if group == "all" {
            &mut self.defaults
        } else {
            let at = self.group(group);
            &mut self.groups[at].vars
        };
        for (key, value) in vars {
            target.insert(key.clone(), value.clone());
        }
    }

    fn child(&mut self, parent: &str, child: &str) {
        let at = self.group(child);
        if parent != "all" {
            let above = self.group(parent);
            if self.parents.insert((at, above)) {
                self.groups[at].parents.push(parent.to_string());
            }
        }
    }

    /// A group of a YAML inventory, its hosts and its children.
    fn visit(&mut self, group: &str, body: &Value, parent: Option<&str>, depth: usize) {
        if depth > MAX_DEPTH {
            return;
        }
        if group != "all" {
            self.group(group);
        }
        if let Some(parent) = parent {
            self.child(parent, group);
        }
        let Value::Mapping(body) = body else {
            return;
        };
        if let Some(Value::Mapping(vars)) = body.get("vars") {
            self.vars(group, vars);
        }
        if let Some(Value::Mapping(hosts)) = body.get("hosts") {
            for (name, vars) in hosts {
                if self.too_much.is_some() {
                    return;
                }
                let Some(name) = scalar_text(name) else {
                    continue;
                };
                let empty = Mapping::new();
                let vars = match vars {
                    Value::Mapping(vars) => vars,
                    _ => &empty,
                };
                self.place(&name, None, group, vars);
            }
        }
        if let Some(Value::Mapping(children)) = body.get("children") {
            for (name, child) in children {
                if let Some(name) = scalar_text(name) {
                    self.visit(&name, child, Some(group), depth + 1);
                }
            }
        }
    }

    /// An INI inventory.
    fn ini(&mut self, text: &str) {
        enum Section {
            Hosts(String),
            Vars(String),
            Children(String),
        }
        let mut section = Section::Hosts("ungrouped".into());
        for (index, line) in text.lines().enumerate() {
            if self.too_much.is_some() {
                return;
            }
            let line = line.trim();
            if line.is_empty() || line.starts_with('#') || line.starts_with(';') {
                continue;
            }
            // A section header may have a comment after it; a bracketed
            // host (`[2001:db8::1]:22`) is not one.
            if let Some(header) = section_header(line) {
                section = match header.rsplit_once(':') {
                    Some((group, "vars")) => Section::Vars(group.trim().to_string()),
                    Some((group, "children")) => Section::Children(group.trim().to_string()),
                    _ => {
                        let group = header.to_string();
                        if group != "all" && group != "ungrouped" {
                            self.group(&group);
                        }
                        Section::Hosts(group)
                    }
                };
                continue;
            }
            let tokens = words(line);
            match &section {
                Section::Hosts(group) => {
                    let Some((name, rest)) = tokens.split_first() else {
                        continue;
                    };
                    let mut vars = Mapping::new();
                    for token in rest {
                        if let Some((key, value)) = token.split_once('=') {
                            vars.insert(key.into(), ini_value(value));
                        }
                    }
                    let group = group.clone();
                    self.place(name, Some(index + 1), &group, &vars);
                }
                Section::Vars(group) => {
                    if let Some((key, value)) = without_comment(line).split_once('=') {
                        let mut vars = Mapping::new();
                        vars.insert(key.trim().into(), ini_value(unquote(value.trim())));
                        let group = group.clone();
                        self.vars(&group, &vars);
                    }
                }
                Section::Children(group) => {
                    if let Some(name) = tokens.first() {
                        let group = group.clone();
                        self.group(name);
                        self.child(&group, name);
                    }
                }
            }
        }
    }

    fn finish(self) -> NornirInventory {
        let hosts = self
            .hosts
            .into_iter()
            .map(|host| {
                let mut value = convert(&host.vars);
                if !value.contains_key("hostname") {
                    value.insert("hostname".into(), Value::String(host.name.clone()));
                }
                if !host.groups.is_empty() {
                    value.insert(
                        "groups".into(),
                        Value::Sequence(host.groups.into_iter().map(Value::String).collect()),
                    );
                }
                Entry {
                    name: host.name,
                    line: host.line,
                    value: Value::Mapping(value),
                }
            })
            .collect();
        let groups = self
            .groups
            .into_iter()
            .map(|group| {
                let mut value = convert(&group.vars);
                if !group.parents.is_empty() {
                    value.insert(
                        "groups".into(),
                        Value::Sequence(group.parents.into_iter().map(Value::String).collect()),
                    );
                }
                Entry {
                    name: group.name,
                    line: None,
                    value: Value::Mapping(value),
                }
            })
            .collect();
        NornirInventory {
            hosts,
            groups: Some(groups),
            defaults: Some(convert(&self.defaults)),
        }
    }
}

/// About how much memory `value` takes, for a [`Budget`].
fn held(value: &Value) -> usize {
    VALUE
        + match value {
            Value::String(text) => text.len(),
            Value::Sequence(items) => items.iter().map(held).sum(),
            Value::Mapping(mapping) => mapping.iter().map(|(k, v)| held(k) + held(v)).sum(),
            Value::Tagged(tagged) => held(&tagged.value),
            _ => 0,
        }
}

/// The value of a variable of an INI inventory. Ansible reads one that is
/// written as a dictionary (or a list of them) as one, so it is taken apart
/// as in a YAML inventory; any other is its text, a template (`{{ x }}`) too.
fn ini_value(text: &str) -> Value {
    fn plain_keys(value: &Value) -> bool {
        match value {
            Value::Mapping(mapping) => mapping.iter().all(|(key, value)| {
                // `{a:b}` is no dictionary: YAML reads one key, `a:b`.
                scalar_text(key).is_some_and(|key| !key.contains(':')) && plain_keys(value)
            }),
            Value::Sequence(items) => items.iter().all(plain_keys),
            _ => true,
        }
    }
    if text.starts_with(['{', '[']) && text.contains('{') && !text.contains("{{") {
        if let Ok(value @ (Value::Mapping(_) | Value::Sequence(_))) = yaml_value(text) {
            if plain_keys(&value) {
                return value;
            }
        }
    }
    Value::String(text.to_string())
}

/// Ansible variables in the keys of a Nornir entry: `ansible_host` is the
/// hostname, `ansible_port` the port, `ansible_network_os` the platform,
/// `ansible_user` the username, `ansible_connection` a transport when it
/// names SSH or Telnet; every other variable is data.
fn convert(vars: &Mapping) -> Mapping {
    let mut out = Mapping::new();
    let mut data = Mapping::new();
    let mut transport = None;
    for (key, value) in vars {
        let name = scalar_text(key).unwrap_or_default();
        match name.as_str() {
            "ansible_host" | "ansible_ssh_host" => {
                out.insert("hostname".into(), value.clone());
            }
            "ansible_port" | "ansible_ssh_port" => {
                out.insert("port".into(), value.clone());
            }
            "ansible_network_os" => {
                out.insert("platform".into(), value.clone());
            }
            "ansible_user" | "ansible_ssh_user" => {
                out.insert("username".into(), value.clone());
            }
            "ansible_connection" => {
                // `ansible.netcommon.network_cli` is `network_cli`.
                let word = scalar_text(value).unwrap_or_default().to_lowercase();
                let word = word.rsplit('.').next().unwrap_or_default().to_string();
                match word.as_str() {
                    "ssh" | "paramiko_ssh" | "network_cli" | "netconf" | "libssh" => {
                        transport = Some("ssh")
                    }
                    "telnet" => transport = Some("telnet"),
                    _ => {
                        data.insert(key.clone(), value.clone());
                    }
                }
            }
            _ => {
                data.insert(key.clone(), value.clone());
            }
        }
    }
    if let Some(transport) = transport {
        let mut extras = Mapping::new();
        extras.insert("transport".into(), Value::String(transport.into()));
        let mut options = Mapping::new();
        options.insert("extras".into(), Value::Mapping(extras));
        let mut plugins = Mapping::new();
        plugins.insert("ansible".into(), Value::Mapping(options));
        out.insert("connection_options".into(), Value::Mapping(plugins));
    }
    if !data.is_empty() {
        out.insert("data".into(), Value::Mapping(data));
    }
    out
}

/// The words of an INI line, split at spaces outside quotes, with the
/// quotes taken off values (`key="a b"`), up to a comment.
fn words(line: &str) -> Vec<String> {
    let mut words = Vec::new();
    let mut current = String::new();
    let mut quote: Option<char> = None;
    let mut started = false;
    for c in line.chars() {
        match quote {
            Some(q) if c == q => quote = None,
            Some(_) => current.push(c),
            None if c == '"' || c == '\'' => {
                quote = Some(c);
                started = true;
            }
            None if c == '#' && !started && current.is_empty() => break,
            None if c.is_whitespace() => {
                if started || !current.is_empty() {
                    words.push(std::mem::take(&mut current));
                    started = false;
                }
            }
            None => current.push(c),
        }
    }
    if started || !current.is_empty() {
        words.push(current);
    }
    // A word that starts a comment ends the line.
    if let Some(at) = words.iter().position(|word| word.starts_with('#')) {
        words.truncate(at);
    }
    words
}

fn unquote(text: &str) -> &str {
    for quote in ['"', '\''] {
        if let Some(inner) = text
            .strip_prefix(quote)
            .and_then(|rest| rest.strip_suffix(quote))
        {
            return inner;
        }
    }
    text
}

/// The longest host name whose ranges are written out: a name can have 253
/// characters.
const MAX_PATTERN: usize = 1024;

/// The names a host pattern stands for: itself, or with its `[a:b]` and
/// `[a:b:step]` ranges (numbers, keeping the width of leading zeros, or single
/// letters) written out, up to the first that is none; at most [`MAX_RANGE`]
/// names.
fn expand(pattern: &str) -> Vec<String> {
    if pattern.len() > MAX_PATTERN {
        return vec![pattern.to_string()];
    }
    let mut names = vec![String::new()];
    let mut rest = pattern;
    while let Some((head, values, tail)) = first_range(rest) {
        names = names
            .iter()
            .flat_map(|name| {
                values
                    .iter()
                    .map(move |value| format!("{name}{head}{value}"))
            })
            .take(MAX_RANGE)
            .collect();
        rest = tail;
    }
    for name in &mut names {
        name.push_str(rest);
    }
    names
}

/// What stands before the first range of `pattern`, what the range stands
/// for, and what comes after it; `None` if the first `[` starts no range.
fn first_range(pattern: &str) -> Option<(&str, Vec<String>, &str)> {
    let open = pattern.find('[')?;
    let close = open + pattern[open..].find(']')?;
    let (from, to) = pattern[open + 1..close].split_once(':')?;
    let (to, step) = match to.split_once(':') {
        Some((to, step)) => (to, step.parse::<usize>().unwrap_or(0)),
        None => (to, 1),
    };
    if step == 0 {
        return None;
    }
    let values = if let (Ok(a), Ok(b)) = (from.parse::<u64>(), to.parse::<u64>()) {
        let width = if from.starts_with('0') { from.len() } else { 0 };
        if b < a || (b - a) / step as u64 >= MAX_RANGE as u64 {
            return None;
        }
        (a..=b)
            .step_by(step)
            .map(|n| format!("{n:0width$}"))
            .collect()
    } else {
        let (mut f, mut t) = (from.chars(), to.chars());
        match (f.next(), f.next(), t.next(), t.next()) {
            // Two letters of the same case, as Ansible requires.
            (Some(a), None, Some(b), None)
                if a.is_ascii_alphabetic()
                    && b.is_ascii_alphabetic()
                    && a.is_ascii_lowercase() == b.is_ascii_lowercase()
                    && a <= b =>
            {
                (a..=b).step_by(step).map(String::from).collect()
            }
            _ => return None,
        }
    };
    Some((&pattern[..open], values, &pattern[close + 1..]))
}
