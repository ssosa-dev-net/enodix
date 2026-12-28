//! The command guard (#120): a question before a line that takes a device
//! down (`reload`, `write erase`, `request system reboot`) is sent.
//!
//! What is guarded on a host is the union of these lists:
//!
//! - [`EVERYWHERE`]: a short list that applies to every host, those with no
//!   platform and those on a workspace's own definition included;
//! - on a host whose platform is no built-in one (none, a workspace's own
//!   definition, or a name nothing defines), the commands of every
//!   built-in platform that begin with a word destructive on every
//!   platform ([`DESTRUCTIVE_WORDS`]: `erase`, `format`, `reload`,
//!   `write`), so that `erase /all nvram:` asks there too (#354), but
//!   `format` from `form` ([`NO_PLATFORM_SHORTEST`]), so that a shell's
//!   `for` loop passes;
//! - the commands the app ships for the host's built-in platform
//!   (`BuiltInPlatform::guarded_commands`): those of the built-in
//!   definition the host's platform finds in the workspace (as the
//!   workspace changes it, or not), and those of every built-in definition
//!   whose shipped name or other names the platform setting gives, so that
//!   renaming a built-in definition's other names does not drop them;
//! - the commands the definition's `guarded_commands` field adds.
//!
//! The first two are code, outside every definition and its digest: a
//! workspace cannot remove them, approved or not (a `''` in
//! `_platforms.yaml` clears only what the workspace added). The third is a
//! definition field like the others: in the digest, so a definition from
//! the workspace that adds commands asks for approval again. Additions are
//! used whether approved or not: they only add questions and send nothing.
//!
//! # How a command is written
//!
//! A command is words separated by blanks. A word may give its shortest
//! accepted form and the rest in brackets: `rel[oad]` matches `rel`,
//! `relo`, `reloa` and `reload`; `wr[ite] e[rase]` matches `wr e`,
//! `write erase` and `wri era`. A word without brackets must be given in
//! full, except one in angle brackets (`<asn>`), which stands for any one
//! word, and `<number>`, which stands for a word that begins with a digit
//! (`10`, `10,20-30`; #541), or for a value a snippet's step fills in later
//! (`{{vlan}}`), so that the question comes before the steps run. Matching
//! ignores case. A line matches when its first words match the command's
//! words, whatever follows (`reload in 5` is `reload`).
//!
//! Before matching, a line is cut at `;`, `&` and `|` (each part is checked:
//! `show clock; reload`) and loses the words that run another command
//! (`do` in IOS configuration mode, `run` in Junos configuration mode,
//! `sudo` and `env` with their `NAME=value` words, `exec`, `nohup`,
//! `command`, `bash`) with their options, a leading `\` and the path of its first
//! word (`\reboot` and `/sbin/reboot` are `reboot`; `/tools` is SR Linux's
//! absolute path), and `systemctl`'s options (`systemctl -i reboot`). Where
//! nobody can say whether an option takes the next word as its value, the
//! line is read both ways: in lower case, `sudo -H` (no value) is `sudo -h`
//! (a host).
//!
//! A line with a `?` in it is also read without it (#446). IOS shows help
//! at a `?` as it comes and leaves the line as it was before it, so
//! `reload?` and Enter, or `rel?oad`, run `reload`. This holds on every
//! host, whatever its platform: one question too many does no harm, and a
//! list of the platforms that do so could miss one. The help of an empty
//! line lists every command, more than a screen holds, so the device stops
//! at `--More--`: a line that begins with a `?` is also read without the
//! key that ends the list (`?qreload` runs `reload`).
//!
//! A line with tabs in it is also read without them (#462), on every host.
//! A tab completes a word; after a start that is ambiguous it leaves the
//! line as it was, so `re`, a tab, `load` and Enter run `reload`. A tab
//! after a command that is left alone (below) stays a blank there, as the
//! word before it is whole: `clear ip bgp * soft`, a tab and `in` ask
//! nothing.
//!
//! Where the word is the start of one command only, a tab completes it:
//! `rebo`, a tab and Enter run `reboot` in a Linux shell (#470). So a word
//! of a command that is guarded in full only (`reboot`, `poweroff`, `halt`,
//! `systemctl reboot`, a workspace's own) also counts from its first three
//! letters when a tab ends the command, and with its last one or two
//! letters left out when more follows the tab ([`Word::completed_from`]).
//!
//! A line with control characters in it is read the ways a device may take
//! them ([`control_readings`], #375, #470).
//!
//! Some lines that begin as one of the app's guarded commands are left
//! alone: `reload cancel` (it stops a scheduled reload), a `clear` with the
//! word `soft` in it, not as a VRF's name (a soft BGP reset keeps the
//! sessions up), and `format` after a single `|` (an output filter, as in
//! `show run | format`). A workspace's own commands are matched as written.
//!
//! # What it does not catch
//!
//! Typed keys: a line typed in the terminal is the user's own, and the app
//! cannot tell a command from its arguments as it is typed. A line pasted
//! with no line break (it runs nothing until Enter is typed), and a command
//! split over two pastes. Abbreviations shorter than the shortest form
//! given. The platforms' own shortest forms come from the lab's devices
//! for EOS, FRR, Junos and SR Linux, and from vendor documentation for IOS
//! and NX-OS (each list's source is noted beside it in `platform.rs`,
//! #354); another release or model may take shorter ones. [`EVERYWHERE`]
//! keeps longer forms, as
//! it guards Linux shells too, so a device may accept a shorter form on a
//! host with no platform. A pasted line edited with keys that move
//! the cursor and then text typed in the middle (a line with control
//! characters is otherwise read as the device may run it, #375); an
//! anti-idle text or a break sequence with such a key is never sent when
//! its letters could make a guarded command (`AntiIdleText::guarded_by`),
//! but the keys of a shell set to `vi` that bring back text (Escape, `k`)
//! are not looked for there. Text
//! brought back by a key or by a shell's history: `^P` or an arrow brings
//! back a line, `^Y` what `^U` cut, `!!` the last command, and what is
//! typed after it completes the command (an anti-idle text with such a key
//! is never sent, `AntiIdleText::brings_back_text`; `!!` is not looked
//! for, #462).
//! Keys that a pager takes anywhere else: when the help a `?` shows is
//! longer than the screen, the device stops at `--More--` and the next keys
//! (an Enter among them) answer it instead of going into the line, so
//! `write ?qerase` can run `write erase`, and so can a line `qreload` after
//! a line `?` run `reload`. Whether it stops, and how many
//! keys it takes, depends on the length of the help and of the screen,
//! which the guard does not know; only a `?` that begins the line is read
//! so, with blanks and one key. Aliases (`alias exec r reload`), macros, EEM applets,
//! scripts on the device, and commands written inside quotes or another
//! shell's syntax (`bash -c "reboot"`, `'reboot'`, `r\eboot`). A command split over
//! two lines. A configuration change that cuts the device off (an ACL, `shutdown` on
//! the management interface) is not a command the guard knows, but for the
//! one that replaces a trunk's VLAN list (#541); a workspace
//! adds such commands to its definitions. A shell's wildcards, in a path or
//! a name: `/sbin/re?oot` runs `/sbin/reboot`, and so do `/sbin/reb*` and
//! `/sbin/re[b]oot` (#462). A line in which one tab separates words and
//! another does nothing inside a word (`configure`, a tab, `re`, a tab,
//! `place`): all of its tabs are read as blanks, or none. A tab that
//! completes a word written shorter than that (`pow`, a tab, `-f`), or one
//! of the words that run another (`sud`, a tab, `reboot`).

