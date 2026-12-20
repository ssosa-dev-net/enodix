//! The name of a log file (#151): a template of text and `{fields}`, worked
//! out when a connection starts logging.
//!
//! ```text
//! {ticket}_{host}_{date}        ->  CHG12345_r1_2026-11-28.log
//! ```
//!
//! The fields are `{host}` (the host's name), `{address}` (the address
//! without its port, or the serial port), `{protocol}`, `{user}` (the user
//! name of the device login, empty where the terminal does the login),
//! `{ticket}` (a free value the user is asked when the session opens),
//! `{date}` (`YYYY-MM-DD`), `{time}` (`HH-MM-SS`) and its parts `{year}`,
//! `{month}`, `{day}`, `{hour}`, `{minute}` and `{second}`, all in the local
//! time the connection started. The default is `{date}_{time}`, the name
//! logs always had.
//!
//! What a field holds can be anything a host or a person typed, so every
//! value is made a file name part before it is put in (see [`part`]):
//! separators, characters Windows refuses, control characters and a leading
//! dot all become `_`, so a value can never leave the folder or name a
//! hidden file or a device. The whole name is checked again at the end.

use crate::workspace::{forbidden_in_file_names, is_device_name};

/// The template used when none is chosen.
pub const DEFAULT_TEMPLATE: &str = "{date}_{time}";

/// The fields a template may use, with what each is.
pub const FIELDS: &[(&str, &str)] = &[
    ("host", "the host's name"),
    ("address", "the address, without the port"),
    ("protocol", "SSH, telnet, serial or system ssh"),
    ("user", "the device user name (SSH only)"),
    ("ticket", "asked when the session opens"),
    ("date", "YYYY-MM-DD"),
    ("time", "HH-MM-SS"),
    ("year", "YYYY"),
    ("month", "MM"),
    ("day", "DD"),
    ("hour", "HH"),
    ("minute", "MM"),
    ("second", "SS"),
];

/// The longest template accepted, in characters.
const MAX_TEMPLATE: usize = 200;

/// The most bytes a field puts into a name. Bytes, not characters: file
/// systems limit a name in bytes (ext4: 255), and a CJK character or an emoji
/// takes three or four.
const MAX_VALUE: usize = 100;

/// The most bytes in a file name before `.log` (255 less `.log` and the
/// `_NNN` of a numbered name, with room to spare).
const MAX_STEM: usize = 200;

