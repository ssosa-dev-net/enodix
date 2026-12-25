//! Saving a workspace file by changing only the lines that were edited
//! (#533).
//!
//! The app edits a file's values, and YAML values know nothing of the
//! comments, blank lines, quotes and line ends around them. Written anew
//! from its values, a file lost all of those. [`rewrite`] therefore takes
//! the file's text, finds where each value that differs stands in it
//! ([`outline`]) and changes the text there.
//!
//! The result is read back before it is used: if its values are not exactly
//! those wanted, the file is written anew after all. So a place judged wrong
//! can cost the layout, never a value. In both cases [`Rewrite::lost`] says
//! which comments the new text no longer has, and the caller asks.
//!
//! What stays and what goes:
//!
//! - A value that is changed keeps the comment after it, and its quotes.
//! - A key or list item that is removed takes its own lines with it, and so
//!   the comments in them. Comments and blank lines above it stay. A tag is
//!   its name: another one in its place is a new item, and does not get the
//!   comment that was about the first.
//! - A new key goes where [`super::set_key_in`] put it; a new list item is
//!   written in the list's own form.
//! - Keys keep the order they have in the file, but for the few mappings
//!   whose order says something ([`ORDERED`]).

use std::collections::{BTreeMap, HashMap, HashSet};
use std::ops::Range;

use serde_norway::{Mapping, Value};

use super::written::{self, scalar_text};
use super::{depth, TAGS};
use outline::{line_text_end, Kind, Node, Outline, Style};

pub(super) mod outline;

/// A byte order mark, which some Windows editors write.
const BYTE_ORDER_MARK: char = '\u{feff}';

/// The keys whose mapping is a list to the user: of the answers of a snippet
/// the first that fits is given, and custom fields show in their order.
const ORDERED: [&str; 3] = ["answer", "capture", "custom"];

/// The keys whose list is of names, each an item of its own: one in place of
/// another is not the other changed.
const NAMES: [&str; 2] = [TAGS, "other_names"];

/// Above this many comparisons a collection is not looked at item by item.
const MOST: usize = 1_000_000;

/// The new text of a file.
#[derive(Debug, PartialEq, Eq)]
pub(super) struct Rewrite {
    pub(super) text: String,
    /// The comments of the old text that are not in the new one.
    pub(super) lost: Vec<String>,
}

impl Rewrite {
    /// Whether the new text has any comment.
    pub(super) fn has_comments(&self) -> bool {
        Outline::of(without_mark(&self.text)).is_some_and(|new| !new.comments().is_empty())
    }
}

/// `text` without its byte order mark.
fn without_mark(text: &str) -> &str {
    text.strip_prefix(BYTE_ORDER_MARK).unwrap_or(text)
}

/// The text of a file that reads `text` now and shall hold `wanted`: `text`
/// with what differs changed in it, or, where that cannot be done, written
/// anew. Fails, saying why, if `text` cannot be read or `wanted` cannot be
/// written.
pub(super) fn rewrite(text: &str, wanted: &Mapping) -> Result<Rewrite, String> {
    let marked = text.starts_with(BYTE_ORDER_MARK);
    let text = without_mark(text);
    let original = super::parse_mapping(text)?;
    let outline = Outline::of(text).ok_or("its lines cannot be told apart")?;
    let line_end = if text.contains("\r\n") { "\r\n" } else { "\n" };
    let lost = |new: &str| {
        let after = Outline::of(new);
        lost(
            outline.comments(),
            after.map_or(Vec::new(), |new| new.comments()),
        )
    };
    let mut new = edited(text, &original, wanted, line_end).map(|new| (lost(&new), new));
    if new.as_ref().is_none_or(|(lost, _)| !lost.is_empty()) {
        // Lines can come below the last one once it has a line break.
        let ended = last_line_ended(text, &original, line_end)
            .and_then(|text| edited(&text, &original, wanted, line_end))
            .map(|new| (lost(&new), new));
        new = match (new, ended) {
            (Some(new), Some(ended)) if ended.0.len() >= new.0.len() => Some(new),
            (new, ended) => ended.or(new),
        };
    }
    let (lost, new) = match new {
        Some(new) => new,
        None => {
            let new = written::to_text(wanted)
                .map_err(|error| error.to_string())?
                .replace('\n', line_end);
            // What an alias stood for is written out in each place.
            if depth::nested_deeper_than(&new, depth::MAX_NESTING) {
                let most = depth::MAX_NESTING;
                return Err(format!("it would be nested deeper than {most} levels"));
            }
            (lost(&new), new)
        }
    };
    Ok(Rewrite {
        text: if marked {
            format!("{BYTE_ORDER_MARK}{new}")
        } else {
            new
        },
        lost,
    })
}

/// The comments of `before` that `after` lacks, each as often as it is gone.
fn lost(before: Vec<&str>, after: Vec<&str>) -> Vec<String> {
    let mut left: HashMap<&str, usize> = HashMap::new();
    for comment in after {
        *left.entry(comment).or_default() += 1;
    }
    before
        .into_iter()
        .filter(|comment| match left.get_mut(comment) {
            Some(count) if *count > 0 => {
                *count -= 1;
                false
            }
            _ => true,
        })
        .map(str::to_owned)
        .collect()
}

/// Whether `a` and `b` say the same: they are equal, and what is in
/// [`ORDERED`] is in the same order.
pub(super) fn same(a: &Mapping, b: &Mapping) -> bool {
    a == b && a.iter().all(|(key, a)| same_order(key, a, b.get(key)))
}

