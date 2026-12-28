//! TextFSM templates, as Google's own engine reads them: the options of the
//! values, the actions of the rules, what is refused, and the patterns
//! written for Python. Every sample of ntc-templates is compared with that
//! engine by `npm run ntc-templates compare`.

use std::time::{Duration, Instant};

use enodix_core::tables::textfsm::{Cell, Item, ReadError, Table, Template};

const LIMIT: Duration = Duration::from_secs(20);

fn read(template: &str, text: &str) -> Table {
    let template = Template::new(template).unwrap_or_else(|error| panic!("{error}"));
    template.read(text, LIMIT).unwrap()
}

/// The rows as texts, lists as `a+b`.
fn rows(template: &str, text: &str) -> Vec<Vec<String>> {
    let cell = |cell: Cell| match cell {
        Cell::Text(text) => text,
        Cell::List(items) => {
            let items = items.into_iter().map(|item| match item {
                Item::Text(text) => text,
                Item::Groups(groups) => format!("{groups:?}"),
            });
            items.collect::<Vec<_>>().join("+")
        }
    };
    let rows = read(template, text).rows.into_iter();
    rows.map(|row| row.into_iter().map(cell).collect())
        .collect()
}

fn refused(template: &str) -> String {
    Template::new(template).unwrap_err().to_string()
}

#[test]
fn filldown_fillup_and_required_fill_and_drop_rows() {
    let template = "\
# a comment
Value Filldown SLOT (\\d+)
Value Required PORT (\\S+)
Value Fillup SPEED (\\d+G)

Start
  # another
  ^Slot ${SLOT}
  ^port ${PORT}$$ -> Record
  ^port ${PORT} ${SPEED}$$ -> Record
";
    let text = "Slot 1\nport a\nport b 10G\nSlot 2\nport c\nport d 40G\n";
    assert_eq!(
        rows(template, text),
        [
            ["1", "a", "10G"],
            ["1", "b", "10G"],
            ["2", "c", "40G"],
            ["2", "d", "40G"],
        ]
    );
}

#[test]
fn the_end_of_the_text_records_unless_the_template_says_otherwise() {
    let start = "Value NAME (\\w+)\n\nStart\n  ^name ${NAME}\n";
    assert_eq!(rows(start, "name a\nname b\n"), [["b"]]);
    assert!(rows(&format!("{start}\nEOF\n"), "name a\n").is_empty());
    let ends = "Value NAME (\\w+)\n\nStart\n  ^name ${NAME}\n  ^stop -> End\n";
    assert!(rows(ends, "name a\nstop\nname b\n").is_empty());
    // A line that leads to `EOF` records what is there.
    let eof = "Value NAME (\\w+)\n\nStart\n  ^name ${NAME}\n  ^stop -> EOF\n";
    assert_eq!(rows(eof, "name a\nstop\nname b\n"), [["a"]]);
}

#[test]
fn a_list_collects_and_keeps_the_groups_inside_it() {
    let template = "\
Value NAME (\\w+)
Value List VLANS (\\d+)
Value List PEERS ((?P<peer>\\w+)=(?P<state>up)?)

Start
  ^name ${NAME}
  ^vlan ${VLANS} -> Continue
  ^vlan \\d+ ${VLANS}
  ^peer ${PEERS}
  ^! -> Record
";
    let table = read(
        template,
        "name a\nvlan 1 2\npeer x=up\npeer y=\n!\nname b\n!\n",
    );
    let text = |text: &str| Item::Text(text.into());
    assert_eq!(table.rows[0][1], Cell::List(vec![text("1"), text("2")]));
    let Cell::List(peers) = &table.rows[0][2] else {
        panic!("{:?}", table.rows[0]);
    };
    let Item::Groups(second) = &peers[1] else {
        panic!("{peers:?}");
    };
    assert_eq!(second["peer"].as_deref(), Some("y"));
    assert_eq!(second["state"], None);
    // The next record starts with an empty list.
    assert_eq!(table.rows[1][1], Cell::List(vec![]));
}

