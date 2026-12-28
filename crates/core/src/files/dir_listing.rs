//! What `dir` prints on a Cisco device, read strictly (#689): IOS and
//! IOS-XE have no SFTP, so the Files tab shows a folder of theirs from this
//! answer, and a file job reads the free space from it.
//!
//! The words are the device's, and they differ between models and releases.
//! So nothing is guessed: a listing is given only when every line of it is
//! understood and its end is there ([`parse`]); otherwise the caller has the
//! text itself, to show as it is. The free space has a
//! reader of its own ([`free_bytes`]), which needs no more than its one
//! line.

use std::collections::HashSet;
use std::sync::LazyLock;

use regex::Regex;
use serde::Serialize;

use super::browser::parent_folder;
use super::sftp::{EntryKind, Space};

/// A file or folder as `dir` lists it.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct DirEntry {
    pub name: String,
    pub kind: EntryKind,
    /// In bytes.
    pub size: u64,
    /// When it was changed, in the device's own words (its clock and time
    /// zone are its own); `None` where it has no date.
    pub modified: Option<String>,
}

/// A folder as `dir` lists it: folders first, then files, each by name.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct DirListing {
    /// The folder, as the device writes it: `flash:/`, `bootflash:/images/`.
    pub folder: String,
    /// The folder above it; `None` at the top of a file system.
    pub parent: Option<String>,
    pub entries: Vec<DirEntry>,
    /// The file system's space, where the device says it.
    pub space: Option<Space>,
}

/// What came of `dir`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(tag = "kind", rename_all = "camelCase")]
pub enum DirAnswer {
    Listed {
        listing: DirListing,
    },
    /// The device answered, and not every line of it was understood: why,
    /// and its text, to be shown instead of a list.
    Unread {
        reason: String,
        text: String,
    },
}

/// `Directory of flash:/images/`
static HEADER: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"^Directory of (\S+)\s*$").expect("a pattern"));

/// `   11  -rwx    11792247   Mar 1 1993 00:01:12 +00:00  c2960.bin`: a
/// number, the flags, the size, the date (or `<no date>`), then two blanks
/// and the name to the end of the line.
static ENTRY: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(
        r"^\s*\d+\s+([dl-])[r-][w-][x-]\s+(\d+)\s+(<no date>|[A-Z][a-z]{2}\s+\d{1,2}\s+\d{4}\s+\d{2}:\d{2}:\d{2}(?:\s[+-]\d{2}:\d{2})?)  (\S(?:.*\S)?)$",
    )
    .expect("a pattern")
});

/// `57671680 bytes total (43642880 bytes free)`
static TOTAL: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"^\s*(\d+) bytes total \((\d+) bytes free\)\s*$").expect("a pattern")
});

/// `43642880 bytes free`, as NX-OS says it, on a line of its own.
static FREE_ALONE: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"^\s*(\d+) bytes free\s*$").expect("a pattern"));

/// File systems that are other machines, or a serial line: IOS names them as
/// it names its own.
const ELSEWHERE: [&str; 9] = [
    "ftp", "http", "https", "rcp", "scp", "sftp", "tftp", "xmodem", "ymodem",
];

/// The longest path `dir` is asked about.
const PATH_MAX: usize = 512;

/// Whether `path` is on another machine (`tftp://192.0.2.1/x`): a device
/// told to look at it might ask there.
pub(super) fn elsewhere(path: &str) -> bool {
    path.split_once(':').is_some_and(|(system, rest)| {
        rest.starts_with("//")
            || ELSEWHERE
                .iter()
                .any(|name| name.eq_ignore_ascii_case(system.trim()))
    })
}

/// The command that lists `path`, a file system or a folder of one
/// (`flash:`, `flash:/images`). The device's own command line reads it, and
/// no quoting is trusted to get through that: a path that does not begin
/// with a file system's name, or that holds anything but letters, digits
/// and `/ . _ - + @ ~ ,`, is refused with why, and nothing is sent.
pub(super) fn command(path: &str) -> Result<String, String> {
    let path = path.trim();
    let refused = |why: &str| Err(format!("{path:?} cannot be listed: {why}"));
    let Some((system, rest)) = path.split_once(':') else {
        return refused("it must begin with a file system, like flash: or bootflash:");
    };
    let named = system.starts_with(|c: char| c.is_ascii_alphanumeric())
        && system
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || matches!(c, '-' | '_'));
    if !named {
        return refused("it must begin with a file system, like flash: or bootflash:");
    }
    if elsewhere(path) {
        return refused("only the device's own file systems are");
    }
    let plain = |c: char| {
        c.is_ascii_alphanumeric() || matches!(c, '/' | '.' | '_' | '-' | '+' | '@' | '~' | ',')
    };
    if let Some(other) = rest.chars().find(|c| !plain(*c)) {
        return refused(&format!(
            "the device's command line cannot be trusted with {other:?} in a path"
        ));
    }
    if path.len() > PATH_MAX {
        return refused("the path is too long");
    }
    Ok(format!("dir {path}"))
}

