//! Paste safety: what a paste (or a snippet, sent the same way) needs before
//! it reaches a device.
//!
//! A paste with a line break in it is what runs something on a device, so it
//! waits for the user to confirm it, seeing the text and how many lines it
//! has. On a production host any line break asks, a trailing one included,
//! whatever the preferences say. Elsewhere the user decides, with two
//! preferences ([`PasteRules`]): more than one line, and a single line that
//! ends with its line break. In a multi-send group of several sessions any
//! line break asks under the first one. A paste with control characters
//! (an escape sequence, a backspace) asks on every host, shown with visible
//! marks, and the bracketed-paste end marker is taken out of it; but not
//! the text of a key the user mapped, for the C0 controls they wrote in it
//! (#375, `plan_mapped_paste`). The text is
//! sent line by line, each line with its own line break, with an optional delay
//! between lines for slow devices (the inherited `paste_line_delay` setting).
//!
//! A line that runs a command the command guard knows (`reload`, `write
//! erase`: [`crate::guard`], #120) asks too, naming the line: on a
//! production host always, elsewhere as the user's preference says
//! ([`PasteRules::guard_outside_production`]). It is the same question as
//! the paste's own, never a second one, and the plan's token is not good
//! until it is answered (#116). Only a line sent with its line break counts:
//! the last line of a paste without one runs nothing until the user types
//! Enter, and typed keys are out of the guard's reach.
//!
//! The environment a host is marked as (production, staging, lab) also gives
//! its sessions their tab and border colour; the interface draws them from
//! [`PasteSafety::environment`].

use serde::{Deserialize, Serialize};

use crate::guard::{CommandGuard, GuardHit};
use crate::workspace::{EffectiveSettings, Encoding, Environment};

mod gate;
mod wait;

pub use wait::{LineWait, PasteWaits};

pub use gate::{
    is_mouse_report, is_typing, sent_as_pasted, sent_as_pasted_in, GatedGroupPastePlan,
    GatedPastePlan, PasteGate, PasteRefused, PasteToken, SessionNow, MAX_TYPED_BYTES,
    PASTE_TOKEN_LIFETIME,
};

/// The longest delay between pasted lines, in milliseconds.
pub const MAX_PASTE_LINE_DELAY_MS: u32 = 10_000;

/// The longest a paste waits for the device's prompt after a line, in
/// seconds (the inherited `paste_wait_prompt` setting, #115).
pub const MAX_PASTE_WAIT_PROMPT_SECS: u32 = 3_600;

/// What applies to pastes into one session: its host's resolved
/// environment and paste line delay. The default (no environment, no delay)
/// is for sessions without an inventory host, such as quick connects.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PasteSafety {
    pub environment: Option<Environment>,
    /// Milliseconds to wait after each pasted line before the next one.
    pub line_delay_ms: u32,
    /// Seconds a paste waits for the device's prompt after a line before it
    /// stops, the line delay being the least wait; 0: it does not wait for
    /// the prompt (#115).
    #[serde(default)]
    pub wait_prompt_secs: u32,
    // A confirmation token for a paste (#116) is a digest over what will be
    // sent, so it must be taken after this encoding step: the paste is
    // refused before it, and what is confirmed is what goes out.
    /// How the device takes characters: a paste with a character it cannot
    /// hold is refused, not sent with a `?` (the help key) in its place.
    pub encoding: Encoding,
}

impl PasteSafety {
    /// From a host's (or folder's) resolved settings.
    pub fn of(settings: &EffectiveSettings) -> Self {
        Self {
            environment: settings.environment.as_ref().map(|e| e.value),
            line_delay_ms: settings.paste_line_delay.value,
            wait_prompt_secs: settings.paste_wait_prompt.value,
            encoding: settings.encoding.value,
        }
    }

    /// Whether a multi-line paste asks even with the confirmation turned
    /// off: on production hosts it cannot be turned off.
    pub fn always_confirms(&self) -> bool {
        self.environment == Some(Environment::Production)
    }

