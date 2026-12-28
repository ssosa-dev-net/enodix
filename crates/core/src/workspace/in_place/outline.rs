//! Where the values and the comments of a YAML text stand in it (#533).
//!
//! `serde_norway` gives a file's values but not their places. The parser
//! below it knows both, so [`Outline::of`] asks that one, and the places it
//! gives are those of the values as the app reads them.

use std::ffi::CStr;
use std::mem::MaybeUninit;
use std::ops::{ControlFlow, Range};

use unsafe_libyaml_norway::{
    yaml_event_delete, yaml_event_t, yaml_parser_delete, yaml_parser_initialize, yaml_parser_parse,
    yaml_parser_set_encoding, yaml_parser_set_input_string, yaml_parser_t, YAML_ALIAS_EVENT,
    YAML_DOUBLE_QUOTED_SCALAR_STYLE, YAML_FLOW_MAPPING_STYLE, YAML_FLOW_SEQUENCE_STYLE,
    YAML_FOLDED_SCALAR_STYLE, YAML_LITERAL_SCALAR_STYLE, YAML_MAPPING_END_EVENT,
    YAML_MAPPING_START_EVENT, YAML_SCALAR_EVENT, YAML_SEQUENCE_END_EVENT,
    YAML_SEQUENCE_START_EVENT, YAML_SINGLE_QUOTED_SCALAR_STYLE, YAML_STREAM_END_EVENT,
    YAML_UTF8_ENCODING,
};

/// A YAML text and the places of what it holds.
pub(super) struct Outline<'t> {
    pub(super) text: &'t str,
    /// The document's value; `None` for a text of comments and blank lines.
    pub(super) root: Option<Node>,
}

/// One value, or one key.
pub(super) struct Node {
    /// Its text, without the blanks and comments after it. A value left out
    /// (`room:`) is empty, right after what announces it.
    pub(super) span: Range<usize>,
    /// Where its tag and its anchor (`!!str`, `&name`) end, which `span`
    /// starts with; the start of it if it has neither.
    pub(super) named: usize,
    /// Where it starts behind those, and behind the comments after them.
    pub(super) bare: usize,
    pub(super) kind: Kind,
}

pub(super) enum Kind {
    Scalar(Style),
    /// `*name`: a value written elsewhere.
    Alias,
    Sequence {
        /// Written as `[a, b]`.
        flow: bool,
        items: Vec<Node>,
    },
    Mapping {
        /// Written as `{a: b}`.
        flow: bool,
        entries: Vec<(Node, Node)>,
    },
}

/// How a scalar is written.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(in crate::workspace) enum Style {
    Plain,
    /// `'text'`
    Single,
    /// `"text"`
    Double,
    /// `|` or `>`, with the text on the lines below.
    Block,
}

impl<'t> Outline<'t> {
    /// The outline of `text`, which must hold no byte order mark; `None` if
    /// it is not one YAML document.
    pub(super) fn of(text: &'t str) -> Option<Self> {
        // The parser stops at a tab with nothing after it.
        if text.bytes().all(|byte| byte.is_ascii_whitespace()) {
            return Some(Self { text, root: None });
        }
        let mut events = events(text)?.into_iter().peekable();
        let root = match events.peek() {
            Some(_) => Some(node(text, &mut events)?),
            None => None,
        };
        // Another document after the first.
        if events.next().is_some() {
            return None;
        }
        Some(Self { text, root })
    }

    /// The comments, each from its `#` to the end of its line, in order.
    pub(super) fn comments(&self) -> Vec<&'t str> {
        let mut words = Vec::new();
        if let Some(root) = &self.root {
            words_of(self.text, root, &mut words);
        }
        let mut comments = Vec::new();
        let mut from = 0;
        for word in words {
            // A value left out may be placed before its key ends.
            self.comments_between(from..word.span.start.max(from), &mut comments);
            let inside = word.comments.into_iter();
            comments.extend(inside.map(|comment| self.text[comment].trim_end()));
            from = word.span.end.max(from);
        }
        self.comments_between(from..self.text.len(), &mut comments);
        comments
    }

    /// Where the text block (`|` or `>`) that ends the text starts, if one
    /// does.
    pub(super) fn last_block(&self) -> Option<usize> {
        let mut node = self.root.as_ref()?;
        loop {
            node = match &node.kind {
                Kind::Scalar(Style::Block) => return Some(node.bare),
                Kind::Scalar(_) | Kind::Alias => return None,
                Kind::Sequence { items, .. } => items.last()?,
                Kind::Mapping { entries, .. } => &entries.last()?.1,
            };
        }
    }

    /// The comments in `range`, where no [`Word`] is.
    fn comments_between(&self, range: Range<usize>, comments: &mut Vec<&'t str>) {
        let mut at = range.start;
        while let Some(hash) = self.text[at..range.end].find('#').map(|found| at + found) {
            // Only in a directive (`%TAG ! a#b`) does a `#` follow a letter.
            let starts = hash == range.start
                || !self.text[..hash].ends_with(|c: char| c.is_alphanumeric() || c == '_');
            if starts {
                let end = line_text_end(self.text, hash).min(range.end);
                comments.push(self.text[hash..end].trim_end());
                at = end;
            } else {
                at = hash + 1;
            }
        }
    }
}

