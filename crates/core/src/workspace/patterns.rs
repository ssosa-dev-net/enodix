//! What a saved-filter condition tests with: its alternatives compiled
//! once (a `*` pattern, a regular expression, an address prefix or range),
//! so that a filter over thousands of hosts parses nothing per host.

use std::net::IpAddr;

use regex::{RegexSet, RegexSetBuilder};

use super::filters::{Condition, MatchKind, TEXT};
use super::ADDRESS;
use crate::names;

/// The most a compiled regular expression may take (bytes); a pattern
/// needing more is refused.
const REGEX_SIZE_LIMIT: usize = 256 * 1024;
/// The longest pattern or text accepted (characters).
const PATTERN_LIMIT: usize = 1000;
/// The most characters of a condition's regular expressions together: about
/// what fits in [`REGEX_SIZE_LIMIT`], which is only looked at once all of them
/// are read.
const REGEX_TEXT_LIMIT: usize = 10_000;
/// The most values of a condition.
const VALUES_LIMIT: usize = 10_000;

/// A condition's alternatives, ready to test a field's value.
pub(super) enum Matcher {
    /// Free text: each alternative is words that must each be part of some
    /// field of the host (lower case).
    Text(Vec<Vec<String>>),
    /// `*` patterns, lower case, matched against the whole value.
    Glob(Vec<String>),
    /// Regular expressions, ignoring case, found anywhere in the value.
    Regex(RegexSet),
    /// Address ranges (a prefix is one).
    Net(Vec<Net>),
}

/// The addresses from `low` to `high`, of one family.
pub(super) struct Net {
    v6: bool,
    low: u128,
    high: u128,
}

/// Whether `address` (parsed once) is in any of `nets`.
pub(super) fn in_any(nets: &[Net], address: &str) -> bool {
    number(address).is_some_and(|(v6, n)| {
        nets.iter()
            .any(|net| net.v6 == v6 && net.low <= n && n <= net.high)
    })
}

/// An address as its family (true for IPv6) and number; hostnames and
/// anything else are not addresses. An IPv4-mapped IPv6 address
/// (`::ffff:10.0.0.1`) counts as the IPv4 address.
fn number(text: &str) -> Option<(bool, u128)> {
    match parse(text)? {
        IpAddr::V4(address) => Some((false, u32::from(address) as u128)),
        IpAddr::V6(address) => Some(match address.to_ipv4_mapped() {
            Some(v4) => (false, u32::from(v4) as u128),
            None => (true, u128::from(address)),
        }),
    }
}

fn parse(text: &str) -> Option<IpAddr> {
    let text = text.trim();
    let text = text
        .strip_prefix('[')
        .and_then(|t| t.strip_suffix(']'))
        .unwrap_or(text);
    let text = text.split('%').next().unwrap_or(text);
    text.parse().ok()
}

fn address(text: &str) -> Result<(bool, u128), String> {
    number(text).ok_or_else(|| format!("`{}` is not an IP address", text.trim()))
}

fn prefix(text: &str) -> Result<Net, String> {
    let (base, length) = match text.split_once('/') {
        Some((base, length)) => (base, Some(length.trim())),
        None => (text, None),
    };
    let (v6, n) = address(base)?;
    // A prefix written as `::ffff:a.b.c.d/n` is the IPv4 prefix `a.b.c.d/(n-96)`.
    let mapped = parse(base).is_some_and(|ip| matches!(ip, IpAddr::V6(_))) && !v6;
    let bits: u32 = if v6 { 128 } else { 32 };
    let length = match length {
        None => bits,
        Some(length) if mapped => length
            .parse::<u32>()
            .ok()
            .filter(|length| (96..=128).contains(length))
            .map(|length| length - 96)
            .ok_or_else(|| format!("`{length}` is not a prefix length from 96 to 128"))?,
        Some(length) => length
            .parse::<u32>()
            .ok()
            .filter(|length| *length <= bits)
            .ok_or_else(|| format!("`{length}` is not a prefix length from 0 to {bits}"))?,
    };
    let host_bits = bits - length;
    let host_mask = if host_bits == 0 {
        0
    } else {
        u128::MAX >> (128 - host_bits)
    };
    Ok(Net {
        v6,
        low: n & !host_mask,
        high: n | host_mask,
    })
}