    /// Whether a session with this safety is confirmed by the user before
    /// it joins the multi-send group: production ones, whatever the paste
    /// preference (joining is not a paste).
    pub fn confirms_joining(&self) -> bool {
        self.always_confirms()
    }
}

/// What the user's preferences say about confirming a paste
/// ([`crate::preferences::Preferences::confirm_multi_line_paste`] and
/// [`crate::preferences::Preferences::confirm_line_break_paste`]).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct PasteRules {
    /// A paste of more than one line asks (in a multi-send group of
    /// several sessions: a paste with a line break anywhere asks).
    pub confirm_multi_line: bool,
    /// A single line that ends with its line break asks.
    pub confirm_line_break: bool,
    /// A line the command guard knows asks on a host that is not marked
    /// production (#120); on production it always asks.
    pub guard_outside_production: bool,
}

impl PasteRules {
    /// Every question turned off: only production hosts and control
    /// characters still ask.
    pub const OFF: PasteRules = PasteRules {
        confirm_multi_line: false,
        confirm_line_break: false,
        guard_outside_production: false,
    };
}

impl Default for PasteRules {
    fn default() -> Self {
        Self {
            confirm_multi_line: true,
            confirm_line_break: false,
            guard_outside_production: true,
        }
    }
}

/// How a paste goes out.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct PastePlan {
    /// The text split into lines, each with its own line break (`\r\n`,
    /// `\n` or `\r`, as pasted); the last one may have none. The
    /// bracketed-paste end marker is not in them.
    pub lines: Vec<String>,
    /// Whether the user must confirm it, shown the text, before any line
    /// is sent.
    pub confirm: bool,
    /// Milliseconds to wait between two lines.
    pub line_delay_ms: u32,
    /// Seconds to wait for the device's prompt after each line before the
    /// next goes, at most; 0: do not wait for it (#115). The interface asks
    /// the core to wait ([`PasteWaits`]) and shows how far the paste got.
    pub wait_prompt_secs: u32,
    /// The text as the question shows it: control characters as marks
    /// (`^[`, `^H`, `^?`), everything else as sent.
    pub shown: String,
    /// The paste holds control characters other than tab and line breaks.
    pub controls: bool,
    /// The lines that hold them, each with them named (the first
    /// [`MAX_CONTROL_LINES`]): the question says which and where, so a
    /// long paste cannot hide them below what fits (#255).
    pub control_lines: Vec<ControlLine>,
    /// How many lines hold them, however many.
    pub control_line_count: usize,
    /// The bracketed-paste end marker was in the text and is not sent.
    pub marker_removed: bool,
    // (See the note at `PasteSafety::encoding`: the decision is the core's, the
    // interface only shows it.)
    /// The characters the device's encoding cannot hold, each once, in the
    /// order they appear. When there are any the paste is refused whole
    /// (they would go out as `?`), whatever the user answers.
    pub unencodable: String,
    /// The same characters as the user can read them: a letter, a digit or
    /// a currency sign with its code (`€ (U+20AC)`), anything else by its
    /// code alone (`U+200B`), so an invisible, right-to-left or control
    /// character is named, never drawn or written to a terminal.
    pub unencodable_shown: String,
    /// The lines that run a command the command guard knows (#120), sent
    /// with their line break, each with the command it matched. When the
    /// guard asks ([`crate::guard::asks`]) the plan is confirmed, and the
    /// question names them.
    pub guarded: Vec<GuardHit>,
    /// The text is the user's own mapping of a key (#374, #375,
    /// [`crate::keymap::MappedPaste`]): the control characters they wrote
    /// in it do not ask by themselves, and the terminal sends its lines
    /// without the bracketed-paste markers, as typed keys, so that a CLI
    /// with bracketed paste on runs the line.
    pub mapped_key: bool,
}

/// How many of the lines holding control characters a plan names.
pub const MAX_CONTROL_LINES: usize = 20;

