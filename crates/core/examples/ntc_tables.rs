//! What the shipped templates make of device output, for
//! `scripts/ntc-templates.mjs`, which compares it with Google's own TextFSM.
//!
//! Reads a JSON object a line, `{"platform", "command", "text"}`, and writes
//! one for each: `{"header", "rows"}`, `{"error"}` or `null` (no template).

use std::io::BufRead;

use enodix_core::tables::shipped_table;
use serde_json::{json, Value};

fn main() {
    for line in std::io::stdin().lock().lines() {
        let asked: Value = serde_json::from_str(&line.expect("a line")).expect("JSON");
        let of = |name: &str| asked[name].as_str().expect("a text");
        let answer = match shipped_table(of("platform"), of("command"), of("text")) {
            None => Value::Null,
            Some(Ok(table)) => json!(table),
            Some(Err(error)) => json!({ "error": error }),
        };
        println!("{answer}");
    }
}