use std::collections::HashSet;

use serde::Serialize;

use crate::platform::{
    built_in_platform, find_listed, invisible, same, ListedPlatform, BUILT_IN_PLATFORMS,
};
use crate::workspace::Environment;

/// The commands guarded on every host, whatever its platform. Their
/// shortest forms stay long enough not to catch a Linux shell's words
/// (`fo` would catch `for`); each platform's list has its own, shorter
/// forms where its parser takes them (#354).
pub const EVERYWHERE: &[&str] = &[
    "rel[oad]",
    "wr[ite] e[rase]",
    "era[se] st[artup-config]",
    "era[se] nv[ram:]",
    "req[uest] sys[tem] reb[oot]",
    "req[uest] sys[tem] hal[t]",
    "req[uest] sys[tem] pow[er-off]",
    "req[uest] sys[tem] zer[oize]",
    "form[at]",
    "reboot",
    "poweroff",
    "halt",
    // With any argument: `shutdown` alone is an interface's, in IOS.
    "shutdown <when>",
    "init 0",
    "init 6",
    "telinit 0",
    "telinit 6",
    "systemctl reboot",
    "systemctl poweroff",
    "systemctl halt",
    "systemctl isolate reboot.target",
    "systemctl isolate poweroff.target",
    "systemctl isolate halt.target",
    "systemctl start reboot.target",
    "systemctl start poweroff.target",
    "systemctl start halt.target",
    // The issue's own example: one line drops every BGP session (EOS and
    // FRR take it without the AS number).
    "no rou[ter] bgp",
];

/// The first words of commands that take a device down on every platform:
/// a host with no built-in platform gets every built-in platform's
/// commands that begin with one of them (see the module).
pub const DESTRUCTIVE_WORDS: &[&str] = &["erase", "format", "reload", "write"];

/// First words whose shortest form on a host with no built-in platform is
/// this one, however short a platform's own list writes it: such a host
/// may be a Linux shell, where `fo` would also catch a `for` loop (#354,
/// decided 2026-12-20).
pub const NO_PLATFORM_SHORTEST: &[&str] = &["form[at]"];

/// Lines that begin as a guarded command but do not take a device down.
const NOT_GUARDED: &[&str] = &["rel[oad] can[cel]"];

/// Words that run the command after them: dropped before matching, with
/// the options that follow them (see [`commands_in`]).
const RUNS_ANOTHER: &[&str] = &[
    "do", "ru[n]", "sudo", "bash", "env", "exec", "nohup", "command",
];

/// What a guarded command does, where its name does not say it (#541): the
/// question shows it with the line. Looked up by the command as written.
const NOTES: &[(&str, &str)] = &[
    (TRUNK_VLANS, REPLACES_VLANS),
    (TRUNK_NO_VLANS, REMOVES_VLANS),
];

/// Replaces a trunk's list of allowed VLANs: with `add` left out, every
/// VLAN not in the line stops at once (#541).
pub(crate) const TRUNK_VLANS: &str = "sw[itchport] tr[unk] al[lowed] vl[an] <number>";

/// The same with no VLAN at all.
pub(crate) const TRUNK_NO_VLANS: &str = "sw[itchport] tr[unk] al[lowed] vl[an] n[one]";

const REPLACES_VLANS: &str =
    "This replaces the list of allowed VLANs. To add VLANs to it, write add before the number.";

const REMOVES_VLANS: &str = "This removes every VLAN from the trunk.";

/// Where a guarded command comes from.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub enum GuardSource {
    /// [`EVERYWHERE`]: every host.
    Everywhere,
    /// The host's built-in platform, as shipped.
    Platform,
    /// The definition's `guarded_commands`: what the workspace adds.
    Workspace,
}