/// Whether `a` and `b`, which `key` holds, say the same.
fn same_value(key: &Value, a: &Value, b: &Value) -> bool {
    a == b && same_order(key, a, Some(b))
}

/// Whether the mappings in `a`, which `key` holds, are in the order of those
/// in `b`, which equals it, wherever that says something.
fn same_order(key: &Value, a: &Value, b: Option<&Value>) -> bool {
    match (a, b) {
        (Value::Mapping(a), Some(Value::Mapping(b))) => {
            (!is_in(&ORDERED, key) || a.keys().eq(b.keys()))
                && a.iter().all(|(key, a)| same_order(key, a, b.get(key)))
        }
        (Value::Sequence(a), Some(Value::Sequence(b))) => a
            .iter()
            .zip(b)
            .all(|(a, b)| same_order(&Value::Null, a, Some(b))),
        _ => true,
    }
}

/// Whether `key` is one of `keys`.
fn is_in(keys: &[&str], key: &Value) -> bool {
    key.as_str().is_some_and(|key| keys.contains(&key))
}

/// `text`, which holds `original`, changed to hold `wanted`; `None` where
/// that cannot be done.
fn edited(
    text: &str,
    original: &Mapping,
    wanted: &Mapping,
    line_end: &'static str,
) -> Option<String> {
    let outline = Outline::of(text)?;
    // The first way that gives the values wanted.
    let ways = [(true, false), (true, true), (false, false), (false, true)];
    ways.into_iter().find_map(|(tagged, quoted)| {
        let editor = Editor {
            text,
            line_end,
            tagged,
            quoted,
            edits: Vec::new(),
        };
        let result = editor.change(&outline, original, wanted)?;
        let read = super::parse_mapping(&result).ok()?;
        same(&read, wanted).then_some(result)
    })
}

/// `text` with a line break after its last line, which has none, so that
/// lines can come below it.
fn last_line_ended(text: &str, original: &Mapping, line_end: &str) -> Option<String> {
    if text.is_empty() || text.ends_with('\n') {
        return None;
    }
    let mut ended = format!("{text}{line_end}");
    if super::parse_mapping(&ended).as_ref() != Ok(original) {
        // The break became part of a text block: `|-` leaves it out.
        let block = Outline::of(text)?.last_block()?;
        let header = block..line_text_end(text, block);
        match text[header].split('#').next()?.find('+') {
            Some(keeps) => ended.replace_range(block + keeps..=block + keeps, "-"),
            None => ended.insert(block + 1, '-'),
        }
    }
    Some(ended)
}

/// The changes to make to a text.
struct Editor<'t> {
    text: &'t str,
    line_end: &'static str,
    /// A new value keeps the tag and the anchor (`!!str`, `&name`) of the one
    /// it takes the place of.
    tagged: bool,
    /// Text of several lines in place of another value is written on one
    /// line, in quotes: a comment below may be so far to the right that it
    /// would read as another of its lines.
    quoted: bool,
    /// The places to change, and what comes there instead. None overlap; of
    /// two insertions at one place, the first made comes first.
    edits: Vec<(Range<usize>, String)>,
}

/// Where an entry of a mapping, or an item of a list, stands: from its key or
/// its `-` to the end of its value.
struct Slot {
    start: usize,
    end: usize,
}

/// Where a mapping stands.
enum Within<'v> {
    /// It is the whole file.
    File,
    /// This key holds it, or a list does (`null`).
    Key(&'v Value),
}

/// What becomes of an entry of a collection.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Goes {
    /// It stays where it is.
    Not,
    /// It is removed.
    Away,
    /// It is taken to another place, with the comments right above it.
    Elsewhere,
}

impl Goes {
    fn unless(kept: bool) -> Self {
        if kept {
            Self::Not
        } else {
            Self::Away
        }
    }
}

/// An entry that comes into a collection.
struct New {
    /// Whole lines of the file's, or, between commas (`flow`), the entry
    /// alone.
    text: String,
    /// The comment that comes with an entry between commas that only moved,
    /// from the blanks before it.
    comment: String,
}

impl From<String> for New {
    fn from(text: String) -> Self {
        Self {
            text,
            comment: String::new(),
        }
    }
}

/// The entries that come, each group with the one that stays before it
/// (`None` at the start).
type Inserted = BTreeMap<Option<usize>, Vec<New>>;