/// A line of a paste that holds characters the question asks about.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ControlLine {
    /// Which line, from 1 (as [`PastePlan::lines`] and [`PastePlan::shown`]
    /// count them).
    pub number: usize,
    /// Each character once, in the order they appear, named and never
    /// drawn: `^[ (U+001B)`, `U+202E`; a carriage return that is not part
    /// of a CRLF as `^M (U+000D)`.
    pub characters: Vec<String>,
}

/// The lines of `lines` that hold control characters, the first
/// [`MAX_CONTROL_LINES`] of them, and how many do.
fn control_lines(lines: &[String]) -> (Vec<ControlLine>, usize) {
    let mut listed = Vec::new();
    let mut count = 0;
    for (index, line) in lines.iter().enumerate() {
        let body = line
            .strip_suffix("\r\n")
            .or_else(|| line.strip_suffix('\n'))
            .unwrap_or(line);
        // A lone CR ends its line (`paste_lines`).
        let (body, lone_return) = match body.strip_suffix('\r') {
            Some(body) => (body, true),
            None => (body, false),
        };
        let mut characters: Vec<String> = control_characters(body, false)
            .chars()
            .map(|c| named_controls(&c.to_string()))
            .collect();
        if lone_return {
            characters.push("^M (U+000D)".to_string());
        }
        if characters.is_empty() {
            continue;
        }
        count += 1;
        if listed.len() < MAX_CONTROL_LINES {
            listed.push(ControlLine {
                number: index + 1,
                characters,
            });
        }
    }
    (listed, count)
}

impl PastePlan {
    /// Whether any line ends with a line break.
    pub fn has_line_break(&self) -> bool {
        self.lines.iter().any(|line| ends_with_break(line))
    }
}

/// How `text` is pasted into a session with `safety`, guarded by what
/// every host guards ([`CommandGuard::everywhere`]): see
/// [`plan_guarded_paste`].
pub fn plan_paste(text: &str, safety: &PasteSafety, rules: PasteRules) -> PastePlan {
    plan_guarded_paste(text, safety, rules, &CommandGuard::everywhere())
}

/// How `text` is pasted into a session with `safety` and `guard`. It asks
/// when it holds control characters; on a production host when it holds a
/// line break; else when it has more than one line (`confirm_multi_line`)
/// or a line break (`confirm_line_break`); and when a line sent with its
/// line break runs a guarded command, on production always, elsewhere
/// under `guard_outside_production`. A line with no line break goes in at
/// once: it runs nothing.
pub fn plan_guarded_paste(
    text: &str,
    safety: &PasteSafety,
    rules: PasteRules,
    guard: &CommandGuard,
) -> PastePlan {
    plan_text(text, safety, rules, guard, false)
}

/// How the text of a key the user mapped (#375) is pasted: as
/// [`plan_guarded_paste`], but a control character the user wrote in the
/// mapping (C0, such as `^U` or Escape, and DEL) does not ask by itself
/// outside production, as the user wrote them as they wrote its Enter.
/// Keypad Enter (`ESC O M`) is a line break like any ([`ENTER`]). Every other
/// question stands: production, the line-break and multi-line preferences, the
/// command guard (which reads each line as the device would run it, a
/// `^U` before `reload` included: [`CommandGuard::check`]), characters
/// that cannot be seen or reorder text (zero-width, bidirectional, C1),
/// and a bracketed-paste end marker taken out.
pub(crate) fn plan_mapped_paste(
    text: &str,
    safety: &PasteSafety,
    rules: PasteRules,
    guard: &CommandGuard,
) -> PastePlan {
    plan_text(text, safety, rules, guard, true)
}