#[derive(Debug, Clone, PartialEq, Eq, Hash)]
struct Word {
    /// The shortest accepted form; empty for any word (`<asn>`) and for a
    /// number.
    least: String,
    /// The whole word; empty as `least` is.
    full: String,
    /// `<number>`: only a word that begins with a digit, or a value still
    /// to be filled in (#541).
    number: bool,
}

impl Word {
    fn parse(text: &str) -> Result<Self, String> {
        let text = text.to_lowercase();
        if text.len() > 2 && text.starts_with('<') && text.ends_with('>') {
            return Ok(Self {
                least: String::new(),
                full: String::new(),
                number: text == "<number>",
            });
        }
        let (least, full) = match text.find('[') {
            None => (text.clone(), text.clone()),
            Some(open) => {
                let Some(rest) = text[open + 1..].strip_suffix(']') else {
                    return Err(format!(
                        "{text:?}: the rest of a word goes in brackets at its end, as in rel[oad]"
                    ));
                };
                let least = &text[..open];
                (least.to_string(), format!("{least}{rest}"))
            }
        };
        if least.is_empty() {
            return Err(format!(
                "{text:?}: a word needs at least one letter before its brackets"
            ));
        }
        if full[least.len()..].contains(['[', ']']) || least.contains(']') {
            return Err(format!("{text:?}: a word has one pair of brackets at most"));
        }
        Ok(Self {
            least,
            full,
            number: false,
        })
    }

    /// Whether `given` (lower case) is this word or a form of it at least
    /// as long as the shortest.
    fn takes(&self, given: &str) -> bool {
        if self.number {
            // `{{vlan}}`: a kept value not known yet, in a preview.
            return given.starts_with(|c: char| c.is_ascii_digit()) || given.starts_with("{{");
        }
        self.full.is_empty() || (given.len() >= self.least.len() && self.full.starts_with(given))
    }

    /// Whether a tab after `given` (lower case) may complete it to this
    /// word (#470), for a word that is guarded in full only: one with short
    /// forms is taken by a parser that needs no tab. From
    /// [`COMPLETED_FROM`] letters on where the tab ends the command
    /// (`rebo`, a tab, Enter); where more follows it, only when the last
    /// two letters at most are left out, so that the cells of a table
    /// (`power`, a tab, `ok`) ask nothing.
    fn completed_from(&self, given: &str, tab: impl FnOnce() -> Tab) -> bool {
        let short = self.full.len().saturating_sub(given.len());
        self.least == self.full
            && short > 0
            && given.len() >= COMPLETED_FROM
            && self.full.starts_with(given)
            && match tab() {
                Tab::Last => true,
                Tab::Inside => given.len() > COMPLETED_FROM && short <= 2,
                Tab::None => false,
            }
    }
}

/// How many letters a word has at least when a tab completes it to a
/// guarded one ([`Word::completed_from`]).
const COMPLETED_FROM: usize = 3;

/// Whether a tab comes right after a word.
enum Tab {
    None,
    /// Something follows it in the command.
    Inside,
    /// Nothing but blanks follows it.
    Last,
}

impl Tab {
    /// The tab after `word`, a slice of `part`.
    fn after(word: &str, part: &str) -> Self {
        let end = word.as_ptr() as usize + word.len() - part.as_ptr() as usize;
        match part.get(end..) {
            Some(after) if after.starts_with('\t') => {
                if after.trim_start().is_empty() {
                    Self::Last
                } else {
                    Self::Inside
                }
            }
            _ => Self::None,
        }
    }
}

/// A command the guard asks about.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct GuardedCommand {
    /// The command as written (`rel[oad]`).
    pub command: String,
    pub source: GuardSource,
    #[serde(skip)]
    words: Vec<Word>,
}

impl GuardedCommand {
    /// The command written as `text` (see the module), or why it cannot be
    /// used.
    pub fn parse(text: &str, source: GuardSource) -> Result<Self, String> {
        let text = text.trim();
        if text.len() > MAX_GUARDED_COMMAND_BYTES {
            return Err(format!(
                "a guarded command is at most {MAX_GUARDED_COMMAND_BYTES} bytes long"
            ));
        }
        if text.chars().any(|c| c.is_control() || invisible(c)) {
            return Err(format!(
                "{text:?}: a command cannot hold a control character or one that shows as nothing"
            ));
        }
        let words = text
            .split_whitespace()
            .map(Word::parse)
            .collect::<Result<Vec<_>, _>>()?;
        if words.is_empty() {
            return Err("a guarded command is empty".into());
        }
        if words[0].full.is_empty() {
            return Err(format!(
                "{text:?}: a command cannot begin with a word in angle brackets, which stands for any word or number: it would ask before every line"
            ));
        }
        Ok(Self {
            command: text.split_whitespace().collect::<Vec<_>>().join(" "),
            source,
            words,
        })
    }

    /// What the command does, for one of the app's own whose name does not
    /// say it ([`NOTES`]).
    fn note(&self) -> Option<&'static str> {
        NOTES
            .iter()
            .find(|(command, _)| self.source != GuardSource::Workspace && *command == self.command)
            .map(|(_, note)| *note)
    }

    /// Whether `words` (lower case, slices of `part`) begin with this
    /// command, or a tab in `part` may complete them to it.
    fn matches(&self, words: &[&str], part: &str) -> bool {
        words.len() >= self.words.len()
            && self.words.iter().zip(words).all(|(word, given)| {
                word.takes(given) || word.completed_from(given, || Tab::after(given, part))
            })
    }
}

/// The most commands one platform definition adds (`guarded_commands`).
/// Each line checked is compared with them all, and a workspace is written
/// by others.
pub const MAX_GUARDED_COMMANDS: usize = 1000;

