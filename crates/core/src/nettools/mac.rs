//! Who makes the network card with a MAC address: looked up in the list the
//! app ships (`data/mac-vendors.txt`, the IEEE's public listing, renewed for
//! each release by `scripts/mac-vendors.mjs`). Nothing is asked online.

use std::collections::HashSet;

use serde::Serialize;

static LIST: &str = include_str!("../../data/mac-vendors.txt");

/// The most addresses one text is answered for.
pub const MAX_ADDRESSES: usize = 1000;

/// The digits of the blocks the IEEE hands out, the smallest block first.
const BLOCK_DIGITS: [usize; 3] = [9, 7, 6];

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct MacAnswer {
    /// The day the list was taken from the IEEE (`2026-12-26`).
    pub list_date: String,
    /// The addresses found, in the text's order, each once.
    pub addresses: Vec<MacAddress>,
    /// The text has more than [`MAX_ADDRESSES`].
    pub more: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct MacAddress {
    /// `00:1b:54:c2:33:01`; the start of one, as far as it was given.
    pub colon: String,
    /// `00-1B-54-C2-33-01`; `None` for the start of an address, as `dotted`.
    pub hyphen: Option<String>,
    /// `001b.54c2.3301`, as Cisco writes it.
    pub dotted: Option<String>,
    /// Who the block is registered to.
    pub vendor: Option<String>,
    /// What else the address says: a group address, a virtual router, one
    /// that no maker gave.
    pub note: Option<String>,
}

/// The day the list was taken from the IEEE.
pub fn list_date() -> &'static str {
    LIST.lines()
        .find_map(|line| line.strip_prefix("# date: "))
        .unwrap_or("an unknown date")
        .trim()
}

/// Finds the MAC addresses in `text`, whatever way they are written, and
/// says whose each is: one address, or a device's whole MAC address table.
/// A text that is only the start of an address (three bytes or more) is
/// looked up too.
pub fn look_up(text: &str) -> Result<MacAnswer, String> {
    let mut seen = HashSet::new();
    let mut addresses = Vec::new();
    let mut more = false;
    let words: Vec<&str> = text
        .split(|c: char| c.is_whitespace() || ",;()[]{}<>\"'|=/".contains(c))
        .map(|word| word.trim_matches([':', '-', '.']))
        .filter(|word| !word.is_empty())
        .collect();
    let alone = match words[..] {
        [word] => digits_of(word, true),
        // One address with spaces between its bytes.
        [_, _, _, _, _, _] if words.iter().all(|word| word.len() == 2) => {
            digits_of(&words.join(":"), true)
        }
        _ => None,
    };
    for digits in alone
        .into_iter()
        .chain(words.iter().filter_map(|word| digits_of(word, false)))
    {
        if !seen.insert(digits.clone()) {
            continue;
        }
        if addresses.len() == MAX_ADDRESSES {
            more = true;
            break;
        }
        addresses.push(described(&digits));
    }
    if addresses.is_empty() {
        return Err(if words.is_empty() {
            "Type or paste a MAC address.".into()
        } else {
            "No MAC address found. One looks like 00:1b:54:c2:33:01, 001b.54c2.3301 or \
             00-1B-54-C2-33-01; its first three bytes are enough."
                .into()
        });
    }
    Ok(MacAnswer {
        list_date: list_date().to_owned(),
        addresses,
        more,
    })
}

/// The digits of the address `word` is, in upper case. `alone`: the word is
/// all there is, so 6 to 11 digits (the start of an address) and twelve
/// decimal ones, a counter among other words, count too.
fn digits_of(word: &str, alone: bool) -> Option<String> {
    let mut separators = word.chars().filter(|c| !c.is_ascii_hexdigit());
    let separator = separators.next();
    if separators.any(|other| Some(other) != separator) {
        return None;
    }
    let groups: Vec<&str> = match separator {
        Some(separator @ (':' | '-' | '.')) => word.split(separator).collect(),
        Some(_) => return None,
        None => vec![word],
    };
    // As `arp` on a Mac or BSD writes it, without a byte's leading zero.
    if separator == Some(':')
        && groups.len() == 6
        && groups.iter().all(|group| matches!(group.len(), 1 | 2))
    {
        let bytes = groups.iter().map(|group| format!("{group:0>2}"));
        return Some(bytes.collect::<String>().to_ascii_uppercase());
    }
    // Groups of four with colons are an IPv6 address.
    if separator == Some(':') && groups[0].len() == 4 {
        return None;
    }
    let digits: String = groups.concat().to_ascii_uppercase();
    let size = groups[0].len();
    let even = groups[..groups.len() - 1].iter().all(|g| g.len() == size)
        && groups[groups.len() - 1].len() <= size;
    let whole = digits.len() == 12
        && groups.iter().all(|group| group.len() == size)
        && matches!(size, 2 | 4 | 6 | 12);
    if whole {
        let counter = separator.is_none() && digits.bytes().all(|b| b.is_ascii_digit());
        return (alone || !counter).then_some(digits);
    }
    let start = (6..12).contains(&digits.len())
        && even
        && (separator.is_none() || matches!(size, 2 | 4 | 6));
    (alone && start).then_some(digits)
}