fn plan_text(
    text: &str,
    safety: &PasteSafety,
    rules: PasteRules,
    guard: &CommandGuard,
    mapped_key: bool,
) -> PastePlan {
    let (clean, marker_removed) = without_paste_end(text);
    let controls = has_controls(text) || has_lone_return(&clean);
    // What asks of the controls: for a mapped key only what the user could
    // not have meant to write in it (or a lone CR, which `as_pasted` never
    // leaves), and a marker taken out of it. Never on production: a C0 key
    // can run a line there (`^Z` in IOS configuration mode, `^O` in
    // readline), so every control asks as in any paste (#375 review).
    let controls_ask = if mapped_key && !safety.always_confirms() {
        text.chars()
            .any(|c| is_control(c) && !written_in_a_mapping(c))
            || has_lone_return(&clean)
            || marker_removed
    } else {
        controls
    };
    let mut plan = PastePlan {
        lines: paste_lines(&clean),
        confirm: false,
        line_delay_ms: safety.line_delay_ms.min(MAX_PASTE_LINE_DELAY_MS),
        wait_prompt_secs: safety.wait_prompt_secs.min(MAX_PASTE_WAIT_PROMPT_SECS),
        shown: shown(&clean),
        controls,
        control_lines: Vec::new(),
        control_line_count: 0,
        marker_removed,
        unencodable: safety.encoding.unencodable(&clean),
        unencodable_shown: String::new(),
        guarded: Vec::new(),
        mapped_key,
    };
    plan.unencodable_shown = shown_characters(&plan.unencodable);
    (plan.control_lines, plan.control_line_count) = control_lines(&plan.lines);
    // Each line as the guard reads it: without its Enter (keypad Enter
    // would otherwise be read as text). A line sent with its Enter counts;
    // so does one with a control character in it, which may run it
    // without one (`^O` in readline, `^Z` in IOS configuration mode).
    plan.guarded = guard
        .check(plan.lines.iter().map(|line| without_enter(line)))
        .into_iter()
        .filter(|hit| {
            let line = &plan.lines[hit.number - 1];
            ends_with_break(line) || line.chars().any(is_control)
        })
        .collect();
    let line_break = plan.has_line_break();
    plan.confirm = controls_ask
        || (line_break && (safety.always_confirms() || rules.confirm_line_break))
        || (plan.lines.len() > 1 && rules.confirm_multi_line)
        || crate::guard::asks(
            &plan.guarded,
            safety.environment,
            rules.guard_outside_production,
        );
    plan
}

/// A control character a user writes in a mapping with its escapes
/// (`^U`, `\e`, `\x7f`): C0 and DEL. Never one that cannot be seen or
/// that reorders text (zero-width, bidirectional, C1), which can come
/// into the field unseen.
fn written_in_a_mapping(character: char) -> bool {
    matches!(character, '\u{0}'..='\u{1f}' | '\u{7f}')
}

/// What a device takes as Enter (#375): CR LF, keypad Enter in application
/// mode (`ESC O M`), CR and LF, longest first. The one definition the
/// keymap ([`crate::keymap::typed_chunks`]), typing ([`is_typing`]) and a
/// paste's lines ([`paste_lines`]) share.
pub const ENTER: &[&str] = &["\r\n", "\x1bOM", "\r", "\n"];

/// The Enter `text` begins with, if it begins with one.
pub(crate) fn enter_at(text: &str) -> Option<&'static str> {
    ENTER.iter().copied().find(|enter| text.starts_with(enter))
}

fn ends_with_break(line: &str) -> bool {
    ENTER.iter().any(|enter| line.ends_with(enter))
}

/// `line` without the Enter it ends with.
fn without_enter(line: &str) -> &str {
    ENTER
        .iter()
        .find_map(|enter| line.strip_suffix(enter))
        .unwrap_or(line)
}

/// Characters the user cannot see, or that change what they see, which is
/// not what the device gets: C0 controls (escape, backspace, bell, NUL...)
/// but tab and the line breaks, DEL, C1 (the 8-bit CSI among them), and the
/// invisible format characters: zero-width ones, the byte order mark and the
/// bidirectional controls that reorder text on screen ("Trojan Source").
pub(crate) fn is_control(character: char) -> bool {
    (character.is_control() && !matches!(character, '\t' | '\n' | '\r'))
        || matches!(
            character,
            '\u{61c}'
                | '\u{200b}'..='\u{200f}'
                | '\u{202a}'..='\u{202e}'
                | '\u{2060}'..='\u{2064}'
                | '\u{2066}'..='\u{206f}'
                | '\u{feff}'
        )
}