/// The most bytes a guarded command is written in.
pub const MAX_GUARDED_COMMAND_BYTES: usize = 256;

/// The commands of a `guarded_commands` field: separated by line breaks or
/// commas, blank ones left out.
fn written(text: &str) -> impl Iterator<Item = &str> {
    text.split(['\n', '\r', ','])
        .filter(|command| !command.trim().is_empty())
}

/// The commands of a `guarded_commands` field; why not, if one cannot be
/// used or there are more than [`MAX_GUARDED_COMMANDS`].
pub fn parse_commands(text: &str, source: GuardSource) -> Result<Vec<GuardedCommand>, String> {
    if written(text).nth(MAX_GUARDED_COMMANDS).is_some() {
        return Err(format!(
            "it has more than {MAX_GUARDED_COMMANDS} commands, and only the first \
             {MAX_GUARDED_COMMANDS} are guarded"
        ));
    }
    written(text)
        .map(|command| GuardedCommand::parse(command, source))
        .collect()
}

/// A line that matched a guarded command.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct GuardHit {
    /// Which line, from 1, among the lines checked.
    pub number: usize,
    /// The line, without its line break and surrounding blanks.
    pub line: String,
    /// The command it matched, as written.
    pub command: String,
    pub source: GuardSource,
    /// What the command does, where its name does not say it (#541).
    #[serde(skip_serializing_if = "Option::is_none")]
    pub note: Option<&'static str>,
}

/// What is guarded on one host: see the module.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct CommandGuard {
    commands: Vec<GuardedCommand>,
}

impl Default for CommandGuard {
    /// [`Self::everywhere`]: never nothing.
    fn default() -> Self {
        Self::everywhere()
    }
}

impl CommandGuard {
    /// What is guarded on a host with no platform: [`EVERYWHERE`], and
    /// every built-in platform's commands that begin with one of
    /// [`DESTRUCTIVE_WORDS`].
    pub fn everywhere() -> Self {
        let mut guard = Self::floor();
        guard.add_destructive();
        guard
    }

    /// [`EVERYWHERE`] alone.
    fn floor() -> Self {
        let mut guard = Self {
            commands: Vec::new(),
        };
        guard.add_all(EVERYWHERE, GuardSource::Everywhere);
        guard
    }

    /// Every built-in platform's commands that begin with one of
    /// [`DESTRUCTIVE_WORDS`], as every host's, their first word no shorter
    /// than [`NO_PLATFORM_SHORTEST`] says.
    fn add_destructive(&mut self) {
        for shipped in &BUILT_IN_PLATFORMS {
            for command in shipped.guarded_commands {
                let mut text = (*command).to_string();
                let first = text.split_whitespace().next().unwrap_or_default();
                let first_word =
                    Word::parse(first).expect("the shipped guarded commands are well written");
                if let Some(floor) = NO_PLATFORM_SHORTEST.iter().find(|floor| {
                    Word::parse(floor).is_ok_and(|floor| {
                        floor.full == first_word.full && floor.least.len() > first_word.least.len()
                    })
                }) {
                    text = format!("{floor}{}", &text[first.len()..]);
                }
                let command = GuardedCommand::parse(&text, GuardSource::Everywhere)
                    .expect("the shipped guarded commands are well written");
                if DESTRUCTIVE_WORDS.contains(&command.words[0].full.as_str()) {
                    self.add(command);
                }
            }
        }
    }

    /// What is guarded on a host whose platform setting is `platform`,
    /// among the workspace's definitions `listed`: see the module.
    pub fn for_platform(platform: Option<&str>, listed: &[ListedPlatform]) -> Self {
        let Some(text) = platform.map(str::trim).filter(|text| !text.is_empty()) else {
            return Self::everywhere();
        };
        let mut guard = Self::floor();
        let mut built_in = false;
        for shipped in &BUILT_IN_PLATFORMS {
            if same(shipped.name, text) || shipped.other_names.iter().any(|n| same(n, text)) {
                guard.add_all(shipped.guarded_commands, GuardSource::Platform);
                built_in = true;
            }
        }
        let found = find_listed(listed, text);
        if let Some(shipped) = found.and_then(|found| built_in_platform(&found.definition.name)) {
            guard.add_all(shipped.guarded_commands, GuardSource::Platform);
            built_in = true;
        }
        if !built_in {
            guard.add_destructive();
        }
        if let Some(found) = found {
            // Even from a definition that cannot be used, or is not
            // approved: an addition only asks.
            if let Some(added) = &found.definition.guarded_commands {
                let mut kept: std::collections::HashSet<Vec<Word>> =
                    guard.commands.iter().map(|c| c.words.clone()).collect();
                guard.commands.extend(
                    written(added)
                        .take(MAX_GUARDED_COMMANDS)
                        .filter_map(|c| GuardedCommand::parse(c, GuardSource::Workspace).ok())
                        .filter(|command| kept.insert(command.words.clone())),
                );
            }
        }
        guard
    }

    /// The commands, in the order they were added (every host's first).
    pub fn commands(&self) -> &[GuardedCommand] {
        &self.commands
    }

    fn add_all(&mut self, commands: &[&str], source: GuardSource) {
        for command in commands {
            let command = GuardedCommand::parse(command, source)
                .expect("the shipped guarded commands are well written");
            self.add(command);
        }
    }

    fn add(&mut self, command: GuardedCommand) {
        if !self.commands.iter().any(|kept| kept.words == command.words) {
            self.commands.push(command);
        }
    }