/// The line in which the device refused `dir` (`%Error opening flash:/x (No
/// such file or directory)`, `% Invalid input detected`), when it gave no
/// listing at all: the last such line, as a login banner comes before it.
pub(super) fn refusal(answer: &str) -> Option<&str> {
    let lines = || answer.lines().map(str::trim);
    if lines().any(|line| HEADER.is_match(line)) {
        return None;
    }
    lines().rfind(|line| line.starts_with('%'))
}

/// The folder in what `dir` printed, or why it cannot be read with
/// certainty: every line from the header on must be the header, an entry,
/// the line of the file system's space or one `ignored` matches (a clock
/// line before each answer), and the last of them must be there, or the
/// answer was cut. What comes before the header is no part of the listing:
/// IOS-XE prints the login banner there. A header that a banner holds makes
/// the list unread, as the device's own comes after it.
pub fn parse(answer: &str, ignored: Option<&Regex>) -> Result<DirListing, String> {
    let mut folder: Option<String> = None;
    let mut entries: Vec<DirEntry> = Vec::new();
    let mut names: HashSet<String> = HashSet::new();
    let mut said_empty = false;
    // `Some` once the end was read, with the space if the device says it.
    let mut end: Option<Option<Space>> = None;
    for line in answer.lines() {
        // `lines` takes one `\r` with the `\n`; a device may send more.
        let line = line.trim_end_matches('\r');
        if line.trim().is_empty() || ignored.is_some_and(|ignored| ignored.is_match(line)) {
            continue;
        }
        let odd = || format!("this line is not one the app knows: {}", shown(line));
        if end.is_some() {
            return Err(odd());
        }
        if folder.is_none() {
            let Some(header) = HEADER.captures(line.trim()) else {
                continue;
            };
            let named = header[1].to_owned();
            // `dir` of a file names the file here, with no `/` at the end.
            if !(named.ends_with('/') || named.ends_with(':')) {
                return Err(format!(
                    "it does not say that {} is a folder",
                    shown(&named)
                ));
            }
            command(&named).map_err(|_| odd())?;
            folder = Some(named);
        } else if let Some(entry) = ENTRY.captures(line) {
            let name = &entry[4];
            if !fits(name) {
                return Err(odd());
            }
            if !names.insert(name.to_owned()) {
                return Err(format!("it lists {} twice", shown(name)));
            }
            entries.push(DirEntry {
                name: name.to_owned(),
                kind: match &entry[1] {
                    "d" => EntryKind::Folder,
                    "l" => EntryKind::Link,
                    _ => EntryKind::File,
                },
                size: entry[2].parse().map_err(|_| odd())?,
                modified: (&entry[3] != "<no date>")
                    .then(|| entry[3].split_whitespace().collect::<Vec<_>>().join(" ")),
            });
        } else if let Some(space) = TOTAL.captures(line) {
            let number = |at: usize| space[at].parse::<u64>().map_err(|_| odd());
            let (total, free) = (number(1)?, number(2)?);
            if free > total {
                return Err(odd());
            }
            end = Some(Some(Space { free, total }));
        } else {
            match line.trim() {
                "No files in directory" if entries.is_empty() => said_empty = true,
                "No space information available" => end = Some(None),
                _ => return Err(odd()),
            }
        }
    }
    let folder = folder.ok_or("it holds no listing")?;
    let space = end.ok_or("its end is missing")?;
    if said_empty && !entries.is_empty() {
        return Err("it says the folder is empty and lists files in it".into());
    }
    entries.sort_by(|a, b| {
        (a.kind != EntryKind::Folder)
            .cmp(&(b.kind != EntryKind::Folder))
            .then_with(|| a.name.to_lowercase().cmp(&b.name.to_lowercase()))
            .then_with(|| a.name.cmp(&b.name))
    });
    Ok(DirListing {
        parent: above(&folder),
        folder,
        entries,
        space,
    })
}