fn has_controls(text: &str) -> bool {
    !control_characters(text, false).is_empty()
}

/// The characters of `text` a paste asks about ([`is_control`]), and a tab
/// too when `tab` says (a snippet's steps refuse one, #342: it completes a
/// word), each once, in the order they appear. A paste and a snippet's
/// steps share this rule.
pub(crate) fn control_characters(text: &str, tab: bool) -> String {
    let mut found = String::new();
    for character in text.chars() {
        if (is_control(character) || (tab && character == '\t')) && !found.contains(character) {
            found.push(character);
        }
    }
    found
}

/// `characters` (from [`control_characters`]) named for a message, never
/// drawn: a C0 control or DEL as its mark and code (`^U (U+0015)`,
/// `^? (U+007F)`), any other by its code alone (`U+200B`), separated by
/// spaces.
pub(crate) fn named_controls(characters: &str) -> String {
    characters
        .chars()
        .map(|c| match c as u32 {
            code @ 0..=0x1f => format!(
                "^{} (U+{code:04X})",
                char::from_u32(code + 64).unwrap_or('?')
            ),
            0x7f => "^? (U+007F)".to_string(),
            code => format!("U+{code:04X}"),
        })
        .collect::<Vec<_>>()
        .join(" ")
}

/// Whether `text` has a carriage return that is not followed by a line
/// feed: drawn on a line it hides what came before it, and the device takes
/// it as Enter.
fn has_lone_return(text: &str) -> bool {
    let bytes = text.as_bytes();
    bytes
        .iter()
        .enumerate()
        .any(|(index, &byte)| byte == b'\r' && bytes.get(index + 1) != Some(&b'\n'))
}

/// `text` without the bracketed-paste end marker (`ESC [ 201 ~`, or its
/// 8-bit form), which would end the terminal's bracket early: removing one
/// can join the pieces of another, so it goes on until none is left.
fn without_paste_end(text: &str) -> (String, bool) {
    let mut text = text.to_string();
    let mut removed = false;
    loop {
        let before = text.len();
        text = text.replace("\u{1b}[201~", "").replace("\u{9b}201~", "");
        if text.len() == before {
            return (text, removed);
        }
        removed = true;
    }
}

/// `characters` named for a message: each as `c (U+XXXX)` when it is a
/// letter, a digit or a currency sign, else as `U+XXXX` alone, separated by
/// spaces.
pub(crate) fn shown_characters(characters: &str) -> String {
    characters
        .chars()
        .map(|c| {
            if c.is_alphanumeric() || ('\u{20a0}'..='\u{20cf}').contains(&c) {
                format!("{c} (U+{:04X})", c as u32)
            } else {
                format!("U+{:04X}", c as u32)
            }
        })
        .collect::<Vec<_>>()
        .join(" ")
}

/// `text` for the question: each control character as `^` and the
/// character 64 above it (`^[`, `^H`; `^?` for DEL), the others of
/// [`is_control`] as `\u{..}`, and a carriage return that is not part of a
/// CRLF as `^M` and a line break, as the device takes it for one.
fn shown(text: &str) -> String {
    let mut shown = String::with_capacity(text.len());
    let mut characters = text.chars().peekable();
    while let Some(character) = characters.next() {
        match character {
            '\r' if characters.peek() == Some(&'\n') => shown.push('\r'),
            '\r' => shown.push_str("^M\n"),
            c if !is_control(c) => shown.push(c),
            '\u{7f}' => shown.push_str("^?"),
            c if (c as u32) < 0x20 => {
                shown.push('^');
                shown.push(char::from_u32(c as u32 + 64).unwrap_or('?'));
            }
            c => shown.push_str(&format!("\\u{{{:x}}}", c as u32)),
        }
    }
    shown
}

/// Whether a snippet's steps (#23) wait for the user's yes, shown what they
/// will do, before they run on a session with `safety`: as a paste of
/// several lines does (unless the user turned that off), and always on a
/// production host.
pub fn confirms_steps(safety: &PasteSafety, confirm_multi_line: bool) -> bool {
    confirm_multi_line || safety.always_confirms()
}