    /// The guarded command `line` runs, if it runs one (see the module for
    /// how a line is read).
    pub fn matching(&self, line: &str) -> Option<&GuardedCommand> {
        let line = line.to_lowercase();
        parts(&line).into_iter().find_map(|(part, piped)| {
            // Most parts end here, before anything is allocated for them.
            let first = bare(part.split_whitespace().next()?);
            if wrapper(first).is_none()
                && !self
                    .commands
                    .iter()
                    .any(|command| command.words[0].full.starts_with(first))
            {
                return None;
            }
            commands_in(part, &mut |words| {
                let mut matching = self
                    .commands
                    .iter()
                    .filter(|command| command.matches(words, part))
                    .peekable();
                matching.peek()?;
                let left_alone = left_alone(words, piped);
                matching.find(|command| command.source == GuardSource::Workspace || !left_alone)
            })
        })
    }

    /// The first command that the characters of `typed` could spell in its
    /// shortest form, whatever their order and however often each is used:
    /// what a line could run once its cursor moved, when nobody can say
    /// where the letters went. A command of more than one word needs a
    /// blank too. With a tab in it, a word guarded in full needs only the
    /// letters from which a tab may complete it ([`Word::completed_from`]).
    pub(crate) fn spelled_with(&self, typed: &str) -> Option<&GuardedCommand> {
        let letters: HashSet<char> = typed.to_lowercase().chars().collect();
        let blank = letters.iter().any(|letter| letter.is_whitespace());
        let tab = letters.contains(&'\t');
        self.commands.iter().find(|command| {
            let mut least = command.words.iter().flat_map(|word| {
                let completed = tab && word.least == word.full;
                word.least.chars().take(if completed {
                    COMPLETED_FROM
                } else {
                    usize::MAX
                })
            });
            let numbers = letters.iter().any(char::is_ascii_digit)
                || !command.words.iter().any(|word| word.number);
            (blank || command.words.len() == 1)
                && numbers
                && least.all(|letter| letters.contains(&letter))
        })
    }

    /// Each of `lines` that runs a guarded command, numbered from 1 in the
    /// order given. A line with control characters in it is read as the
    /// device may run it ([`readings`], #375): `^U` (or `^C`) then
    /// `reload` runs `reload`. So is one with a `?` (#446): `reload?` runs
    /// `reload`, and one with a tab inside a word (#462). The hit then
    /// names the line as the first reading that matches has it, those
    /// without the `?` before the line as written, with no control
    /// character in it.
    pub fn check<'a>(&self, lines: impl IntoIterator<Item = &'a str>) -> Vec<GuardHit> {
        lines
            .into_iter()
            .enumerate()
            .filter_map(|(index, line)| {
                let (read, command) = self
                    .first_match(line)
                    .or_else(|| self.first_match_without_tabs(line))?;
                // Named with no control character in it (the raw line may
                // be the reading that matched).
                let named: String = read
                    .chars()
                    .map(|c| if crate::paste::is_control(c) { ' ' } else { c })
                    .collect();
                Some(GuardHit {
                    number: index + 1,
                    line: named.trim().to_string(),
                    command: command.command.clone(),
                    source: command.source,
                    note: command.note(),
                })
            })
            .collect()
    }

    /// The first of the [`readings`] of `line` that runs a guarded command,
    /// and the command.
    fn first_match(&self, line: &str) -> Option<(String, &GuardedCommand)> {
        readings(line, &mut |read| {
            Some((read.to_string(), self.matching(read)?))
        })
    }

    /// [`Self::first_match`] of `line` without its tabs (#462), if it has
    /// any inside: tabs around it (an indented configuration) join nothing.
    /// They are taken out before the line is read, as a tab that completed
    /// nothing never was in the line. So a line with tabs is read twice,
    /// however many it has, and once more only when all of them taken out
    /// make a guarded command: then with those kept that come after a
    /// command that is left alone ([`without_tabs`]). Never in a line with
    /// a control character, which may rub that command out or begin
    /// another one after it.
    fn first_match_without_tabs(&self, line: &str) -> Option<(String, &GuardedCommand)> {
        if !line.trim().contains('\t') {
            return None;
        }
        let hit = self.first_match(&line.replace('\t', ""))?;
        if line.chars().any(crate::paste::is_control) {
            return Some(hit);
        }
        self.first_match(&without_tabs(line))
    }
}

/// The longest start of a line, in bytes, in which [`without_tabs`] looks
/// for a command that is left alone, so that a long line with many tabs is
/// not read again for each. Past it a tab is taken out, which only asks.
const LEFT_ALONE_WITHIN: usize = 1000;

/// How many times [`without_tabs`] looks for such a command in one line.
/// Past them a tab is taken out too.
const LEFT_ALONE_LOOKS: usize = 64;

/// `line` with its tabs taken out, but for those after a command that is
/// left alone, which are blanks: `reload cancel`, a tab and a comment is
/// still `reload cancel`.
fn without_tabs(line: &str) -> String {
    let mut joined = String::with_capacity(line.len());
    let mut looks = 0;
    // Whether what is joined ends in such a command; `None` until looked.
    // Tabs in a row and blanks do not change it, so they need no new look.
    let mut left_alone = Some(false);
    for (index, piece) in line.split('\t').enumerate() {
        if index > 0 {
            let blank = *left_alone.get_or_insert_with(|| {
                looks += 1;
                looks <= LEFT_ALONE_LOOKS
                    && joined.len() <= LEFT_ALONE_WITHIN
                    && ends_left_alone(&joined)
            });
            if blank && !joined.ends_with(' ') {
                joined.push(' ');
            }
        }
        if !piece.trim().is_empty() {
            left_alone = None;
        }
        joined.push_str(piece);
    }
    joined
}