fn range(text: &str) -> Result<Net, String> {
    let (first, last) = text
        .split_once('-')
        .ok_or_else(|| format!("`{text}` is not a range: write `first-last`"))?;
    let (v6, low) = address(first)?;
    let (v6_last, high) = address(last)?;
    if v6 != v6_last {
        return Err(format!("`{text}` mixes IPv4 and IPv6"));
    }
    if low > high {
        return Err(format!("`{text}` ends before it starts"));
    }
    Ok(Net { v6, low, high })
}

/// The reason of a regex error: the last line of its message.
fn reason(error: &regex::Error) -> String {
    if matches!(error, regex::Error::CompiledTooBig(_)) {
        return "the expression is too large".into();
    }
    let text = error.to_string();
    let line = text
        .lines()
        .rev()
        .find(|line| !line.trim().is_empty())
        .unwrap_or("invalid");
    line.trim().trim_start_matches("error:").trim().to_string()
}

/// `condition`'s alternatives compiled, or why they are not valid: the
/// first reason is what a user is told.
pub(super) fn compile(condition: &Condition) -> Result<Matcher, String> {
    let field = condition.field.trim();
    let values: Vec<&str> = std::iter::once(condition.value.as_str())
        .chain(condition.alternatives.iter().map(String::as_str))
        .map(str::trim)
        .collect();
    if values.iter().any(|value| value.is_empty()) {
        return Err(format!("`{field}` has no value"));
    }
    if values.len() > VALUES_LIMIT {
        return Err(format!("`{field}` has more than {VALUES_LIMIT} values"));
    }
    let lengths = values.iter().map(|value| value.chars().count());
    if let Some(long) = lengths.clone().find(|length| *length > PATTERN_LIMIT) {
        return Err(format!(
            "`{field}`: the pattern is longer than {PATTERN_LIMIT} characters ({long} given)"
        ));
    }
    if field == TEXT {
        if condition.kind != MatchKind::Glob {
            return Err("`text` is searched as words; it takes no pattern kind".into());
        }
        return Ok(Matcher::Text(
            values
                .iter()
                .map(|value| {
                    names::folded(value)
                        .split_whitespace()
                        .map(str::to_string)
                        .collect()
                })
                .collect(),
        ));
    }
    if matches!(condition.kind, MatchKind::Cidr | MatchKind::Range) && field != ADDRESS {
        return Err(format!(
            "a prefix or a range applies to `{ADDRESS}`, not `{field}`"
        ));
    }
    match condition.kind {
        MatchKind::Glob => Ok(Matcher::Glob(
            values.iter().map(|value| names::folded(value)).collect(),
        )),
        MatchKind::Regex => {
            let together: usize = lengths.sum();
            if together > REGEX_TEXT_LIMIT {
                return Err(format!(
                    "`{field}`: its expressions are longer than {REGEX_TEXT_LIMIT} characters \
                     together ({together} given)"
                ));
            }
            RegexSetBuilder::new(&values)
                .case_insensitive(true)
                .size_limit(REGEX_SIZE_LIMIT)
                .dfa_size_limit(REGEX_SIZE_LIMIT * 4)
                .build()
                .map(Matcher::Regex)
                .map_err(|error| format!("`{field}`: bad regular expression: {}", reason(&error)))
        }
        MatchKind::Cidr => values
            .iter()
            .map(|value| prefix(value))
            .collect::<Result<_, _>>()
            .map(Matcher::Net)
            .map_err(|error| format!("`{field}`: bad address prefix: {error}")),
        MatchKind::Range => values
            .iter()
            .map(|value| range(value))
            .collect::<Result<_, _>>()
            .map(Matcher::Net)
            .map_err(|error| format!("`{field}`: bad address range: {error}")),
    }
}