impl Editor<'_> {
    /// The text that `wanted` gives, unless it is found out on the way that
    /// this cannot be done.
    fn change(mut self, outline: &Outline, original: &Mapping, wanted: &Mapping) -> Option<String> {
        match &outline.root {
            Some(Node {
                kind: Kind::Mapping { flow, entries },
                ..
            }) => self.mapping(entries, original, wanted, *flow, Within::File)?,
            // Nothing but comments: the values go below them. After a `---`
            // the parser finds a value left out.
            None => self.add_below(wanted)?,
            Some(node) if node.span.is_empty() => self.add_below(wanted)?,
            Some(_) => return None,
        }
        self.apply()
    }

    fn add_below(&mut self, wanted: &Mapping) -> Option<()> {
        let below = self.lines(wanted, 0)?;
        self.insert_lines(self.text.len(), below)
    }

    /// Changes a mapping. `None` where that cannot be done inside it, and
    /// where nothing of it stays unless it is the whole file.
    fn mapping(
        &mut self,
        entries: &[(Node, Node)],
        old: &Mapping,
        new: &Mapping,
        flow: bool,
        within: Within,
    ) -> Option<()> {
        let old: Vec<(&Value, &Value)> = old.iter().collect();
        let new: Vec<(&Value, &Value)> = new.iter().collect();
        if entries.len() != old.len() {
            return None;
        }
        let mut was = entries_were(&old, &new);
        if matches!(within, Within::Key(key) if is_in(&ORDERED, key)) {
            keep_ascending(&mut was);
        }
        let slots: Vec<Slot> = entries
            .iter()
            .map(|(key, value)| Slot {
                start: key.span.start,
                end: key.span.end.max(value.span.end),
            })
            .collect();
        let column = if flow { 0 } else { self.column(&slots)? };
        let mut kept = vec![false; old.len()];
        for ((new_key, new_value), was) in new.iter().zip(&was) {
            let Some(index) = *was else { continue };
            kept[index] = true;
            let (old_key, old_value) = old[index];
            let (key, value) = &entries[index];
            if old_key != *new_key {
                let text = self.one_line(key, new_key, flow)?;
                self.edits.push((key.span.clone(), text));
            }
            if same_value(new_key, old_value, new_value)
                || self.inside(new_key, value, old_value, new_value)
            {
                continue;
            }
            let colon = self.after_colon(key)?;
            self.replace(value, colon, new_value, flow, |editor| {
                let entry = Mapping::from_iter([("k".into(), (*new_value).clone())]);
                Some(editor.lines(&entry, column)?.split_off(column + "k:".len()))
            })?;
        }
        if !kept.contains(&true) && (flow || !matches!(within, Within::File)) {
            return None;
        }
        // An entry that only moved is taken as it is, its comments too.
        let mut goes: Vec<Goes> = kept.iter().map(|kept| Goes::unless(*kept)).collect();
        let mut moved: HashMap<&Value, usize> = (0..old.len())
            .filter(|&index| !kept[index])
            .map(|index| (old[index].0, index))
            .collect();
        let mut inserted = Inserted::new();
        let mut after = None;
        for ((key, value), was) in new.iter().zip(&was) {
            if was.is_some() {
                after = *was;
                continue;
            }
            let from = moved.remove(key).filter(|&index| {
                old[index].1 == *value && (flow || self.starts_line(slots[index].start))
            });
            let new = if let Some(from) = from {
                goes[from] = Goes::Elsewhere;
                self.moved(&slots, from, column, flow)
            } else if flow {
                format!("{}: {}", flow_text(key)?, flow_text(value)?).into()
            } else {
                let entry = Mapping::from_iter([((*key).clone(), (*value).clone())]);
                self.lines(&entry, column)?.into()
            };
            inserted.entry(after).or_default().push(new);
        }
        if flow {
            self.change_items(&slots, &kept, inserted)
        } else {
            self.change_lines(&slots, column, &goes, inserted)
        }
    }

    /// Changes a list, on the terms of [`Self::mapping`].
    fn sequence(
        &mut self,
        items: &[Node],
        start: usize,
        old: &[Value],
        new: &[Value],
        flow: bool,
        names: bool,
    ) -> Option<()> {
        if items.len() != old.len() {
            return None;
        }
        let was = items_were(old, new, names);
        let slots: Vec<Slot> = if flow {
            let slot = |item: &Node| Slot {
                start: item.span.start,
                end: item.span.end,
            };
            items.iter().map(slot).collect()
        } else {
            // The parser does not say where the dashes are: each is the
            // first thing after the item before it.
            let mut from = start;
            let mut slots = Vec::with_capacity(items.len());
            for item in items {
                let dash = self.next_text(from);
                if !self.text[dash..].starts_with('-') {
                    return None;
                }
                from = item.span.end.max(dash + 1);
                slots.push(Slot {
                    start: dash,
                    end: from,
                });
            }
            slots
        };
        let column = if flow { 0 } else { self.column(&slots)? };
        let mut kept = vec![false; old.len()];
        for (new, was) in new.iter().zip(&was) {
            let Some(index) = *was else { continue };
            kept[index] = true;
            let item = &items[index];
            if same_value(&Value::Null, &old[index], new)
                || self.inside(&Value::Null, item, &old[index], new)
            {
                continue;
            }
            let after = if flow {
                item.span.start
            } else {
                slots[index].start + 1
            };
            self.replace(item, after, new, flow, |editor| {
                Some(editor.item_lines(new, column)?.split_off(column + 1))
            })?;
        }
        if !kept.contains(&true) {
            return None;
        }
        // An item that only moved is taken as it is, its comments too.
        let mut goes: Vec<Goes> = kept.iter().map(|kept| Goes::unless(*kept)).collect();
        let mut moved: HashMap<&Value, Vec<usize>> = HashMap::new();
        for index in (0..old.len()).rev().filter(|&index| !kept[index]) {
            moved.entry(&old[index]).or_default().push(index);
        }
        let mut inserted = Inserted::new();
        let mut after = None;
        for (new, was) in new.iter().zip(&was) {
            if was.is_some() {
                after = *was;
                continue;
            }
            let from = moved.get_mut(new).and_then(Vec::pop);
            let from = from.filter(|&index| flow || self.starts_line(slots[index].start));
            let new = if let Some(from) = from {
                goes[from] = Goes::Elsewhere;
                self.moved(&slots, from, column, flow)
            } else if flow {
                flow_text(new)?.into()
            } else {
                self.item_lines(new, column)?.into()
            };
            inserted.entry(after).or_default().push(new);
        }
        if flow {
            self.change_items(&slots, &kept, inserted)
        } else {
            self.change_lines(&slots, column, &goes, inserted)
        }
    }

    /// The entry `index` of `slots`, to stand elsewhere in its collection.
    fn moved(&self, slots: &[Slot], index: usize, column: usize, flow: bool) -> New {
        let slot = &slots[index];
        if flow {
            let end = self.end_of_item(slot);
            let comment = if self.has_comment(slots, index, self.comma(slot)) {
                &self.text[end..line_text_end(self.text, end)]
            } else {
                ""
            };
            return New {
                text: self.text[slot.start..slot.end].to_owned(),
                comment: comment.trim_end().to_owned(),
            };
        }
        let lines = self.above(slots, index, column)..self.lines_of(slot, column).end;
        let mut lines = self.text[lines].to_owned();
        if !lines.ends_with('\n') {
            lines.push_str(self.line_end);
        }
        lines.into()
    }

    /// Where the comments start that stand right above the entry `index` of
    /// `slots`, in lines of their own. Those above the first entry may be
    /// about all of them: they are its own if another has some too.
    fn above(&self, slots: &[Slot], index: usize, column: usize) -> usize {
        let start = self.line_start(slots[index].start);
        let own = |index: usize| {
            let from = index
                .checked_sub(1)
                .map_or(0, |before| self.line_end(slots[before].end));
            let mut top = self.line_start(slots[index].start);
            while top > from {
                let line = self.line_start(top - 1);
                let text = &self.text[line..top];
                let words = text.trim_start_matches(' ');
                if !words.starts_with('#') || text.len() - words.len() != column {
                    break;
                }
                top = line;
            }
            top
        };
        if index > 0 {
            return own(index);
        }
        let others = (1..slots.len()).any(|index| own(index) < self.line_start(slots[index].start));
        if others {
            own(0)
        } else {
            start
        }
    }

    /// Changes `node`, which `key` holds, from inside, if it is a collection
    /// of which something stays. If not, nothing is changed and the answer is
    /// false.
    fn inside(&mut self, key: &Value, node: &Node, old: &Value, new: &Value) -> bool {
        let before = self.edits.len();
        let done = match (&node.kind, old, new) {
            (Kind::Mapping { flow, entries }, Value::Mapping(old), Value::Mapping(new)) => {
                self.mapping(entries, old, new, *flow, Within::Key(key))
            }
            (Kind::Sequence { flow, items }, Value::Sequence(old), Value::Sequence(new)) => {
                self.sequence(items, node.bare, old, new, *flow, is_in(&NAMES, key))
            }
            _ => None,
        };
        if done.is_none() {
            self.edits.truncate(before);
        }
        done.is_some()
    }

    /// Writes `new` in place of the value `node`. `after` is where the key's
    /// colon or the item's dash ends, and `lines` gives what comes there for
    /// a value that takes several lines.
    fn replace(
        &mut self,
        node: &Node,
        after: usize,
        new: &Value,
        flow: bool,
        lines: impl FnOnce(&Self) -> Option<String>,
    ) -> Option<()> {
        let mut end = node.span.end.max(after);
        if let Kind::Sequence { flow: false, .. } | Kind::Mapping { flow: false, .. } = node.kind {
            // The comments below it that are inside its last entry are of it.
            let slot = Slot {
                start: node.bare,
                end,
            };
            let column = node.bare - self.line_start(node.bare);
            let lines = &self.text[..self.lines_of(&slot, column).end];
            let lines = lines.strip_suffix('\n').unwrap_or(lines);
            end = end.max(lines.strip_suffix('\r').unwrap_or(lines).len());
        }
        let line = line_text_end(self.text, end);
        let named = if node.named > node.span.start {
            node.named
        } else {
            after
        };
        // The comment of the value stays with it: the one after it or, for a
        // value on lines of its own, the one in the line that announces it.
        let (in_lines, comment) = match node.kind {
            Kind::Sequence { flow: false, .. } | Kind::Mapping { flow: false, .. } => {
                let announced = named..line_text_end(self.text, named);
                let below = node.bare > announced.end;
                (true, &self.text[if below { announced } else { 0..0 }])
            }
            Kind::Scalar(Style::Block) => {
                let comment = outline::header_comment(self.text, node.bare);
                (true, &self.text[comment.unwrap_or(0..0)])
            }
            _ => (false, &self.text[end..line]),
        };
        let comment = match comment.trim() {
            "" => String::new(),
            comment => format!("  {comment}"),
        };
        let (after, value) = if self.tagged && named != after {
            (named, node.bare..node.span.end)
        } else {
            (after, node.span.clone())
        };
        if let Some(text) = self.one_line(node, new, flow) {
            self.edits.push(if in_lines {
                (after..line, format!(" {text}{comment}"))
            } else if value.is_empty() {
                (after..after, format!(" {text}"))
            } else {
                (value, text)
            });
            return Some(());
        }
        let mut lines = lines(self)?;
        // The line break after the value stays.
        if self.line_end(end) == line {
            return None;
        }
        lines.truncate(lines.len() - self.line_end.len());
        lines.insert_str(line_text_end(&lines, 0), &comment);
        self.edits.push((after..line, lines));
        Some(())
    }

    /// `new` on one line, to stand where `node` does: in its quotes if it
    /// has any, and as `[a, b]` if it is one. `None` if it takes several.
    fn one_line(&self, node: &Node, new: &Value, flow: bool) -> Option<String> {
        match new {
            Value::Sequence(items) => {
                let was = matches!(node.kind, Kind::Sequence { flow: true, .. });
                (flow || was || items.is_empty()).then(|| flow_text(new))?
            }
            Value::Mapping(entries) => {
                let was = matches!(node.kind, Kind::Mapping { flow: true, .. });
                (flow || was || entries.is_empty()).then(|| flow_text(new))?
            }
            Value::String(text) => match node.kind {
                Kind::Scalar(Style::Single) if !text.contains(char::is_control) => {
                    Some(format!("'{}'", text.replace('\'', "''")))
                }
                Kind::Scalar(Style::Double) if !text.contains('\n') => Some(double_quoted(text)),
                _ if self.quoted && text.contains('\n') => Some(double_quoted(text)),
                _ if flow => flow_text(new),
                _ => plain_text(new),
            },
            new => plain_text(new),
        }
    }

    /// `mapping` as YAML lines, each indented by `column`.
    fn lines(&self, mapping: &Mapping, column: usize) -> Option<String> {
        let text = written::to_text(mapping).ok()?;
        Some(self.indented(&text, column))
    }

    /// `item` as the lines of an item of a list whose dashes are at
    /// `column`.
    fn item_lines(&self, item: &Value, column: usize) -> Option<String> {
        let list = Mapping::from_iter([("k".into(), Value::Sequence(vec![item.clone()]))]);
        let text = written::to_text(&list).ok()?;
        let item = text
            .strip_prefix("k:\n")
            .filter(|text| text.starts_with('-'))?;
        Some(self.indented(item, column))
    }

    fn indented(&self, text: &str, column: usize) -> String {
        let mut indented = String::with_capacity(text.len());
        for line in text.lines() {
            if !line.is_empty() {
                indented.extend(std::iter::repeat_n(' ', column));
                indented.push_str(line);
            }
            indented.push_str(self.line_end);
        }
        indented
    }

    /// Makes a collection written in lines of the entries that stay (see
    /// `goes`) and those `inserted`.
    fn change_lines(
        &mut self,
        slots: &[Slot],
        column: usize,
        goes: &[Goes],
        inserted: Inserted,
    ) -> Option<()> {
        // The first key of a list item stands after its dash (`- name: x`).
        let after_dash = !self.starts_line(slots[0].start);
        let mut from = 0;
        if after_dash {
            // What comes next moves up to the dash.
            from = goes.iter().take_while(|goes| **goes != Goes::Not).count();
            if from > 0 {
                let end = self.lines_of(&slots[from - 1], column).end;
                let range = slots[0].start..self.next_text_or_comment(end);
                self.edits.push((range, String::new()));
            }
        }
        for index in from..slots.len() {
            let lines = self.lines_of(&slots[index], column);
            let start = match goes[index] {
                Goes::Not => continue,
                Goes::Away => lines.start,
                Goes::Elsewhere => self.above(slots, index, column),
            };
            self.edits.push((start..lines.end, String::new()));
        }
        for (after, new) in inserted {
            let mut lines: String = new.into_iter().map(|new| new.text).collect();
            match after {
                Some(index) => {
                    self.insert_lines(self.lines_of(&slots[index], column).end, lines)?
                }
                None if after_dash => {
                    lines.extend(std::iter::repeat_n(' ', column));
                    let at = slots[0].start;
                    self.edits.push((at..at, lines.split_off(column)));
                }
                None => self.insert_lines(self.above(slots, 0, column), lines)?,
            }
        }
        Some(())
    }

    /// Makes a collection written between commas of the entries `kept`, of
    /// which there are some, and those `inserted`. An entry alone on its line,
    /// or with nothing but the bracket before it, has the comment there; of a
    /// line that several share, the comment goes with the last of them.
    fn change_items(&mut self, slots: &[Slot], kept: &[bool], inserted: Inserted) -> Option<()> {
        let last = slots.len() - 1;
        let commas: Vec<Option<usize>> = slots.iter().map(|slot| self.comma(slot)).collect();
        if commas[..last].contains(&None) {
            return None;
        }
        // How a line below the entry starts, if lines can come there: as its
        // own or, for one right after the bracket, as the next.
        let below = |editor: &Self, index: usize| {
            let like = if editor.is_alone(&slots[index], commas[index]) {
                index
            } else if editor.has_comment(slots, index, commas[index]) {
                index + 1
            } else {
                return None;
            };
            let start = slots.get(like)?.start;
            let indent = &editor.text[editor.line_start(start)..start];
            indent.trim().is_empty().then(|| indent.to_owned())
        };
        // The entry that is the last one now has a comma after it if the last
        // one did.
        let ends_in_comma = commas[last].is_some();
        let last_kept = kept.iter().rposition(|kept| *kept)?;
        let last_stays = !inserted.contains_key(&Some(last_kept));

        // The entries that go, by the lines they share.
        let comes_first = inserted.contains_key(&None);
        let mut first_line_goes = false;
        // What comes between the entries put first and the one after them.
        let mut gap = match below(self, 0) {
            Some(indent) if kept[0] => format!("{}{indent}", self.line_end),
            _ => " ".to_owned(),
        };
        let mut index = 0;
        while index <= last {
            if kept[index] {
                index += 1;
                continue;
            }
            let first = index;
            let mut end = self.end_of_item(&slots[index]);
            index += 1;
            while index <= last
                && !kept[index]
                && !self.text[end..slots[index].start].contains('\n')
            {
                end = self.end_of_item(&slots[index]);
                index += 1;
            }
            if commas[index - 1].is_some_and(|comma| comma >= end) {
                return None;
            }
            let start = slots[first].start;
            let next = end + self.blanks_from(end);
            let range = if matches!(self.text[next..].chars().next(), Some('#' | '\r' | '\n')) {
                if self.starts_line(start) {
                    first_line_goes |= first == 0;
                    self.line_start(start)..self.line_end(end)
                } else if first == 0 {
                    // The bracket stays on the line.
                    let line = line_text_end(self.text, end);
                    if comes_first {
                        gap = String::new();
                        start..line
                    } else {
                        self.after_blanks_before(start)..line
                    }
                } else {
                    self.after_blanks_before(start)..end
                }
            } else if index > last && !self.starts_line(start) {
                self.after_blanks_before(start)..end
            } else {
                start..next
            };
            self.edits.push((range, String::new()));
        }
        if let Some(comma) = commas[last_kept] {
            // Entries that come after it on its line are put before its comma.
            let used = !last_stays && below(self, last_kept).is_none();
            if !ends_in_comma && (last_stays || used) {
                // At the start of a line it would leave a comment alone there.
                if comma >= self.end_of_item(&slots[last_kept]) {
                    return None;
                }
                self.edits.push((comma..comma + 1, String::new()));
            }
        }

        for (after, new) in inserted {
            let at_end = after == Some(last_kept);
            let slot = &slots[after.unwrap_or(0)];
            let in_lines = match after {
                Some(index) => below(self, index),
                None if first_line_goes || self.is_alone(slot, commas[0]) => {
                    Some(self.text[self.line_start(slot.start)..slot.start].to_owned())
                }
                None => None,
            };
            let Some(indent) = in_lines else {
                let new: Vec<String> = new.into_iter().map(|new| new.text).collect();
                let new = new.join(", ");
                self.edits.push(match after {
                    Some(_) => (slot.end..slot.end, format!(", {new}")),
                    None => (slot.start..slot.start, format!("{new},{gap}")),
                });
                continue;
            };
            let count = new.len();
            let mut lines = String::new();
            for (index, new) in new.into_iter().enumerate() {
                let comma = !at_end || ends_in_comma || index + 1 < count;
                lines.push_str(&indent);
                lines.push_str(&new.text);
                lines.push_str(if comma { "," } else { "" });
                lines.push_str(&new.comment);
                lines.push_str(self.line_end);
            }
            let at = match after {
                Some(index) => {
                    if commas[index].is_none() {
                        self.edits.push((slot.end..slot.end, ",".into()));
                    }
                    self.line_end(self.end_of_item(slot))
                }
                None => self.line_start(slot.start),
            };
            self.insert_lines(at, lines)?;
        }
        Some(())
    }

    /// The comma after the entry at `slot`, if there is one.
    fn comma(&self, slot: &Slot) -> Option<usize> {
        let next = self.next_text(slot.end);
        self.text[next..].starts_with(',').then_some(next)
    }

    /// The end of the entry at `slot`, its comma included if that is on the
    /// same line.
    fn end_of_item(&self, slot: &Slot) -> usize {
        let next = slot.end + self.blanks_from(slot.end);
        if self.text[next..].starts_with(',') {
            next + 1
        } else {
            slot.end
        }
    }

    /// Whether nothing but its `comma` and a comment shares the lines of the
    /// entry at `slot`.
    fn is_alone(&self, slot: &Slot, comma: Option<usize>) -> bool {
        let end = self.end_of_item(slot);
        let rest = self.text[end..line_text_end(self.text, end)].trim_start();
        self.starts_line(slot.start)
            && comma.is_none_or(|comma| comma < end)
            && (rest.is_empty() || rest.starts_with('#'))
    }

    /// Whether the comment on the line of the entry `index` of `slots`, with
    /// this `comma`, is about it: it is alone there, but for the bracket
    /// before the first.
    fn has_comment(&self, slots: &[Slot], index: usize, comma: Option<usize>) -> bool {
        let slot = &slots[index];
        let end = self.end_of_item(slot);
        let after_bracket = index == 0
            && comma.is_some_and(|comma| comma < end)
            && self.text[end..]
                .trim_start_matches([' ', '\t'])
                .starts_with('#');
        after_bracket || self.is_alone(slot, comma)
    }

    /// How many blanks there are from `at` on, on its line.
    fn blanks_from(&self, at: usize) -> usize {
        let rest = &self.text[at..];
        rest.len() - rest.trim_start_matches([' ', '\t']).len()
    }

    /// Where the blanks right before `at` start, on its line.
    fn after_blanks_before(&self, at: usize) -> usize {
        self.text[..at].trim_end_matches([' ', '\t']).len()
    }

    /// Inserts `lines` at `at`, if a line starts there.
    fn insert_lines(&mut self, at: usize, lines: String) -> Option<()> {
        if at != self.line_start(at) {
            return None;
        }
        self.edits.push((at..at, lines));
        Some(())
    }

    /// The column of the entries at `slots`, if each starts its line; the
    /// first may stand after the dash of a list item.
    fn column(&self, slots: &[Slot]) -> Option<usize> {
        let first = slots.first()?.start;
        let before = &self.text[self.line_start(first)..first];
        let alone = |slot: &Slot| self.starts_line(slot.start);
        // Not after a `?`, which announces a key.
        let first_alone = before.trim().is_empty() || before.trim_end().ends_with('-');
        (first_alone && slots[1..].iter().all(alone)).then_some(before.len())
    }

    /// The lines of `slot`, whose key or dash starts its line at `column`:
    /// up to the end of its last one, and of any comments below that are
    /// indented further than it, so are inside it.
    fn lines_of(&self, slot: &Slot, column: usize) -> Range<usize> {
        let mut end = self.line_end(slot.end);
        let mut at = end;
        while at < self.text.len() {
            let next = self.line_end(at);
            let line = &self.text[at..next];
            let words = line.trim_start_matches([' ', '\t']);
            if words.starts_with('#') && line.len() - words.len() > column {
                end = next;
            } else if !words.trim().is_empty() {
                break;
            }
            at = next;
        }
        self.line_start(slot.start)..end
    }

    fn line_start(&self, at: usize) -> usize {
        self.text[..at].rfind('\n').map_or(0, |found| found + 1)
    }

    /// The start of the line after the one `at` is on.
    fn line_end(&self, at: usize) -> usize {
        self.text[at..]
            .find('\n')
            .map_or(self.text.len(), |found| at + found + 1)
    }

    /// Whether only blanks stand before `at` on its line.
    fn starts_line(&self, at: usize) -> bool {
        self.text[self.line_start(at)..at].trim().is_empty()
    }

    /// The first place from `at` on that is not blank.
    fn next_text_or_comment(&self, at: usize) -> usize {
        self.text.len() - self.text[at..].trim_start().len()
    }

    /// The first place from `at` on that is not blank and not in a comment.
    fn next_text(&self, at: usize) -> usize {
        let mut at = self.next_text_or_comment(at);
        while self.text[at..].starts_with('#') {
            at = self.next_text_or_comment(self.line_end(at));
        }
        at
    }

    /// Right after the colon that follows `key` on its line.
    fn after_colon(&self, key: &Node) -> Option<usize> {
        let rest = &self.text[key.span.end..];
        let colon = rest.trim_start_matches([' ', '\t']);
        colon
            .starts_with(':')
            .then(|| key.span.end + rest.len() - colon.len() + 1)
    }

    /// The text with the edits made; `None` if two of them meet.
    fn apply(mut self) -> Option<String> {
        self.edits
            .sort_by_key(|(range, _)| (range.start, range.end));
        let mut result = String::with_capacity(self.text.len());
        let mut from = 0;
        for (range, new) in &self.edits {
            result.push_str(self.text.get(from..range.start)?);
            result.push_str(new);
            from = range.end;
        }
        result.push_str(self.text.get(from..)?);
        Some(result)
    }
}