/// The comment in the first line of the text block that starts at `block`
/// (`|  # like this`), which is not of its text.
pub(super) fn header_comment(text: &str, block: usize) -> Option<Range<usize>> {
    let end = line_text_end(text, block);
    let hash = text[block..end].find('#')?;
    Some(block + hash..end)
}

/// The end of the line `at` is on, before its line break.
pub(super) fn line_text_end(text: &str, at: usize) -> usize {
    let end = text[at..].find('\n').map_or(text.len(), |found| at + found);
    if text[..end].ends_with('\r') {
        end - 1
    } else {
        end
    }
}

/// A part of the text where a `#` need not start a comment: a scalar, an
/// alias, or the tag and anchor of a collection.
struct Word {
    span: Range<usize>,
    /// The comments that are in it all the same.
    comments: Vec<Range<usize>>,
}

fn words_of(text: &str, node: &Node, words: &mut Vec<Word>) {
    let (.., mut comments) = bare_start(text, &node.span);
    let end = match &node.kind {
        Kind::Scalar(Style::Block) => {
            comments.extend(header_comment(text, node.bare));
            node.span.end
        }
        Kind::Scalar(_) | Kind::Alias => node.span.end,
        Kind::Sequence { .. } | Kind::Mapping { .. } => node.bare,
    };
    words.push(Word {
        span: node.span.start..end,
        comments,
    });
    match &node.kind {
        Kind::Scalar(_) | Kind::Alias => {}
        Kind::Sequence { items, .. } => {
            for item in items {
                words_of(text, item, words);
            }
        }
        Kind::Mapping { entries, .. } => {
            for (key, value) in entries {
                words_of(text, key, words);
                words_of(text, value, words);
            }
        }
    }
}

/// Where the tag and the anchor of the value at `span` end, where it starts
/// behind them, and the comments before that.
fn bare_start(text: &str, span: &Range<usize>) -> (usize, usize, Vec<Range<usize>>) {
    let mut named = span.start;
    let mut at = span.start;
    let mut comments = Vec::new();
    // No value starts with either sign: such text is written in quotes.
    while at < span.end && text[at..].starts_with(['&', '!']) {
        let length = text[at..span.end].find([' ', '\t', '\r', '\n']);
        at = length.map_or(span.end, |length| at + length);
        named = at;
        loop {
            let rest = &text[at..span.end];
            at += rest.len() - rest.trim_start_matches([' ', '\t', '\r', '\n']).len();
            if !text[at..span.end].starts_with('#') {
                break;
            }
            let end = line_text_end(text, at).min(span.end);
            comments.push(at..end);
            at = end;
        }
    }
    (named, at, comments)
}

/// What the parser says, with the document and stream events left out.
pub(in crate::workspace) struct Event {
    pub(in crate::workspace) what: What,
    /// The name an alias asks for (`*name`), or that anything else is given
    /// (`&name`).
    pub(in crate::workspace) anchor: Option<String>,
    pub(in crate::workspace) span: Range<usize>,
}

pub(in crate::workspace) enum What {
    Scalar(Style),
    Alias,
    Sequence { flow: bool },
    Mapping { flow: bool },
    End,
}

/// The node that starts with the next of `events`.
fn node(text: &str, events: &mut impl Iterator<Item = Event>) -> Option<Node> {
    let event = events.next()?;
    node_from(text, event, events)
}

fn node_from(text: &str, first: Event, events: &mut impl Iterator<Item = Event>) -> Option<Node> {
    let Range { start, end } = first.span;
    text.get(start..end)?;
    let (named, bare, _) = bare_start(text, &(start..end));
    // A collection written in lines ends with the last thing in it: the
    // parser only notices at the next token, after blanks and comments.
    let ends = |flow: bool, close: &Event, last: Option<usize>| {
        if flow {
            close.span.end
        } else {
            last.unwrap_or(end)
        }
    };
    let (end, kind) = match first.what {
        What::Scalar(Style::Block) => {
            // The blank lines after it are of its text only with a `+`.
            let block = &text[bare..end];
            let header = &block[..line_text_end(block, 0)];
            let keeps = header.split('#').next().unwrap_or(header).contains('+');
            let length = if keeps && block.ends_with('\n') {
                line_text_end(block, block.len() - 1)
            } else {
                block.trim_end().len()
            };
            (bare + length, Kind::Scalar(Style::Block))
        }
        What::Scalar(style) => (end, Kind::Scalar(style)),
        What::Alias => (end, Kind::Alias),
        What::Sequence { flow } => {
            let mut items: Vec<Node> = Vec::new();
            loop {
                let event = events.next()?;
                if let What::End = event.what {
                    let last = items.last().map(|item| item.span.end);
                    break (ends(flow, &event, last), Kind::Sequence { flow, items });
                }
                items.push(node_from(text, event, events)?);
            }
        }
        What::Mapping { flow } => {
            let mut entries: Vec<(Node, Node)> = Vec::new();
            loop {
                let event = events.next()?;
                if let What::End = event.what {
                    let last = entries.last().map(|(key, value)| {
                        // A value left out may be placed before its key ends.
                        key.span.end.max(value.span.end)
                    });
                    break (ends(flow, &event, last), Kind::Mapping { flow, entries });
                }
                let key = node_from(text, event, events)?;
                entries.push((key, node(text, events)?));
            }
        }
        What::End => return None,
    };
    // Places inside a character would be a fault of the parser.
    text.get(start..end)?;
    Some(Node {
        span: start..end,
        named,
        bare,
        kind,
    })
}