/// The free bytes of the file system in what `dir` printed, on IOS
/// (`... bytes total (N bytes free)`) and on NX-OS (`N bytes free`), or why
/// they cannot be told. Read whatever the rest of the answer holds, only
/// from a whole line (a file may be named `x (9 bytes free)`), and only when
/// exactly one says it.
pub(crate) fn free_bytes(answer: &str) -> Result<u64, String> {
    let mut found = answer.lines().filter_map(|line| {
        TOTAL
            .captures(line)
            .map(|said| (said.get(2), said.get(1)))
            .or_else(|| FREE_ALONE.captures(line).map(|said| (said.get(1), None)))
    });
    let Some((free, total)) = found.next() else {
        return Err("the device's answer does not say how many bytes are free".into());
    };
    if found.next().is_some() {
        return Err("the device's answer says more than once how many bytes are free".into());
    }
    let number = |digits: regex::Match<'_>| {
        digits
            .as_str()
            .parse::<u64>()
            .map_err(|_| "the space in the device's answer is too large a number".to_owned())
    };
    let free = free.map(number).transpose()?.unwrap_or_default();
    match total.map(number).transpose()? {
        Some(total) if free > total => {
            Err("the device's answer says that more bytes are free than there are".into())
        }
        _ => Ok(free),
    }
}

/// Whether `name` can be one name in a folder: a device's words go into the
/// path of a fetch.
fn fits(name: &str) -> bool {
    super::browser::listed_name(name).is_ok()
        && !name.contains(':')
        && !name
            .chars()
            .any(|c| c.is_control() || crate::platform::invisible(c))
}

/// The folder above `folder`, written as the device writes one.
fn above(folder: &str) -> Option<String> {
    let bare = folder.trim_end_matches('/');
    if bare.ends_with(':') {
        return None;
    }
    parent_folder(bare)
}