/// Which entry of `old` each entry of `new` is: the one with its key, or one
/// that only got another key.
fn entries_were(old: &[(&Value, &Value)], new: &[(&Value, &Value)]) -> Vec<Option<usize>> {
    let places: HashMap<&Value, usize> = old
        .iter()
        .enumerate()
        .map(|(index, (key, _))| (*key, index))
        .collect();
    let mut was: Vec<Option<usize>> = new
        .iter()
        .map(|(key, _)| places.get(key).copied())
        .collect();
    let mut stays = vec![false; old.len()];
    for index in was.iter().flatten() {
        stays[*index] = true;
    }
    // Renamed: it stands after the same entry, and its value reads the same
    // or is a definition of its own (a snippet, a saved job).
    let mut after = None;
    let mut looked = 0;
    for (new_index, (_, value)) in new.iter().enumerate() {
        if was[new_index].is_some() {
            after = was[new_index];
            continue;
        }
        let from = after.map_or(0, |index| index + 1);
        let renamed = (from..old.len())
            .take_while(|&index| !stays[index])
            .take_while(|_| {
                looked += 1;
                looked <= MOST
            })
            .find(|&index| {
                let old = old[index].1;
                old == *value
                    || (old.is_mapping() && value.is_mapping())
                    || scalar_text(old).is_some_and(|text| Some(text) == scalar_text(value))
            });
        if let Some(index) = renamed {
            stays[index] = true;
            was[new_index] = Some(index);
            after = Some(index);
        }
    }
    was
}

