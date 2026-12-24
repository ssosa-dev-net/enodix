//! A log's text made from a fuzzer's script ([`crate::fuzzing`]).

use super::*;
use crate::fuzzing::{pieces, Script};

/// The narrowest and the widest the terminal has been. The rows of a line
/// stay when the terminal is widened, and can then be filled to the new
/// width: only without a resize is a line no longer than [`MAX_COLUMNS`].
struct Widths {
    narrowest: usize,
    widest: usize,
}

impl Widths {
    fn longest_line(&self) -> usize {
        MAX_COLUMNS / self.narrowest * self.widest + 1
    }

    fn now(&mut self, columns: usize) {
        self.narrowest = self.narrowest.min(columns);
        self.widest = self.widest.max(columns);
    }
}

/// What must hold for `lines`, given by [`PlainText`] for the log.
fn check(lines: &str, longest: usize) {
    assert!(lines.is_empty() || lines.ends_with('\n'), "{lines:?}");
    assert!(
        !lines.contains(|c: char| c.is_control() && !matches!(c, '\n' | '\t')),
        "a control character in {lines:?}"
    );
    for line in device_text(lines).lines() {
        assert!(line.chars().count() <= longest, "a line too long");
        assert!(
            !line.trim_start_matches(shows_nothing).starts_with(APP_MARK),
            "{line:?} reads as the app's own"
        );
    }
}

pub(crate) fn log_text(data: &[u8]) {
    let mut script = Script::new(data);
    let columns = u32::from(script.byte());
    // The same output twice: as it was read, and in pieces.
    let mut whole = PlainText::with_columns(columns);
    let mut in_pieces = PlainText::with_columns(columns);
    let mut widths = Widths {
        narrowest: whole.columns,
        widest: whole.columns,
    };
    while !script.done() {
        match script.byte() % 8 {
            0 => {
                let columns = script.number() % (2 * MAX_COLUMNS as u32);
                whole.set_columns(columns);
                in_pieces.set_columns(columns);
                widths.now(whole.columns);
            }
            1 => {
                let unfinished = whole.take_unfinished();
                check(&unfinished, widths.longest_line());
                assert_eq!(unfinished, in_pieces.take_unfinished());
            }
            2 => {
                whole.clear_line();
                in_pieces.clear_line();
            }
            3 => {
                let finished = whole.finish();
                check(&finished, widths.longest_line());
                assert_eq!(finished, in_pieces.finish());
            }
            _ => {
                let bytes = &*script.chunk();
                let lines = whole.push(bytes);
                check(&lines, widths.longest_line());
                let together: String = pieces(bytes).map(|piece| in_pieces.push(piece)).collect();
                assert_eq!(lines, together, "a cut changes the text");
            }
        }
        assert!(whole.pending.len() < 4);
        assert!(whole.rows.len() <= MAX_COLUMNS);
        assert!(whole.row < whole.rows.len());
        assert_eq!(whole.current_line(), in_pieces.current_line());
        assert_eq!(
            whole.current_line_to_cursor(),
            in_pieces.current_line_to_cursor()
        );
    }
    check(&whole.finish(), widths.longest_line());
}
