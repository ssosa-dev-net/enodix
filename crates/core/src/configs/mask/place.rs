//! Secrets that only the place of their line tells (#160): FortiOS writes a
//! community as `set name "x"` under `config system snmp community`,
//! RouterOS as `name=x` in the menu `/snmp community`, IOS-XR a trap host
//! as ` host 10.0.0.1 ...` under `snmp-server vrf X`. Such a line is read by
//! the rules and the check with a word before it that says where it stands
//! ([`Places::of`]); the word is taken off again.

/// What stands before a line that names an SNMP community `name`.
pub(super) const COMMUNITY_NAME: &str = "community-name: ";

/// The same for ZeroTier's `identity=`, which holds its private key.
pub(super) const ZEROTIER: &str = "zerotier-identity: ";

/// The same for the `value=` of a RouterOS container's environment.
pub(super) const CONTAINER_ENV: &str = "container-env: ";

/// What stands before a `token` of IOS XE's `parameter-map type umbrella
/// global`.
pub(super) const UMBRELLA: &str = "umbrella: ";

/// What stands before a line whose own name is a secret: a community of
/// SONiC's `SNMP_COMMUNITY` table or of NVUE's YAML.
pub(super) const SECRET_NAME: &str = "secret-name: ";

/// What stands before a line of a key in SONiC's `NTP_KEY` table, or of
/// an NTP key in NVUE's YAML.
pub(super) const KEY_VALUE: &str = "key-value: ";

/// Where the line being read stands.
#[derive(Default)]
pub(super) struct Places {
    /// The lines this one is indented under, each with its indentation.
    parents: Vec<(usize, String)>,
    /// The RouterOS menu that applies, its words separated by one space.
    menu: String,
}

impl Places {
    /// What to read before `line`, the next one of the configuration, or
    /// nothing.
    pub(super) fn of(&mut self, line: &str) -> &'static str {
        let words = line.trim();
        if words.is_empty() {
            return "";
        }
        let indent = line.len() - line.trim_start().len();
        while self.parents.last().is_some_and(|(at, _)| *at >= indent) {
            self.parents.pop();
        }
        if line.starts_with('/') && !line.contains('=') {
            self.menu = menu_of(line);
        }
        let before = self.before(indent, words);
        if !words.starts_with(['!', '#']) {
            self.parents.push((indent, words.to_ascii_lowercase()));
        }
        before
    }

    fn before(&self, indent: usize, words: &str) -> &'static str {
        let first = words.split_whitespace().next().unwrap_or("");
        let is = |word: &str| first.eq_ignore_ascii_case(word);
        if indent == 0 {
            // `/snmp/community add name=x`, on one line.
            let menu = menu_of(words);
            let menu = [" add ", " set "]
                .iter()
                .find_map(|command| menu.split_once(command))
                .map_or("", |(menu, _)| menu);
            match menu {
                "container envs" => return CONTAINER_ENV,
                "snmp community" => return COMMUNITY_NAME,
                "zerotier" => return ZEROTIER,
                _ => {}
            }
            return match self.menu.as_str() {
                "container envs" if is("add") || is("set") => CONTAINER_ENV,
                "snmp community" if is("add") || is("set") => COMMUNITY_NAME,
                "zerotier" if is("add") || is("set") => ZEROTIER,
                _ => "",
            };
        }
        let parent = self.parents.last().map_or("", |(_, line)| line.as_str());
        if is("host") && parent.starts_with("snmp-server vrf ") {
            // IOS-XR.
            "snmp-server "
        } else if is("token") && parent == "parameter-map type umbrella global" {
            UMBRELLA
        } else if is("authentication") && parent.starts_with("hsrp ") {
            // IOS-XR and NX-OS.
            "standby "
        } else if is("set")
            && self
                .parents
                .iter()
                .rev()
                .take(2)
                .any(|(_, line)| line == "config system snmp community")
        {
            // FortiOS, under its `edit 1`.
            COMMUNITY_NAME
        } else if is("community")
            && self
                .parents
                .iter()
                .any(|(_, line)| line.starts_with("snmptrap"))
        {
            // PAN-OS with braces.
            "snmptrap "
        } else if matches!(
            parent,
            "\"snmp_community\": {"
                | "readonly-community:"
                | "readonly-community-v6:"
                | "community-password:"
        ) {
            // SONiC and NVUE.
            SECRET_NAME
        } else if self.parents.len() > 1
            && (self.parents[self.parents.len() - 2].1 == "\"ntp_key\": {"
                || (self.parents.len() > 2
                    && self.parents[self.parents.len() - 2].1 == "key:"
                    // `service: ntp: mgmt: key:` has the VRF between.
                    && self.parents.iter().rev().skip(2).take(2).any(|(_, line)| line == "ntp:")))
        {
            KEY_VALUE
        } else {
            ""
        }
    }
}

/// The menu `line` names, `/snmp/community` as `snmp community`; nothing for
/// a line that names none.
fn menu_of(line: &str) -> String {
    if !line.starts_with('/') {
        return String::new();
    }
    line.split(|c: char| c == '/' || c.is_whitespace())
        .filter(|word| !word.is_empty())
        .collect::<Vec<_>>()
        .join(" ")
        .to_ascii_lowercase()
}

/// Whether `line` is one of a RouterOS export that goes on in the next one:
/// it breaks long lines with a `\` and four spaces, also between
/// `password=` and its value and inside of a value.
pub(super) fn goes_on(line: &str, next: &str) -> bool {
    line.ends_with('\\')
        && next.starts_with("    ")
        && (line.starts_with("add ") || line.starts_with("set ") || line.starts_with('/'))
}