/// `text` split after each Enter ([`ENTER`]: `\r\n`, keypad Enter
/// `ESC O M`, `\n` or a lone `\r`), keeping the breaks; text after the last
/// break is a line of its own.
pub fn paste_lines(text: &str) -> Vec<String> {
    let mut lines = Vec::new();
    let mut start = 0;
    let mut index = 0;
    while index < text.len() {
        let Some(enter) = enter_at(&text[index..]) else {
            index += text[index..].chars().next().map_or(1, char::len_utf8);
            continue;
        };
        let end = index + enter.len();
        lines.push(text[start..end].to_string());
        start = end;
        index = end;
    }
    if start < text.len() {
        lines.push(text[start..].to_string());
    }
    lines
}

/// Which of the sessions `joining` (each an id of the caller's, with its
/// safety) must be confirmed before they join the multi-send group, in
/// their order. Adding a whole pane asks once, naming these.
pub fn confirm_joining<T: Clone>(joining: &[(T, PasteSafety)]) -> Vec<T> {
    joining
        .iter()
        .filter(|(_, safety)| safety.confirms_joining())
        .map(|(id, _)| id.clone())
        .collect()
}

/// How one paste (or snippet) goes out to every member of the multi-send
/// group: confirmed once for all of them, then each member's lines with its
/// own delay.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct GroupPastePlan {
    /// Each member's own plan, in the order the members were given.
    pub members: Vec<PastePlan>,
    /// Whether the user confirms it, once, before any member gets a line:
    /// if any member's own plan would ask.
    pub confirm: bool,
    /// The strictest member environment (production, then staging, then
    /// lab), for how the confirmation is presented.
    pub environment: Option<Environment>,
}

/// How a paste goes out to the group's `members`, each the text it is to
/// receive (the same for a paste; a snippet is filled per member) and its
/// safety, each guarded by what every host guards. See
/// [`plan_guarded_group_paste`].
pub fn plan_group_paste(members: &[(&str, PasteSafety)], rules: PasteRules) -> GroupPastePlan {
    let everywhere = CommandGuard::everywhere();
    let members: Vec<(&str, PasteSafety, &CommandGuard)> = members
        .iter()
        .map(|(text, safety)| (*text, *safety, &everywhere))
        .collect();
    plan_guarded_group_paste(&members, rules)
}

/// How a paste goes out to the group's `members`, each the text it is to
/// receive, its safety and its command guard. See [`plan_guarded_paste`]
/// for each member's own rules: the group asks once if any member would.
pub fn plan_guarded_group_paste(
    members: &[(&str, PasteSafety, &CommandGuard)],
    rules: PasteRules,
) -> GroupPastePlan {
    plan_group_text(members, rules, false)
}

/// [`plan_guarded_group_paste`] for the text of a key the user mapped, each
/// member's plan as `plan_mapped_paste` makes it.
fn plan_group_text(
    members: &[(&str, PasteSafety, &CommandGuard)],
    rules: PasteRules,
    mapped_key: bool,
) -> GroupPastePlan {
    let plans: Vec<PastePlan> = members
        .iter()
        .map(|(text, safety, guard)| plan_text(text, safety, rules, guard, mapped_key))
        .collect();
    // Several sessions at once: a line break anywhere runs on all of them,
    // and most imported hosts are not marked, so it asks under the
    // multi-line preference (production members ask in their own plan).
    let several = members.len() > 1;
    GroupPastePlan {
        confirm: plans.iter().any(|plan| plan.confirm)
            || (several && rules.confirm_multi_line && plans.iter().any(PastePlan::has_line_break)),
        environment: members
            .iter()
            .filter_map(|(_, safety, _)| safety.environment)
            .max_by_key(|&environment| strictness(environment)),
        members: plans,
    }
}

fn strictness(environment: Environment) -> u8 {
    match environment {
        Environment::Lab => 1,
        Environment::Staging => 2,
        Environment::Production => 3,
    }
}