/// Whether the last command in `line` is left alone ([`left_alone`]),
/// whichever way it is read.
fn ends_left_alone(line: &str) -> bool {
    let line = line.to_lowercase();
    let Some((part, piped)) = parts(&line).pop() else {
        return false;
    };
    let mut any = false;
    let asks = commands_in(part, &mut |words| {
        any = true;
        (!left_alone(words, piped)).then_some(())
    });
    any && asks.is_none()
}

/// What `read` makes of the first of the ways a device may read `line` for
/// which it gives something. Its tabs are blanks here (without them:
/// [`CommandGuard::first_match_without_tabs`]). The ways are the
/// [`control_readings`], and, when the line has a `?` in it, the same with
/// every `?` removed (#446), since IOS shows help at a `?` and keeps it out
/// of the line. It is removed both from what is read and from the line
/// before it is read, as devices may differ in whether a control character
/// acts on the `?`: `reloadx?` and a backspace runs `reload` where the `?`
/// never was in the line. These come first, so that a hit names the line as
/// run. Last, what is left once a pager took its key ([`past_pager`]).
///
/// A reading that is left alone (`reload cancel`) does not take back a hit
/// of another: `reload ?cancel` asks, as a pager may take its `c`.
///
/// Each reading is made, looked at and dropped before the next, so a long
/// line is never held more than a few times over.
fn readings<T>(line: &str, read: &mut dyn FnMut(&str) -> Option<T>) -> Option<T> {
    if !line.contains('?') {
        return control_readings(line, read);
    }
    let without = |line: &str| line.replace('?', "");
    control_readings(line, &mut |reading| read(&without(reading)))
        .or_else(|| control_readings(&without(line), read))
        .or_else(|| control_readings(line, read))
        .or_else(|| control_readings(line, &mut |reading| read(&without(past_pager(reading)))))
}

/// What is left of `line` after each `?` that begins it, with the keys the
/// pager of its help takes: blanks (the next screens) and the one after
/// them, which ends it.
fn past_pager(line: &str) -> &str {
    let mut rest = line.trim_start();
    while let Some(after) = rest.strip_prefix('?') {
        let mut keys = after.trim_start().chars();
        keys.next();
        rest = keys.as_str().trim_start();
    }
    rest
}

/// How many bytes [`control_readings`] reads in all of what follows the
/// control characters of a line, before it reads only the first
/// [`AFTER_CONTROL`] after each: a line of ordinary length is read whole
/// after each, a file pasted by mistake (#470) in a fixed number of passes.
const AFTER_CONTROLS: usize = 256 * 1024;

/// How many bytes are always read after a control character: a command,
/// with words such as `sudo` and their options before it.
const AFTER_CONTROL: usize = 256;

/// The control characters that run the line as Enter does: `^O` in
/// readline, `^Z` in IOS configuration mode.
const RUNS_LINE: [char; 2] = ['\u{f}', '\u{1a}'];

/// What `read` makes of the first of the ways a device may take the
/// control characters in `line` (#375) for which it gives something. A line
/// with none is read as it is. One with some is read every way a command
/// line could take them, so that the guard sees what runs whichever way the
/// device edits the line:
///
/// - as it is (vertical tab and form feed separate words, as blanks do);
/// - each control character as a blank;
/// - [`edited`];
/// - each control character dropped and nothing else (a device that takes
///   them as nothing);
/// - each line that `^O` and `^Z` run, [`edited`] (#470: `x`, `^O`,
///   `reload`, `^O`, `y`);
/// - what follows each control character, the rest dropped (a device on
///   which it ends or clears the line, Escape included), in a very long
///   line only its beginning ([`AFTER_CONTROLS`]);
/// - each piece between two control characters.
///
/// What cannot be read (keys that move the cursor, then text typed in
/// the middle) is not caught here: the guard's limits say so.
fn control_readings<T>(line: &str, read: &mut dyn FnMut(&str) -> Option<T>) -> Option<T> {
    let control = crate::paste::is_control;
    if !line.contains(control) {
        return read(line);
    }
    let dropped = line.replace(control, "");
    let whole = read(line)
        .or_else(|| read(&line.replace(control, " ")))
        .or_else(|| edited(line, &[]).iter().find_map(|line| read(line)))
        .or_else(|| read(&dropped))
        .or_else(|| {
            let ran = line.contains(RUNS_LINE).then(|| edited(line, &RUNS_LINE))?;
            ran.iter().find_map(|line| read(line))
        });
    if whole.is_some() {
        return whole;
    }
    // Text that comes again and again in a line is read once.
    let mut seen = HashSet::new();
    let mut at = 0;
    let mut budget = AFTER_CONTROLS;
    for piece in line.split_inclusive(control) {
        let Some(last) = piece.chars().next_back().filter(|&c| control(c)) else {
            break;
        };
        at += piece.len() - last.len_utf8();
        let mut end = dropped.len().min(at + budget.max(AFTER_CONTROL));
        while !dropped.is_char_boundary(end) {
            end -= 1;
        }
        let rest = &dropped[at..end];
        budget = budget.saturating_sub(rest.len());
        if seen.insert(rest) {
            if let Some(found) = read(rest) {
                return Some(found);
            }
        }
    }
    line.split(control)
        .filter(|&piece| seen.insert(piece))
        .find_map(read)
}