/// The events of `text`; `None` if it cannot be parsed.
fn events(text: &str) -> Option<Vec<Event>> {
    let mut events = Vec::new();
    each_event(text, |event| {
        events.push(event);
        ControlFlow::Continue(())
    })?;
    Some(events)
}

/// Gives `take` each event of `text` as it is read, until that breaks off;
/// `None` if the text cannot be parsed.
pub(in crate::workspace) fn each_event(
    text: &str,
    mut take: impl FnMut(Event) -> ControlFlow<()>,
) -> Option<()> {
    /// Frees what the parser holds, however this function is left.
    struct Parser(*mut yaml_parser_t);
    impl Drop for Parser {
        fn drop(&mut self) {
            // SAFETY: only made for a parser that was initialised, and
            // dropped before the place it is in.
            unsafe { yaml_parser_delete(self.0) }
        }
    }

    let mut place = MaybeUninit::<yaml_parser_t>::uninit();
    // SAFETY: the parser is initialised before it is used, stays in `place`
    // (it keeps its own address), and reads `text`, which outlives it. Each
    // event is read only after the parser filled it in, by the field of
    // `data` its type names, and is then freed once.
    unsafe {
        if yaml_parser_initialize(place.as_mut_ptr()).fail {
            return None;
        }
        let parser = Parser(place.as_mut_ptr());
        yaml_parser_set_encoding(parser.0, YAML_UTF8_ENCODING);
        yaml_parser_set_input_string(parser.0, text.as_ptr(), text.len() as u64);
        loop {
            let mut event = MaybeUninit::<yaml_event_t>::uninit();
            if yaml_parser_parse(parser.0, event.as_mut_ptr()).fail {
                return None;
            }
            let event = event.assume_init_mut();
            let what = match event.type_ {
                YAML_SCALAR_EVENT => Some(What::Scalar(match event.data.scalar.style {
                    YAML_SINGLE_QUOTED_SCALAR_STYLE => Style::Single,
                    YAML_DOUBLE_QUOTED_SCALAR_STYLE => Style::Double,
                    YAML_LITERAL_SCALAR_STYLE | YAML_FOLDED_SCALAR_STYLE => Style::Block,
                    _ => Style::Plain,
                })),
                YAML_ALIAS_EVENT => Some(What::Alias),
                YAML_SEQUENCE_START_EVENT => Some(What::Sequence {
                    flow: event.data.sequence_start.style == YAML_FLOW_SEQUENCE_STYLE,
                }),
                YAML_MAPPING_START_EVENT => Some(What::Mapping {
                    flow: event.data.mapping_start.style == YAML_FLOW_MAPPING_STYLE,
                }),
                YAML_SEQUENCE_END_EVENT | YAML_MAPPING_END_EVENT => Some(What::End),
                _ => None,
            };
            let anchor = match event.type_ {
                YAML_SCALAR_EVENT => event.data.scalar.anchor,
                YAML_ALIAS_EVENT => event.data.alias.anchor,
                YAML_SEQUENCE_START_EVENT => event.data.sequence_start.anchor,
                YAML_MAPPING_START_EVENT => event.data.mapping_start.anchor,
                _ => std::ptr::null_mut(),
            };
            let anchor = (!anchor.is_null()).then(|| {
                CStr::from_ptr(anchor.cast_const().cast())
                    .to_string_lossy()
                    .into_owned()
            });
            let ended = event.type_ == YAML_STREAM_END_EVENT;
            // Counted in bytes, whatever libyaml's documentation says.
            let span = event.start_mark.index as usize..event.end_mark.index as usize;
            yaml_event_delete(event);
            if let Some(what) = what {
                if take(Event { what, anchor, span }).is_break() {
                    return Some(());
                }
            }
            if ended {
                return Some(());
            }
        }
    }
}