/// `text` of the device's, short, in a sentence of the app's.
fn shown(text: &str) -> String {
    format!("{:?}", crate::session::device_text(text.trim(), 80, false))
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A Catalyst 2960, IOS 12.2.
    const C2960: &str = "Directory of flash:/\r\n\r\n    2  -rwx        1048   Mar 1 1993 00:01:12 +00:00  multiple-fs\r\n    3  drwx         512   Mar 1 1993 00:11:20 +00:00  c2960-lanbasek9-mz.122-55.SE\r\n  573  -rwx        2072  Mar 11 1993 21:14:05 +00:00  vlan.dat\r\n\r\n32514048 bytes total (20883968 bytes free)\r\n";
    /// A CSR 1000v, IOS-XE.
    const CSR: &str = "Directory of bootflash:/\n\n   11  drwx            16384   Nov 25 2026 19:02:11 +00:00  lost+found\n   12  -rw-        407191392   Nov 25 2026 19:03:40 +00:00  csr1000v-mono-universalk9.17.03.08a.SPA.pkg\n193537  drwx             4096   Nov 25 2026 19:05:01 +00:00  .installer\n   13  -rw-              157   Dec 25 2026 21:40:59 +00:00  my file.txt\n\n7897796608 bytes total (6785331200 bytes free)\n";

    fn names(listing: &DirListing) -> Vec<&str> {
        listing.entries.iter().map(|e| e.name.as_str()).collect()
    }

    #[test]
    fn a_place_on_another_machine_is_told_from_the_devices_own() {
        for path in ["tftp://192.0.2.1/x", "FTP:/x", "abc://192.0.2.1/x"] {
            assert!(elsewhere(path), "{path}");
        }
        for path in ["flash:/x", "bootflash:x", "/var/tmp/x", "x"] {
            assert!(!elsewhere(path), "{path}");
        }
        let how = super::super::SpaceCheck::Command {
            template: "dir {folder}".into(),
            errors: None,
            ignored: None,
        };
        assert!(how.line("tftp://192.0.2.1/x").is_err());
        assert_eq!(how.line("flash:/x").unwrap(), "dir flash:/");
    }

    #[test]
    fn a_folder_is_read_with_its_sizes_dates_and_space() {
        let listing = parse(C2960, None).unwrap();
        assert_eq!(listing.folder, "flash:/");
        assert_eq!(listing.parent, None);
        assert_eq!(
            names(&listing),
            ["c2960-lanbasek9-mz.122-55.SE", "multiple-fs", "vlan.dat"]
        );
        assert_eq!(listing.entries[0].kind, EntryKind::Folder);
        assert_eq!(listing.entries[2].size, 2072);
        assert_eq!(
            listing.entries[2].modified.as_deref(),
            Some("Mar 11 1993 21:14:05 +00:00")
        );
        assert_eq!(
            listing.space,
            Some(Space {
                free: 20_883_968,
                total: 32_514_048
            })
        );
        let listing = parse(CSR, None).unwrap();
        assert_eq!(
            names(&listing),
            [
                ".installer",
                "lost+found",
                "csr1000v-mono-universalk9.17.03.08a.SPA.pkg",
                "my file.txt"
            ]
        );
    }

    #[test]
    fn no_date_an_empty_folder_and_no_space_are_read() {
        let nvram = "Directory of nvram:/\n\n  190  -rw-        2123                    <no date>  startup-config\n\n262144 bytes total (258974 bytes free)\n";
        let listing = parse(nvram, None).unwrap();
        assert_eq!(listing.entries[0].modified, None);
        let empty = "Directory of flash:/images/\n\nNo files in directory\n\n32514048 bytes total (20883968 bytes free)\n";
        let listing = parse(empty, None).unwrap();
        assert!(listing.entries.is_empty());
        assert_eq!(listing.parent.as_deref(), Some("flash:/"));
        let system = "Directory of system:/\n\n    2  dr-x           0                    <no date>  memory\n\nNo space information available\n";
        assert_eq!(parse(system, None).unwrap().space, None);
    }

    #[test]
    fn the_folder_above_goes_up_to_the_file_system() {
        assert_eq!(above("flash:/a/b/").as_deref(), Some("flash:/a"));
        assert_eq!(above("flash:/a/").as_deref(), Some("flash:/"));
        assert_eq!(above("flash:/"), None);
        assert_eq!(above("flash:"), None);
    }

    #[test]
    fn a_line_that_is_not_known_or_a_missing_end_gives_no_listing() {
        // Cut anywhere before its end, no part of it is taken for the whole.
        for cut in 0..C2960.trim_end().len() {
            assert!(parse(&C2960[..cut], None).is_err(), "cut at {cut}");
        }
        let with = |line: &str| C2960.replace("vlan.dat\r\n", &format!("vlan.dat\r\n{line}\r\n"));
        for line in [
            " --More-- ",
            "%Error reading flash (I/O error)",
            "  574  -rwx        lots  Mar 11 1993 21:14:05 +00:00  x",
            "  574  -rwx  99999999999999999999999  Mar 11 1993 21:14:05 +00:00  x",
            "  574  -rwx        2072  Mar 11 1993 21:14:05 +00:00  vlan.dat",
            "  574  -rwx        2072  Mar 11 1993 21:14:05 +00:00  ..",
            "  574  -rwx        2072  Mar 11 1993 21:14:05 +00:00  a/b",
            "  574  -rwx        2072  Mar 11 1993 21:14:05 +00:00  nvram:x",
            "  574  -rwx        2072  Mar 11 1993 21:14:05 +00:00  a\u{202e}b",
            "  574  -rwx        2072  Mar 11 1993 21:14:05 +00:00  a\u{1b}[2Jb",
            "  574  -rwx        2072  Mar 11 1993 21:14:05 +00:00  trailing ",
            "  574  -rwx        2072  Mar 11 1993 21:14:05 +00:00   three-blanks",
        ] {
            assert!(parse(&with(line), None).is_err(), "{line:?}");
        }
        assert!(parse(&format!("{C2960}r1#"), None).is_err());
        let more_free_than_all = C2960.replace("(20883968", "(99999999");
        assert!(parse(&more_free_than_all, None).is_err());
    }

    #[test]
    fn a_file_is_not_taken_for_a_folder_that_holds_it() {
        let file = "Directory of flash:/vlan.dat\n\n  573  -rwx        2072  Mar 11 1993 21:14:05 +00:00  vlan.dat\n\n32514048 bytes total (20883968 bytes free)\n";
        assert!(parse(file, None).unwrap_err().contains("not say that"));
    }

    #[test]
    fn the_clock_lines_before_an_answer_are_left_out() {
        let ignored = Regex::new("^(Load for five secs|Time source is)").unwrap();
        let answer = format!(
            "Load for five secs: 1%/0%; one minute: 1%\nTime source is NTP, 10:41:05.123 UTC\n\n{C2960}"
        );
        assert_eq!(parse(&answer, Some(&ignored)).unwrap().entries.len(), 3);
        // Inside the listing only a line that the platform names is.
        let inside = C2960.replace("\r\n\r\n", "\r\nTime source is NTP, 10:41\r\n");
        assert!(parse(&inside, None).is_err());
        assert_eq!(parse(&inside, Some(&ignored)).unwrap().entries.len(), 3);
    }

    /// IOS-XE 17.3 with `banner motd` prints it before the answer to a
    /// command that has a channel of its own.
    #[test]
    fn a_login_banner_before_the_listing_is_left_out() {
        let banner = "\r\n*** Lab router ***\r\n% Authorised users only\r\n";
        let answer = format!("{banner}{CSR}");
        assert_eq!(parse(&answer, None), parse(CSR, None));
        assert_eq!(refusal(&answer), None);
        assert_eq!(free_bytes(&answer), Ok(6_785_331_200));
        // One that looks like a listing: which is the device's cannot be told.
        let posing = format!("{C2960}{CSR}");
        assert!(parse(&posing, None).is_err());
        assert!(parse(&format!("Directory of flash:/\r\n{CSR}"), None).is_err());
        assert_eq!(parse(banner, None).unwrap_err(), "it holds no listing");
    }

    #[test]
    fn a_refusal_is_the_devices_line_and_never_one_inside_a_listing() {
        let gone = "%Error opening flash:/x (No such file or directory)\r\n";
        assert_eq!(
            refusal(gone),
            Some("%Error opening flash:/x (No such file or directory)")
        );
        let low = "dir flash:\n     ^\n% Invalid input detected at '^' marker.\n";
        assert_eq!(
            refusal(low),
            Some("% Invalid input detected at '^' marker.")
        );
        assert_eq!(refusal(&format!("{C2960}%Error reading")), None);
        // Not what a banner before it says.
        let bannered = format!("% Authorised users only\r\n{gone}");
        assert_eq!(refusal(&bannered), refusal(gone));
    }

    #[test]
    fn only_a_plain_path_of_the_devices_own_goes_into_the_command() {
        for path in [
            "flash:",
            "flash:/",
            "flash-2:/a",
            "bootflash:images/x-1_2.d",
        ] {
            assert_eq!(command(path).unwrap(), format!("dir {path}"));
        }
        assert_eq!(command(" flash: ").unwrap(), "dir flash:");
        for path in [
            "",
            "/all",
            "/recursive flash:",
            "all-filesystems",
            ":",
            "-x:",
            "flash:a b",
            "flash: | redirect tftp:x",
            "flash:x\nreload",
            "flash:x?",
            "flash:x;y",
            "flash:'x'",
            "flash:é",
            "tftp://192.0.2.1/x",
            "flash://x",
            "TFTP:/192.0.2.1/x",
            "ftp:",
            "a b:",
        ] {
            assert!(command(path).is_err(), "{path:?}");
        }
        assert!(command(&format!("flash:{}", "a".repeat(600))).is_err());
    }

    #[test]
    fn the_free_bytes_are_read_only_from_one_place() {
        assert_eq!(free_bytes(C2960), Ok(20_883_968));
        let nxos = "       4096    Dec 01 10:11:12 2026  .rpmstore/\n\nUsage for bootflash://sup-local\n 5038055424 bytes used\r\n48639610880 bytes free\r\n53677666304 bytes total\r\n";
        assert_eq!(free_bytes(nxos), Ok(48_639_610_880));
        // Entries that nobody can read do not matter.
        assert_eq!(free_bytes("???\n9 bytes total (5 bytes free)"), Ok(5));
        // A name is not the device's word.
        let name = "   12  -rw-   1   Dec 25 2026 21:40:59 +00:00  x (99 bytes free)";
        assert!(free_bytes(name).is_err());
        assert_eq!(free_bytes(&format!("{name}\r\n{C2960}")), Ok(20_883_968));
        assert!(free_bytes("5 bytes total (9 bytes free)")
            .unwrap_err()
            .contains("than there are"));
        for none in [
            "",
            "12 bytes free of dust",
            "bytes free",
            "-5 bytes free",
            "(-5 bytes free)",
        ] {
            assert!(free_bytes(none).unwrap_err().contains("not say"), "{none}");
        }
        let two = format!("{C2960}{C2960}");
        assert!(free_bytes(&two).unwrap_err().contains("more than once"));
        assert!(free_bytes("99999999999999999999999 bytes free")
            .unwrap_err()
            .contains("too large"));
    }
}