/// `text` cut at the last character boundary within `bytes`.
fn cut(text: &str, bytes: usize) -> &str {
    let mut end = bytes.min(text.len());
    while !text.is_char_boundary(end) {
        end -= 1;
    }
    &text[..end]
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Field {
    Host,
    Address,
    Protocol,
    User,
    Ticket,
    Date,
    Time,
    Year,
    Month,
    Day,
    Hour,
    Minute,
    Second,
}

impl Field {
    fn named(name: &str) -> Option<Self> {
        Some(match name {
            "host" => Self::Host,
            "address" => Self::Address,
            "protocol" => Self::Protocol,
            "user" => Self::User,
            "ticket" => Self::Ticket,
            "date" => Self::Date,
            "time" => Self::Time,
            "year" => Self::Year,
            "month" => Self::Month,
            "day" => Self::Day,
            "hour" => Self::Hour,
            "minute" => Self::Minute,
            "second" => Self::Second,
            _ => return None,
        })
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
enum Piece {
    Text(String),
    Field(Field),
}

/// A parsed file name template.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LogNameTemplate {
    text: String,
    pieces: Vec<Piece>,
}

/// What a template's fields are filled with: facts about the connection.
#[derive(Debug, Clone)]
pub struct NameValues<'a> {
    pub host: &'a str,
    pub address: &'a str,
    pub protocol: &'a str,
    pub user: &'a str,
    pub ticket: &'a str,
    pub started: chrono::DateTime<chrono::Local>,
}

impl Default for LogNameTemplate {
    fn default() -> Self {
        Self::parse(DEFAULT_TEMPLATE).expect("the default template is valid")
    }
}

impl LogNameTemplate {
    /// Reads `text`; an empty (or blank) one is the default. An error says
    /// what is wrong, in words for the person who typed it.
    pub fn parse(text: &str) -> Result<Self, String> {
        let text = text.trim();
        if text.is_empty() {
            return Ok(Self::default());
        }
        if text.chars().count() > MAX_TEMPLATE {
            return Err(format!("it is longer than {MAX_TEMPLATE} characters"));
        }
        let mut pieces = Vec::new();
        let mut literal = String::new();
        let mut chars = text.chars();
        while let Some(c) = chars.next() {
            match c {
                '{' => {
                    let mut name = String::new();
                    loop {
                        match chars.next() {
                            Some('}') => break,
                            Some(c) if c != '{' => name.push(c),
                            _ => return Err("a { has no closing }".into()),
                        }
                    }
                    let field = Field::named(&name).ok_or_else(|| {
                        let known: Vec<_> = FIELDS.iter().map(|(name, _)| *name).collect();
                        format!("there is no field {{{name}}}; use {}", known.join(", "))
                    })?;
                    if !literal.is_empty() {
                        pieces.push(Piece::Text(std::mem::take(&mut literal)));
                    }
                    pieces.push(Piece::Field(field));
                }
                '}' => return Err("a } has no opening {".into()),
                c if forbidden_in_file_names(c) => {
                    return Err(format!(
                        "a file name cannot hold {}; the name is made in one folder",
                        if c.is_control() {
                            "control characters".to_string()
                        } else {
                            format!("`{c}`")
                        }
                    ));
                }
                c => literal.push(c),
            }
        }
        if !literal.is_empty() {
            pieces.push(Piece::Text(literal));
        }
        Ok(Self {
            text: text.to_owned(),
            pieces,
        })
    }

    /// The template as written.
    pub fn text(&self) -> &str {
        &self.text
    }

    /// Whether it has a `{ticket}` field: the session asks for one when it
    /// opens.
    pub fn uses_ticket(&self) -> bool {
        self.pieces
            .iter()
            .any(|piece| matches!(piece, Piece::Field(Field::Ticket)))
    }

    /// An example of a file name for this template, for the person writing
    /// it: a made-up host, address and ticket, the time now.
    pub fn example(&self) -> String {
        self.render(&NameValues {
            host: "r1",
            address: "10.0.0.1",
            protocol: "SSH",
            user: "admin",
            ticket: "CHG12345",
            started: chrono::Local::now(),
        })
    }

    /// The file name for a connection, `.log` included. Always one plain
    /// name: never a path, never empty, never a Windows device.
    pub fn render(&self, values: &NameValues<'_>) -> String {
        let stem = self.stem(values);
        let stem = if stem.is_empty() {
            Self::default().stem(values)
        } else {
            stem
        };
        format!("{stem}.log")
    }

    /// Whether `name` is a file name this template (or the default one,
    /// which logs were always named by) can have given a log or its raw
    /// log (#152): the template's text and fields in their places, a
    /// number or `_part002` after them, then `.log` or `.raw`. Used to
    /// delete old logs, so when in doubt the answer is no.
    pub fn can_have_produced(&self, name: &str) -> bool {
        let Some(stem) = name
            .strip_suffix(".log")
            .or_else(|| name.strip_suffix(".raw"))
        else {
            return false;
        };
        let without_number = strip_number(stem, '_');
        let candidates = [
            stem,
            without_number,
            strip_number(without_number, 'p'),
            strip_part(stem),
            strip_part(without_number),
        ];
        [self, &Self::default()].iter().any(|template| {
            let tokens = template.tokens();
            candidates
                .iter()
                .any(|candidate| matches_tokens(&tokens, candidate))
        })
    }

    /// The pieces of a name the template can make, to compare names with.
    fn tokens(&self) -> Vec<Token> {
        let digits = |count| Token::Digits(count);
        let dash = || Token::Literal("-".into());
        let mut tokens = Vec::new();
        for piece in &self.pieces {
            match piece {
                Piece::Text(text) => tokens.push(Token::Literal(text.clone())),
                Piece::Field(field) => match field {
                    Field::Host
                    | Field::Address
                    | Field::Protocol
                    | Field::User
                    | Field::Ticket => {
                        if tokens.last() != Some(&Token::Any) {
                            tokens.push(Token::Any);
                        }
                    }
                    Field::Date => tokens.extend([digits(4), dash(), digits(2), dash(), digits(2)]),
                    Field::Time => tokens.extend([digits(2), dash(), digits(2), dash(), digits(2)]),
                    Field::Year => tokens.push(digits(4)),
                    Field::Month | Field::Day | Field::Hour | Field::Minute | Field::Second => {
                        tokens.push(digits(2))
                    }
                },
            }
        }
        // The name was trimmed at both ends (see `finish`).
        if let Some(Token::Literal(text)) = tokens.first_mut() {
            *text = text.trim_start_matches(SEPARATORS).to_owned();
        }
        if let Some(Token::Literal(text)) = tokens.last_mut() {
            *text = text.trim_end_matches(SEPARATORS).to_owned();
        }
        tokens.retain(|token| !matches!(token, Token::Literal(text) if text.is_empty()));
        tokens
    }

    fn stem(&self, values: &NameValues<'_>) -> String {
        let started = values.started;
        let mut stem = String::new();
        for piece in &self.pieces {
            match piece {
                Piece::Text(text) => stem.push_str(text),
                Piece::Field(field) => {
                    let value = match field {
                        Field::Host => part(values.host),
                        Field::Address => part(values.address),
                        Field::Protocol => part(values.protocol),
                        Field::User => part(values.user),
                        Field::Ticket => part(values.ticket),
                        Field::Date => started.format("%Y-%m-%d").to_string(),
                        Field::Time => started.format("%H-%M-%S").to_string(),
                        Field::Year => started.format("%Y").to_string(),
                        Field::Month => started.format("%m").to_string(),
                        Field::Day => started.format("%d").to_string(),
                        Field::Hour => started.format("%H").to_string(),
                        Field::Minute => started.format("%M").to_string(),
                        Field::Second => started.format("%S").to_string(),
                    };
                    stem.push_str(&value);
                }
            }
        }
        finish(&stem)
    }
}

/// A value as a part of a file name: whatever is not allowed becomes `_`,
/// and it is cut short. Empty stays empty.
fn part(value: &str) -> String {
    let safe: String = value
        .trim()
        .chars()
        .map(|c| {
            if forbidden_in_file_names(c) || is_format_character(c) {
                '_'
            } else {
                c
            }
        })
        .collect();
    cut(&safe, MAX_VALUE).to_owned()
}

/// Characters that hide or reorder text, or end a line: every Unicode
/// format character (Cf), line separator (Zl) and paragraph separator (Zp),
/// the Cf ranges written out. A name must show what it is.
pub(crate) fn is_format_character(c: char) -> bool {
    matches!(
        c,
        '\u{ad}'
            | '\u{600}'..='\u{605}'
            | '\u{61c}'
            | '\u{6dd}'
            | '\u{70f}'
            | '\u{890}'..='\u{891}'
            | '\u{8e2}'
            | '\u{180e}'
            | '\u{200b}'..='\u{200f}'
            | '\u{2028}'..='\u{202e}'
            | '\u{2060}'..='\u{2064}'
            | '\u{2066}'..='\u{206f}'
            | '\u{feff}'
            | '\u{fff9}'..='\u{fffb}'
            | '\u{110bd}'
            | '\u{110cd}'
            | '\u{13430}'..='\u{1343f}'
            | '\u{1bca0}'..='\u{1bca3}'
            | '\u{1d173}'..='\u{1d17a}'
            | '\u{e0001}'
            | '\u{e0020}'..='\u{e007f}'
    )
}

/// The assembled name made safe as a whole: no leading dot (hidden files,
/// `..`), separators left over from an empty field trimmed, no trailing dot
/// or space, not a Windows device name, not too long.
fn finish(stem: &str) -> String {
    let trimmed = stem.trim_matches(|c: char| c == '.' || c == ' ' || c == '_' || c == '-');
    let mut stem = cut(trimmed, MAX_STEM).to_owned();
    while stem.ends_with(['.', ' ']) {
        stem.pop();
    }
    // `CON` and `CON.log` are the console on Windows, so a name that is
    // only a device's gets a leading `_`.
    if !stem.is_empty() && is_device_name(&format!("{stem}.log")) {
        stem.insert(0, '_');
    }
    stem
}

/// The name for the `attempt`th try at a name that is already taken: the
/// number goes before `.log`.
pub(crate) fn numbered(name: &str, attempt: u32) -> String {
    match attempt {
        0 | 1 => name.to_owned(),
        n => {
            let stem = name.strip_suffix(".log").unwrap_or(name);
            format!("{stem}_{n}.log")
        }
    }
}

/// What `finish` trims from the ends of a name, and so what a name can do
/// without when a field is empty.
const SEPARATORS: [char; 4] = ['.', ' ', '_', '-'];

/// One piece of what a template can make.
#[derive(Debug, Clone, PartialEq, Eq)]
enum Token {
    Literal(String),
    /// This many digits.
    Digits(usize),
    /// Anything: a host's name, an address, a ticket.
    Any,
}

/// `stem` without a trailing `_` (or `p`, the `_part` before) and its
/// digits, if it has them.
fn strip_number(stem: &str, mark: char) -> &str {
    let digits = stem.trim_end_matches(|c: char| c.is_ascii_digit());
    if digits.len() == stem.len() {
        return stem;
    }
    match mark {
        '_' => digits.strip_suffix('_').unwrap_or(stem),
        // `_part` and at least three digits, as `part_name` writes them.
        _ if stem.len() - digits.len() < 3 => stem,
        _ => digits.strip_suffix("_part").unwrap_or(stem),
    }
}

/// `stem` without a `_part` and its digits at the end, if it has them.
fn strip_part(stem: &str) -> &str {
    strip_number(stem, 'p')
}

/// Whether `name` is made of `tokens`. A literal of only separators may be
/// missing (a name loses them when a field next to it is empty). Gives up,
/// saying no, on a pattern that takes too many tries.
fn matches_tokens(tokens: &[Token], name: &str) -> bool {
    let mut budget = 50_000_u32;
    matches_from(tokens, name, &mut budget)
}

fn matches_from(tokens: &[Token], name: &str, budget: &mut u32) -> bool {
    if *budget == 0 {
        return false;
    }
    *budget -= 1;
    let Some((token, rest)) = tokens.split_first() else {
        return name.is_empty();
    };
    match token {
        Token::Literal(text) => {
            let optional = text.chars().all(|c| SEPARATORS.contains(&c));
            name.strip_prefix(text.as_str())
                .is_some_and(|after| matches_from(rest, after, budget))
                || (optional && matches_from(rest, name, budget))
        }
        Token::Digits(count) => {
            let digits = name.bytes().take_while(u8::is_ascii_digit).count();
            digits >= *count && matches_from(rest, &name[*count..], budget)
        }
        Token::Any => (0..=name.len())
            .filter(|at| name.is_char_boundary(*at))
            .any(|at| matches_from(rest, &name[at..], budget)),
    }
}