/// Keeps of `was` as many as are in ascending order: the others moved.
fn keep_ascending(was: &mut [Option<usize>]) {
    // The place in `was` of the lowest entry that a run of each length ends
    // with, and the place before each in its run.
    let mut ends: Vec<usize> = Vec::new();
    let mut before = vec![None; was.len()];
    for (place, entry) in was.iter().enumerate() {
        if entry.is_none() {
            continue;
        }
        let length = ends.partition_point(|&end| was[end] < *entry);
        before[place] = length.checked_sub(1).map(|length| ends[length]);
        if length == ends.len() {
            ends.push(place);
        } else {
            ends[length] = place;
        }
    }
    let mut stays = vec![false; was.len()];
    let mut place = ends.last().copied();
    while let Some(at) = place {
        stays[at] = true;
        place = before[at];
    }
    for (entry, stays) in was.iter_mut().zip(stays) {
        if !stays {
            *entry = None;
        }
    }
}

/// Which item of `old` each item of `new` is, in order: the same one, or one
/// that was changed (not a name, in a list of `names`).
fn items_were(old: &[Value], new: &[Value], names: bool) -> Vec<Option<usize>> {
    let mut was = vec![None; new.len()];
    let same = |pair: &(&Value, &Value)| pair.0 == pair.1;
    let head = old.iter().zip(new).take_while(same).count();
    let most = old.len().min(new.len()) - head;
    let tail = old
        .iter()
        .rev()
        .zip(new.iter().rev())
        .take(most)
        .take_while(same)
        .count();
    for (index, was) in was.iter_mut().enumerate().take(head) {
        *was = Some(index);
    }
    for (index, was) in was.iter_mut().rev().enumerate().take(tail) {
        *was = Some(old.len() - 1 - index);
    }
    let (old_end, new_end) = (old.len() - tail, new.len() - tail);
    let (rows, columns) = (old_end - head, new_end - head);
    if rows.saturating_mul(columns) <= MOST {
        // The longest list of items the two share, in order.
        let mut longest = vec![vec![0u32; columns + 1]; rows + 1];
        for row in (0..rows).rev() {
            for column in (0..columns).rev() {
                longest[row][column] = if old[head + row] == new[head + column] {
                    longest[row + 1][column + 1] + 1
                } else {
                    longest[row + 1][column].max(longest[row][column + 1])
                };
            }
        }
        let (mut row, mut column) = (0, 0);
        while row < rows && column < columns {
            if old[head + row] == new[head + column] {
                was[head + column] = Some(head + row);
                (row, column) = (row + 1, column + 1);
            } else if longest[row + 1][column] >= longest[row][column + 1] {
                row += 1;
            } else {
                column += 1;
            }
        }
    }
    // One that is still there, elsewhere, moved: no other took its place.
    let mut stays = vec![false; old.len()];
    for index in was.iter().flatten() {
        stays[*index] = true;
    }
    let gone: HashSet<&Value> = (0..old.len())
        .filter(|&index| !stays[index])
        .map(|index| &old[index])
        .collect();
    let came: HashSet<&Value> = (0..new.len())
        .filter(|&index| was[index].is_none())
        .map(|index| &new[index])
        .collect();
    let moved: Vec<bool> = old.iter().map(|item| came.contains(item)).collect();
    let is_old: Vec<bool> = new.iter().map(|item| gone.contains(item)).collect();
    // Between those, an item was changed if something of it is still there,
    // and else if as many went as came.
    for (old_gap, new_gap) in gaps(old.len(), &was) {
        if old_gap.len().saturating_mul(new_gap.len()) > MOST {
            continue;
        }
        let mut from = old_gap.start;
        for index in new_gap {
            let found = (from..old_gap.end)
                .find(|&from| !moved[from] && !is_old[index] && related(&old[from], &new[index]));
            if let Some(found) = found {
                was[index] = Some(found);
                from = found + 1;
            }
        }
    }
    for (old_gap, new_gap) in gaps(old.len(), &was) {
        if old_gap.len() == new_gap.len() {
            for (from, to) in old_gap.zip(new_gap) {
                let changed = !moved[from] && !is_old[to] && alike(&old[from], &new[to]);
                if changed && !(names && plain_text(&old[from]).is_some()) {
                    was[to] = Some(from);
                }
            }
        }
    }
    was
}