/// `line` as a line editor leaves it: `^U` and `^C` drop what came before
/// them (kill the line, abandon it), `^H` and DEL rub out a character, `^W`
/// a word, Escape goes with the character after it (a meta key), any other
/// control character is dropped. One of `ends` ends the line and begins
/// another; without them there is one.
fn edited(line: &str, ends: &[char]) -> Vec<String> {
    let mut lines = Vec::new();
    let mut edited = String::new();
    let mut characters = line.chars();
    while let Some(c) = characters.next() {
        match c {
            c if ends.contains(&c) => lines.push(std::mem::take(&mut edited)),
            '\u{15}' | '\u{3}' => edited.clear(),
            '\u{8}' | '\u{7f}' => {
                edited.pop();
            }
            '\u{17}' => {
                let blank = [' ', '\t'];
                edited.truncate(edited.trim_end_matches(blank).len());
                edited.truncate(edited.rfind(blank).map_or(0, |at| at + 1));
            }
            '\u{1b}' => {
                characters.next();
            }
            c if crate::paste::is_control(c) => {}
            c => edited.push(c),
        }
    }
    lines.push(edited);
    lines
}

/// The parts of `line` cut at `;`, `&` and `|`, each with whether a single
/// `|` comes before it (an output filter or a shell pipe; `||` is not).
fn parts(line: &str) -> Vec<(&str, bool)> {
    let mut parts = Vec::new();
    let mut start = 0;
    let mut piped = false;
    let bytes = line.as_bytes();
    let mut at = 0;
    while at < bytes.len() {
        let next_piped = match bytes[at] {
            b';' | b'&' => false,
            b'|' if bytes.get(at + 1) == Some(&b'|') => {
                parts.push((&line[start..at], piped));
                at += 2;
                start = at;
                piped = false;
                continue;
            }
            b'|' => true,
            _ => {
                at += 1;
                continue;
            }
        };
        parts.push((&line[start..at], piped));
        at += 1;
        start = at;
        piped = next_piped;
    }
    parts.push((&line[start..], piped));
    parts
}

/// [`Word::takes`] for a word of the app's own lists (well written, in
/// lower case), with nothing allocated: it is asked for every word that
/// runs another command, however long a line of them is.
fn takes(word: &str, given: &str) -> bool {
    let (least, rest) = word.split_once('[').unwrap_or((word, ""));
    given
        .strip_prefix(least)
        .is_some_and(|more| rest.trim_end_matches(']').starts_with(more))
}

/// `word` without a leading `\` and its path.
fn bare(word: &str) -> &str {
    let word = word.trim_start_matches('\\');
    word.rsplit('/').next().unwrap_or(word)
}

/// Which of [`RUNS_ANOTHER`] `word`, [`bare`], is.
fn wrapper(word: &str) -> Option<usize> {
    RUNS_ANOTHER.iter().position(|wrapper| takes(wrapper, word))
}

/// What a word after one of [`RUNS_ANOTHER`] may be: an option or a setting
/// on its own (`alone`), or one whose value is the next word (`value`).
/// Neither: the command begins at it. Both when nobody can say, as a line
/// is read in lower case (`sudo -H` has no value, `sudo -h` has one) and
/// systems differ.
#[derive(Clone, Copy, PartialEq, Eq)]
struct Opt {
    alone: bool,
    value: bool,
}

impl Opt {
    const COMMAND: Self = Self::new(false, false);
    const ALONE: Self = Self::new(true, false);
    const VALUE: Self = Self::new(false, true);
    const EITHER: Self = Self::new(true, true);

    const fn new(alone: bool, value: bool) -> Self {
        Self { alone, value }
    }

    /// What `word` is after `wrapper`.
    fn read(wrapper: &str, word: &str) -> Self {
        // The letters that take a value in either case, and those that take
        // none in either.
        let (values, flags) = match wrapper {
            "sudo" => ("ugrt", "beiklnsv"),
            "env" => ("uc", "i0v"),
            "exec" => ("a", "cl"),
            "bash" => ("o", "abcefhiklmnprstuvx"),
            // The others have no option with a value.
            _ if word.starts_with('-') => return Self::ALONE,
            _ => return Self::COMMAND,
        };
        let Some(option) = word.strip_prefix('-') else {
            let setting = matches!(wrapper, "sudo" | "env") && word.contains('=');
            return if setting { Self::ALONE } else { Self::COMMAND };
        };
        if let Some(long) = option.strip_prefix('-') {
            return if long.is_empty() || long.contains('=') {
                Self::ALONE
            } else {
                Self::EITHER
            };
        }
        // Letters in one word: the first that takes a value has the rest of
        // the word as its value, or the next word if it is the last.
        let mut letters = option.chars().peekable();
        while let Some(letter) = letters.next() {
            let last = letters.peek().is_none();
            if values.contains(letter) {
                return if last { Self::VALUE } else { Self::ALONE };
            }
            if last && !flags.contains(letter) {
                return Self::EITHER;
            }
        }
        Self::ALONE
    }
}

/// What `look` makes of the first command that `part` (lower case) may run
/// for which it gives something: the words from the command on, without what
/// the module says is dropped. There is more than one where an option may or
/// may not take the word after it ([`Opt`]).
///
/// All the ways to read the options are followed at once, word by word, as
/// a line can hold any number of words that run another.
fn commands_in<T>(part: &str, look: &mut dyn FnMut(&[&str]) -> Option<T>) -> Option<T> {
    // What a word may be, a bit each: an option of the wrapper with that
    // place in the list, or a command.
    const COMMAND: u16 = 1 << RUNS_ANOTHER.len();
    let mut words: Vec<&str> = part.split_whitespace().collect();
    let (mut now, mut next) = (COMMAND, 0);
    for at in 0..words.len() {
        let mut after = 0;
        let last = at + 1 == words.len();
        if last && now | next != 0 {
            // A wrapper's last word is never its option.
            now = COMMAND;
        }
        let word = words[at];
        for (place, wrapper) in RUNS_ANOTHER.iter().enumerate() {
            let options = 1 << place;
            if now & options == 0 {
                continue;
            }
            let option = Opt::read(wrapper, word);
            if option == Opt::COMMAND {
                now |= COMMAND;
            }
            if option.alone {
                next |= options;
            }
            if option.value {
                after |= options;
            }
        }
        if now & COMMAND != 0 {
            let first = bare(word);
            match wrapper(first).filter(|_| !last) {
                Some(place) => next |= 1 << place,
                // `/` alone: no command to find.
                None if first.is_empty() => {}
                None => {
                    words[at] = first;
                    let found = if first == "systemctl" {
                        look(&without_options(&words[at..]))
                    } else {
                        look(&words[at..])
                    };
                    if found.is_some() {
                        return found;
                    }
                    // It may be an option in another reading.
                    words[at] = word;
                }
            }
        }
        (now, next) = (next, after);
    }
    None
}

