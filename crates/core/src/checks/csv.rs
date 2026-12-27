//! What the checks found, as a CSV file.

use std::collections::HashMap;

use super::{CheckReport, Outcome};
use crate::import::csv::guard;
use crate::workspace::HostId;

/// `report` as CSV (UTF-8 with a byte order mark, for spreadsheets): a row
/// for each finding, and one for each host with none (passed, not checked, an
/// exception), under the names of the columns. A cell that a spreadsheet
/// would run as a formula gets a `'` in front.
pub fn report_csv(report: &CheckReport) -> String {
    let mut text = String::from('\u{feff}');
    row(
        &mut text,
        &["rule", "host", "result", "new", "detail", "line", "backup"],
    );
    let backups: HashMap<&HostId, &str> = report
        .backups
        .iter()
        .map(|kept| (&kept.host, kept.last_backup.as_str()))
        .collect();
    for rule in &report.rules {
        if let Some(problem) = &rule.problem {
            row(&mut text, &[&rule.rule, "", "problem", "", problem, "", ""]);
        }
        for result in &rule.results {
            let of = |detail: &str, line: Option<usize>| {
                let line = line.map(|line| line.to_string()).unwrap_or_default();
                [
                    rule.rule.clone(),
                    result.host.to_string(),
                    result.outcome.word().to_string(),
                    if result.new { "new" } else { "" }.to_string(),
                    detail.to_string(),
                    line,
                    backups.get(&result.host).unwrap_or(&"").to_string(),
                ]
            };
            if result.outcome != Outcome::Failed {
                let reason = result.reason.as_deref().unwrap_or_default();
                row(&mut text, &of(reason, None));
            }
            for finding in &result.findings {
                row(&mut text, &of(&finding.message, finding.line));
            }
            if result.more > 0 {
                row(&mut text, &of(&format!("{} more", result.more), None));
            }
        }
    }
    text
}

fn row<T: AsRef<str>>(text: &mut String, cells: &[T]) {
    let cells: Vec<String> = cells
        .iter()
        .map(|cell| crate::export::quote(&guard(cell.as_ref())))
        .collect();
    text.push_str(&cells.join(","));
    text.push_str("\r\n");
}