/// The items not told yet: the runs of new ones in `was`, each with the run
/// of old ones in the same place.
fn gaps(old_length: usize, was: &[Option<usize>]) -> Vec<(Range<usize>, Range<usize>)> {
    let mut gaps = Vec::new();
    let (mut old_from, mut new_from) = (0, 0);
    let known = was
        .iter()
        .enumerate()
        .filter_map(|(to, was)| Some((to, (*was)?)));
    for (new_to, old_to) in known.chain([(was.len(), old_length)]) {
        gaps.push((old_from..old_to, new_from..new_to));
        (old_from, new_from) = (old_to + 1, new_to + 1);
    }
    gaps
}

/// Whether two items of a list have the same name (a port forward, a web
/// link) or, without names, anything else in common, as a step of a snippet
/// has that was its line alone.
fn related(a: &Value, b: &Value) -> bool {
    match (a, b) {
        (Value::Mapping(a), Value::Mapping(b)) => match (a.get("name"), b.get("name")) {
            (None, None) => a.iter().any(|(key, value)| b.get(key) == Some(value)),
            (a, b) => a == b,
        },
        (Value::Sequence(a), Value::Sequence(b)) => a.iter().any(|item| b.contains(item)),
        (Value::Mapping(entries), alone) | (alone, Value::Mapping(entries)) => {
            entries.values().any(|value| value == alone)
        }
        _ => false,
    }
}

