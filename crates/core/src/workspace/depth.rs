//! Refusing YAML nested very deep before it is read (#132).
//!
//! The YAML library takes time quadratic in the depth of nesting: a file of
//! 100 000 `[` took 35 s to be refused. No inventory file needs more than a
//! handful of levels (a host's `custom` or `serial` mapping is two, a saved
//! job's answers three), so a file nested deeper than [`MAX_NESTING`] is a
//! problem at once.
//!
//! The levels are counted by the parser that the library itself reads with,
//! which is stopped at the first level too many: a look at the text alone
//! took some of it for a quoted text or a marker line and missed what was
//! nested in it (#601).

use std::collections::HashMap;
use std::ops::ControlFlow;

use super::in_place::outline::{each_event, What};

/// The deepest nesting a workspace file may have.
pub(crate) const MAX_NESTING: usize = 32;

/// Whether `text` nests deeper than `limit` levels. No, for a text that is
/// no YAML before it gets there: reading that stops at the same place.
pub(crate) fn nested_deeper_than(text: &str, limit: usize) -> bool {
    let mut depth = 0usize;
    let mut deeper = false;
    each_event(text, |event| {
        match event.what {
            What::Sequence { .. } | What::Mapping { .. } => depth += 1,
            What::End => depth = depth.saturating_sub(1),
            What::Scalar(_) | What::Alias => {}
        }
        deeper = depth > limit;
        if deeper {
            ControlFlow::Break(())
        } else {
            ControlFlow::Continue(())
        }
    });
    deeper
}

/// How much the aliases (`*name`) of a file may add to it, in bytes. One that
/// repeats twenty settings for ten thousand hosts adds a third of it.
const MOST_EXPANDED: usize = 64 * 1024 * 1024;

/// About what a value takes beside its text once it is read.
const VALUE: usize = 64;

/// Refuses `text` if its aliases stand for more than [`MOST_EXPANDED`]: each
/// becomes a copy of what it names as the file is read.
pub(crate) fn refuse_expanding(text: &str) -> Result<(), String> {
    if !text.contains('*') {
        return Ok(());
    }
    // What each name stands for, and each open collection holds so far.
    let mut named: HashMap<String, usize> = HashMap::new();
    let mut open: Vec<(Option<String>, usize)> = Vec::new();
    let mut added = 0usize;
    each_event(text, |event| {
        let (name, size) = match event.what {
            What::Sequence { .. } | What::Mapping { .. } => {
                open.push((event.anchor, VALUE));
                return ControlFlow::Continue(());
            }
            What::End => open.pop().unwrap_or_default(),
            What::Scalar(_) => (event.anchor, VALUE + event.span.len()),
            What::Alias => {
                let name = event.anchor.unwrap_or_default();
                let size = named.get(&name).copied().unwrap_or_default();
                added = added.saturating_add(size);
                (None, size)
            }
        };
        if let Some((_, holds)) = open.last_mut() {
            *holds = holds.saturating_add(size);
        }
        if let Some(name) = name {
            named.insert(name, size);
        }
        if added > MOST_EXPANDED {
            ControlFlow::Break(())
        } else {
            ControlFlow::Continue(())
        }
    });
    if added > MOST_EXPANDED {
        return Err(format!(
            "its aliases (`*name`) stand for more than {} MB, so it is not read",
            MOST_EXPANDED / (1024 * 1024)
        ));
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    /// What stands before the deep part, and how many levels it opens.
    const BEFORE: [(&str, usize); 16] = [
        ("", 0),
        ("a: ", 1),
        ("a:\n- ", 2),
        ("--- ", 0),
        ("---a: ", 1),
        ("--- {a: ", 1),
        ("a: 1\n...\n--- ", 0),
        ("a: it\n  \"s\nb: ", 1),
        ("a: it\n  's\nb: ", 1),
        ("a: &b\n  - ", 2),
        ("a: !b [", 2),
        ("a: *b\nc: ", 1),
        ("a: |1\n  \"\nb: ", 1),
        ("a: b #\"\nc: ", 1),
        ("? - ", 2),
        ("a: b\rc: ", 1),
    ];

    #[test]
    fn every_level_is_counted_whatever_stands_before_it() {
        for (before, open) in BEFORE {
            let text = format!("{before}{}", "[".repeat(9));
            assert!(nested_deeper_than(&text, open + 8), "{before:?}");
            assert!(!nested_deeper_than(&text, open + 9), "{before:?}");
        }
    }

    #[test]
    fn aliases_may_stand_for_what_an_inventory_needs_and_no_more() {
        let settings: String = (0..20).map(|n| format!("  key{n}: value{n}\n")).collect();
        let hosts: String = (0..10_000).map(|n| format!("r{n}: *all\n")).collect();
        refuse_expanding(&format!("all: &all\n{settings}{hosts}")).unwrap();
        let many = |what: &str, times: usize| vec![what; times].join(",");
        for text in [
            // One long list many times, one long text, and lists of lists.
            format!("a: &a [{}]\nb: [{}]", many("x", 10_000), many("*a", 10_000)),
            format!("a: &a {}\nb: [{}]", "x".repeat(1_000_000), many("*a", 100)),
            format!(
                "a: &a [{}]\nb: &b [{}]\nc: &c {{k: [{}]}}\nd: [{}]",
                many("x", 100),
                many("*a", 100),
                many("*b", 100),
                many("*c", 100)
            ),
        ] {
            let refused = refuse_expanding(&text).unwrap_err();
            assert!(refused.contains("aliases"), "{refused}");
        }
        // A `*` that is no alias, and a name nothing has.
        refuse_expanding("a: '*'\nb: \"* *\"\n").unwrap();
        refuse_expanding("a: *nothing\n").unwrap();
    }

    #[test]
    fn a_long_way_down_takes_no_time() {
        for level in [
            "[", "{a: ", "{? ", "- ", "? ", "[\n", "{\"a\": ", "!a [", "&a [",
        ] {
            for (before, _) in BEFORE {
                // In a flow collection a `- ` is no level.
                let text = format!("{before}{}", level.repeat(100_000));
                let started = std::time::Instant::now();
                nested_deeper_than(&text, 128);
                let took = started.elapsed();
                assert!(took.as_secs() < 5, "{before:?} and {level:?}: {took:?}");
            }
        }
    }
}