fn described(digits: &str) -> MacAddress {
    let whole = digits.len() == 12;
    let lower = digits.to_ascii_lowercase();
    let vendor = vendor(digits);
    MacAddress {
        colon: grouped(&lower, 2, ":"),
        hyphen: whole.then(|| grouped(digits, 2, "-")),
        dotted: whole.then(|| grouped(&lower, 4, ".")),
        note: note(digits, vendor.is_some()),
        vendor,
    }
}

/// `digits` (ASCII) in groups of `size`.
fn grouped(digits: &str, size: usize, separator: &str) -> String {
    let groups: Vec<&str> = (0..digits.len())
        .step_by(size)
        .map(|at| &digits[at..digits.len().min(at + size)])
        .collect();
    groups.join(separator)
}

/// Who the smallest registered block around `digits` belongs to.
fn vendor(digits: &str) -> Option<String> {
    let name = BLOCK_DIGITS
        .iter()
        .filter_map(|&length| digits.get(..length))
        .find_map(registered)?;
    Some(match name {
        "Private" => "Registered, its owner not published".into(),
        // It hands the block on in smaller ones; this part is not listed.
        "IEEE Registration Authority" if digits.len() >= 9 => {
            "A block the IEEE shares out, this part not registered".into()
        }
        name => name.to_owned(),
    })
}

/// The name on the line of the block `prefix`: the list is sorted, so the
/// text itself is searched, by halves.
fn registered(prefix: &str) -> Option<&'static str> {
    let (mut low, mut high) = (0, LIST.len());
    while low < high {
        let middle = low + (high - low) / 2;
        let bytes = LIST.as_bytes();
        // The line `middle` is in. A line end is never inside a character.
        let start = bytes[..middle]
            .iter()
            .rposition(|&b| b == b'\n')
            .map_or(0, |at| at + 1);
        let end = bytes[middle..]
            .iter()
            .position(|&b| b == b'\n')
            .map_or(LIST.len(), |at| middle + at);
        let line = &LIST[start..end];
        // The remarks at the top sort before every block, as `#` does.
        let (found, name) = line.split_once('\t').unwrap_or((line, ""));
        match found.cmp(prefix) {
            std::cmp::Ordering::Equal => return Some(name.trim_end()),
            std::cmp::Ordering::Less => low = end + 1,
            std::cmp::Ordering::Greater => high = start,
        }
    }
    None
}

/// What the address says besides its maker.
fn note(digits: &str, registered: bool) -> Option<String> {
    let byte = |at: usize| {
        digits
            .get(at * 2..at * 2 + 2)
            .and_then(|pair| u8::from_str_radix(pair, 16).ok())
    };
    let first = byte(0)?;
    let last = byte(5);
    let starts = |prefix: &str| digits.starts_with(prefix);
    if digits == "FFFFFFFFFFFF" {
        return Some("Broadcast: every device on the network".into());
    }
    if first & 1 == 1 {
        return Some(
            if starts("01005E") {
                "IPv4 multicast group"
            } else if starts("3333") {
                "IPv6 multicast group"
            } else if digits == "0180C2000000" {
                "Spanning tree (STP)"
            } else if digits == "0180C200000E" {
                "LLDP"
            } else if digits == "0180C2000002" {
                "LACP and other slow protocols"
            } else if digits == "01000CCCCCCC" {
                "Cisco CDP, VTP and UDLD"
            } else if digits == "01000CCCCCCD" {
                "Cisco per-VLAN spanning tree (PVST+)"
            } else {
                "Multicast: a group of devices, not one"
            }
            .into(),
        );
    }
    if let Some(last) = last {
        if starts("00005E0001") {
            return Some(format!("Virtual router: VRRP group {last} (IPv4)"));
        }
        if starts("00005E0002") {
            return Some(format!("Virtual router: VRRP group {last} (IPv6)"));
        }
        if starts("00000C07AC") {
            return Some(format!("Virtual router: HSRP group {last}"));
        }
        if starts("00000C9FF") || starts("000573A00") {
            let group = u16::from_str_radix(&digits[9..], 16).ok()?;
            let version = if starts("00000C") { "IPv4" } else { "IPv6" };
            return Some(format!(
                "Virtual router: HSRP version 2 group {group} ({version})"
            ));
        }
    }
    // A few old blocks were registered with that bit set.
    (first & 2 == 2 && !registered).then(|| {
        "Set by software, not by a maker: a virtual machine, a bond, or a phone or laptop hiding \
         its own"
            .into()
    })
}