/// Whether one value can be a change of the other: both are mappings, both
/// lists, or neither is either.
fn alike(a: &Value, b: &Value) -> bool {
    a.is_mapping() == b.is_mapping() && a.is_sequence() == b.is_sequence()
}

/// A scalar as YAML writes it on one line, outside brackets.
fn plain_text(value: &Value) -> Option<String> {
    if matches!(value, Value::Sequence(_) | Value::Mapping(_)) {
        return None;
    }
    let entry = Mapping::from_iter([("k".into(), value.clone())]);
    let text = written::to_text(&entry).ok()?;
    let text = text.strip_prefix("k: ")?.trim_end_matches('\n');
    // The header of text on lines of its own is not the text.
    (!text.contains('\n') && !text.starts_with(['|', '>'])).then(|| text.to_owned())
}

/// `value` on one line, as it can stand inside brackets.
fn flow_text(value: &Value) -> Option<String> {
    match value {
        Value::Sequence(items) => {
            let items: Option<Vec<String>> = items.iter().map(flow_text).collect();
            Some(format!("[{}]", items?.join(", ")))
        }
        Value::Mapping(entries) => {
            let entries: Option<Vec<String>> = entries
                .iter()
                .map(|(key, value)| Some(format!("{}: {}", flow_text(key)?, flow_text(value)?)))
                .collect();
            Some(format!("{{{}}}", entries?.join(", ")))
        }
        Value::String(text) => {
            // A comma or a bracket needs quotes here, and only here.
            let alone = Value::Sequence(vec![value.clone()]);
            plain_text(value)
                .filter(|plain| written::parse(&format!("[{plain}]")).ok().as_ref() == Some(&alone))
                .or_else(|| Some(double_quoted(text)))
        }
        _ => scalar_text(value).or_else(|| plain_text(value)),
    }
}

/// `text` in double quotes. Every text as JSON is the same text in YAML.
fn double_quoted(text: &str) -> String {
    serde_json::Value::from(text).to_string()
}
