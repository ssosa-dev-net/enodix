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