#[test]
fn states_clear_and_error_do_as_they_say() {
    let template = "\
Value Filldown AREA (\\d+)
Value ID (\\S+)

Start
  ^Area ${AREA} -> Links
  ^reset -> Clearall

Links
  ^id ${ID} -> Record
  ^forget -> Clear
  ^end -> Start
  ^. -> Error \"not known\"
";
    let text = "id ignored\nArea 1\nid a\nid b\nend\nreset\nid c\n";
    assert_eq!(rows(template, text), [["1", "a"], ["1", "b"]]);
    let template = Template::new(template).unwrap();
    let error = template.read("Area 1\nid a\nwhat\n", LIMIT).unwrap_err();
    let ReadError::Unknown {
        line, text, said, ..
    } = error
    else {
        panic!("{error}");
    };
    assert_eq!((line, text.as_str()), (3, "what"));
    assert_eq!(said.as_deref(), Some("\"not known\""));
}

#[test]
fn patterns_are_python_s() {
    let first = |pattern: &str, text: &str| {
        let template = format!("Value V ({pattern})\n\nStart\n  ^${{V}}$$ -> Record\n");
        rows(&template, text).first().map(|row| row[0].clone())
    };
    let whole = |pattern: &str, text: &str| {
        assert_eq!(first(pattern, text).as_deref(), Some(text), "{pattern}");
    };
    // Braces that are text, and a count with no least.
    whole(r"{master:\d}", "{master:0}");
    whole(r"a{,2}b", "aab");
    assert_eq!(first(r"a{,2}b", "aaab"), None);
    // Sets hold brackets and signs that mean something here.
    whole(r"[[\]&&~~]+", "[&~]");
    whole(r"[]x]+", "]x");
    // A `-` is one of a set, or an end of a range: never a difference of two.
    whole(r"[+--]x", ",x");
    whole(r"[a-c--]+", "b-");
    whole(r"[--/]+", "./-");
    whole(r"[^--/]+", "a,");
    whole(r"[\w.-]+", "a.b-c");
    whole(r"[a\--]+", "a-");
    // Looking around, once and more than once.
    whole(r"(?!no)\w+", "yes");
    assert_eq!(first(r"(?!no)\w+", "nope"), None);
    whole(r"\w+(?<=e)+", "one");
    // Never giving back.
    assert_eq!(first(r"a++a", "aaa"), None);
    whole(r"\w+\Z", "end");
}

#[test]
fn a_template_that_cannot_be_used_says_where() {
    let start = "\n\nStart\n  ^x\n";
    for (template, said) in [
        ("Start\n  ^x\n".to_string(), "does not start with a `Value`"),
        (format!("Value Many A (x){start}"), "no option `Many`"),
        (format!("Value A x{start}"), "not in brackets"),
        (format!("Value A (\\N{{DASH}}){start}"), "names a character"),
        (
            format!("Value A ([\\N{{DASH}}]){start}"),
            "names a character",
        ),
        (format!("Value A (x\\){start}"), "not in brackets"),
        (format!("Value A (x)\nValue A (y){start}"), "twice"),
        (format!("Value A ((x){start}"), "cannot be used"),
        ("Value A (x)\n\nOther\n  ^x\n".into(), "no state `Start`"),
        (format!("Value A (x){start}   ^y\n"), "one or two spaces"),
        ("Value A (x)\n\nStart\n  ^$B\n".into(), "no value `B`"),
        ("Value A (x)\n\nStart\n  ^x$\n".into(), "written `$$`"),
        (
            "Value A (x)\n\nStart\n  ^x -> Gone\n".into(),
            "no state `Gone`",
        ),
        (
            "Value A (x)\n\nStart\n  ^x -> Continue Start\n".into(),
            "cannot go to a state",
        ),
        (
            "Value A (x)\n\nStart\n  ^x -> Do It Now\n".into(),
            "is no action",
        ),
        (
            "Value A (x)\n\nStart\n  ^x\n\nEOF\n  ^x\n".into(),
            "must have no rules",
        ),
    ] {
        let error = refused(&template);
        assert!(error.contains(said), "{template:?}: {error}");
    }
    assert!(refused("Value A (x)\n\nStart\n  ^x -> Gone\n").starts_with("line 4: "));
}