/// How many words of a command are looked at: more than a guarded command
/// has ([`MAX_GUARDED_COMMAND_BYTES`]). A line may be read from many of its
/// words, and is not gone through whole from each.
const WORDS_LOOKED_AT: usize = 256;

/// The first words of a `systemctl` command without its options.
fn without_options<'a>(words: &[&'a str]) -> Vec<&'a str> {
    let mut first = true;
    words
        .iter()
        .copied()
        .filter(|word| std::mem::take(&mut first) || !word.starts_with('-'))
        .take(WORDS_LOOKED_AT)
        .collect()
}

/// Whether `words` begin as one of the app's guarded commands but do not
/// take a device down: see the module.
fn left_alone(words: &[&str], piped: bool) -> bool {
    let Some(first) = words.first() else {
        return false;
    };
    let soft_reset = || {
        words
            .windows(2)
            .take(WORDS_LOOKED_AT)
            .any(|pair| pair[1] == "soft" && pair[0] != "vrf")
    };
    (piped && takes("form[at]", first))
        || (takes("c[lear]", first) && soft_reset())
        || NOT_GUARDED.iter().any(|command| {
            GuardedCommand::parse(command, GuardSource::Everywhere).is_ok_and(|command| {
                command.words.len() <= words.len()
                    && command
                        .words
                        .iter()
                        .zip(words)
                        .all(|(word, given)| word.takes(given))
            })
        })
}

/// Whether lines that match (`hits`) ask on a host in `environment`: on
/// production always; elsewhere when the user's preference
/// ([`crate::preferences::Preferences::guard_outside_production`]) says so.
pub fn asks(hits: &[GuardHit], environment: Option<Environment>, outside_production: bool) -> bool {
    !hits.is_empty() && (environment == Some(Environment::Production) || outside_production)
}

type Characters = std::collections::HashSet<char>;

/// What is typed into one line whose cursor a key may move: the pieces
/// between such keys. Each is on the line as typed, unless a later one went
/// in between two of its characters.
#[derive(Debug, Default)]
pub(crate) struct Pieces {
    characters: Characters,
    /// Two that follow each other in a piece.
    pairs: std::collections::HashSet<(char, char)>,
    /// What a piece begins with, and what it ends with.
    first: Characters,
    last: Characters,
    /// What a word begins with in a piece, and what it ends with.
    begins: Characters,
    ends: Characters,
}

impl Pieces {
    /// Adds `piece`, of whose beginning up to `taken` characters may be
    /// missing on the line.
    pub(crate) fn add(&mut self, piece: &str, taken: usize) {
        let piece: Vec<char> = piece.to_lowercase().chars().collect();
        for (at, &c) in piece.iter().enumerate() {
            self.characters.insert(c);
            if at <= taken {
                self.first.insert(c);
            }
            if at <= taken || !piece[at - 1].is_alphanumeric() {
                self.begins.insert(c);
            }
            match piece.get(at + 1) {
                Some(&next) => {
                    self.pairs.insert((c, next));
                    if !next.is_alphanumeric() {
                        self.ends.insert(c);
                    }
                }
                None => {
                    self.last.insert(c);
                    self.ends.insert(c);
                }
            }
        }
    }

    /// Whether `next` could come right after `c` on the line: it does in a
    /// piece, or one of them is where a piece was put in, which then ends
    /// with `c` or begins with `next`.
    fn joins(&self, c: char, next: char) -> bool {
        self.pairs.contains(&(c, next))
            || self.last.contains(&c) && self.characters.contains(&next)
            || self.first.contains(&next) && self.characters.contains(&c)
    }

    /// Whether `word`, or a short form of it, could stand on the line.
    fn hold(&self, word: &Word) -> bool {
        // A piece that ends (or begins) with a blank or a mark, put in
        // before (or after) a letter, makes a word begin (or end) there.
        let mark = |edges: &Characters| edges.iter().any(|c| !c.is_alphanumeric());
        if word.number {
            let digit = |among: &Characters| among.iter().any(char::is_ascii_digit);
            return digit(&self.begins) || (digit(&self.characters) && mark(&self.last));
        }
        let letters: Vec<char> = word.full.chars().collect();
        let Some(first) = letters.first() else {
            return true;
        };
        let begins = self.begins.contains(first) || mark(&self.last);
        let ends = |c| self.ends.contains(c) || mark(&self.first);
        let least = word.least.chars().count();
        // How many of its letters could follow each other.
        let joined = letters
            .windows(2)
            .take_while(|two| self.joins(two[0], two[1]))
            .count()
            + 1;
        self.characters.contains(first)
            && begins
            && (least..=joined).any(|length| ends(&letters[length - 1]))
    }
}

impl CommandGuard {
    /// The first command whose words could each stand on a line made of
    /// `pieces`, wherever each piece went in.
    pub(crate) fn put_together(&self, pieces: &Pieces) -> Option<&GuardedCommand> {
        self.commands
            .iter()
            .find(|command| command.words.iter().all(|word| pieces.hold(word)))
    }
}