#[test]
fn a_line_that_takes_too_long_is_said_and_never_skipped() {
    // With no look-around it takes a moment, however it is written.
    let plain = "Value V (\\w+)\n\nStart\n  ^(a+)+${V}\\s$$\n";
    let line = "a".repeat(5_000);
    assert!(read(plain, &line).rows.is_empty());

    let hard = "Value V (\\w+)\n\nStart\n  ^(?=a)(a|a)*(?!a)${V}\\s$$\n";
    let hard = Template::new(hard).unwrap();
    let began = Instant::now();
    let error = hard.read(&format!("fine\n{line}\n"), LIMIT).unwrap_err();
    assert_eq!(error, ReadError::TooHard { line: 2, rule: 4 });
    assert!(began.elapsed() < LIMIT, "{:?}", began.elapsed());

    let template = Template::new(plain).unwrap();
    let error = template.read("x\n", Duration::ZERO).unwrap_err();
    assert_eq!(error, ReadError::TooLong { line: 1 });
}

#[test]
fn lines_end_as_in_python() {
    let template = "Value V (.*)\n\nStart\n  ^${V}$$ -> Record\n";
    let text = "a\r\nb\rc\u{b}d\u{85}e";
    let found: Vec<String> = rows(template, text).concat();
    assert_eq!(found, ["a", "b", "c", "d", "e"]);
}

#[test]
fn a_table_that_would_fill_the_memory_is_refused() {
    let template = Template::new(
        "Value Filldown NAME (\\S+)\nValue Required PORT (\\d+)\n\nStart\n  ^name ${NAME}\n  ^${PORT} -> Record\n",
    )
    .unwrap();
    let text = format!("name {}\n{}", "x".repeat(16_000), "1\n".repeat(50_000));
    let error = template.read(&text, LIMIT).unwrap_err();
    assert_eq!(error, ReadError::TooLarge);
    // The same rows with a short name are a table.
    let text = format!("name x\n{}", "1\n".repeat(50_000));
    assert_eq!(template.read(&text, LIMIT).unwrap().rows.len(), 50_000);
}

#[test]
fn a_value_filled_up_counts_in_every_row() {
    let template = Template::new(
        "Value NAME (\\d+)\nValue Fillup TOTAL (x+)\n\nStart\n  ^${NAME} -> Record\n  ^${TOTAL}\n\nEOF\n",
    )
    .unwrap();
    let text = |total: usize| format!("{}{}\n", "1\n".repeat(100_000), "x".repeat(total));
    let error = template.read(&text(4_000), LIMIT).unwrap_err();
    assert_eq!(error, ReadError::TooLarge);
    assert_eq!(template.read(&text(10), LIMIT).unwrap().rows.len(), 100_000);
}

#[test]
fn the_time_is_looked_at_within_a_line_too() {
    // Each rule alone is quick enough to be tried to its end.
    let rules = "  ^(?=a)(a|a)*(?!a)b\n".repeat(2_000);
    let template = Template::new(&format!("Value V (x)\n\nStart\n{rules}")).unwrap();
    let began = Instant::now();
    let error = template
        .read(&"a".repeat(16), Duration::from_millis(50))
        .unwrap_err();
    assert_eq!(error, ReadError::TooLong { line: 1 });
    assert!(began.elapsed() < LIMIT, "{:?}", began.elapsed());
}

#[test]
fn a_pattern_of_many_braces_is_read_at_once() {
    let began = Instant::now();
    Template::new(&format!(
        "Value A (x)\n\nStart\n  ^{}}}\n",
        "{".repeat(200_000)
    ))
    .unwrap();
    assert!(began.elapsed() < LIMIT, "{:?}", began.elapsed());
}

#[test]
fn a_template_that_grows_without_end_is_refused() {
    let long = "x".repeat(20_000);
    let error = refused(&format!(
        "Value A ({long})\n\nStart\n  ^{}\n",
        "$A".repeat(20_000)
    ));
    assert!(error.contains("too long"), "{error}");
    let rules: String = (0..100).map(|n| format!("  ^{n}\\w{{99}}\n")).collect();
    let error = refused(&format!("Value A (x)\n\nStart\n{rules}"));
    assert!(error.contains("together are too large"), "{error}");
}
