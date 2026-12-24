//! What a lab run found, written down as it goes (#491).
//!
//! `npm run test:lab` (`scripts/test-lab.mjs`) names a file in
//! [`RECORD_ENV`]; every `lab_*` test adds its lines to it (JSON, one object
//! a line), and the script makes the run's result file of them. Without the
//! variable nothing is written.
//!
//! The result file goes on a release's public ticket, so nothing of the lab
//! that is private goes into the record: no address, no password, and of a
//! failure only that it failed (its reason can quote a device's output, and
//! is on the terminal), and of a check not made the first line of the reason,
//! which is a text of the suite's own ([`Outcome::NotApplicable`]).
//!
//! The rule of the suite is here too ([`Finding`], [`verdict`]): a check
//! that ran on no device fails, unless the lab file leaves it out on purpose
//! (`left_out`, with the reason).

use std::io::Write;
use std::path::PathBuf;

use serde_json::{json, Value};

use super::{Lab, Outcome, ALL_CHECKS};

/// Names the file the record is written to.
pub const RECORD_ENV: &str = "ENODIX_LAB_RECORD";

pub const LEGACY_SSH: &str = "legacy ssh";
pub const LOGIN_QUESTIONS: &str = "login questions";
pub const ENRICHMENT: &str = "fill in from devices";
pub const TUNNEL_PORTS: &str = "tunnel ports";

/// The longest reason the record keeps.
const LONGEST_REASON: usize = 200;

/// Every check of the suite, by the name the suite prints, the table in
/// `docs/dev/containerlab.md` has and `left_out` takes.
pub fn all_checks() -> Vec<&'static str> {
    ALL_CHECKS
        .iter()
        .map(|check| check.name())
        .chain([ENRICHMENT, TUNNEL_PORTS, LEGACY_SSH, LOGIN_QUESTIONS])
        .collect()
}

/// What a check found on one device.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Finding {
    /// The device, by its name in the lab file; `None`: no one device.
    pub on: Option<String>,
    pub outcome: Outcome,
}

impl Finding {
    pub fn on(device: impl Into<String>, outcome: Outcome) -> Finding {
        Finding {
            on: Some(device.into()),
            outcome,
        }
    }

    /// The check as a whole ended so, on no one device.
    pub fn whole(outcome: Outcome) -> Finding {
        Finding { on: None, outcome }
    }
}

/// Whether `check` passes with these findings: none failed, and at least one
/// device was checked.
pub fn verdict(check: &str, findings: &[Finding]) -> Result<(), String> {
    let lines = |wanted: fn(&Outcome) -> Option<&String>| -> Vec<String> {
        findings
            .iter()
            .filter_map(|finding| {
                let why = wanted(&finding.outcome)?;
                Some(match &finding.on {
                    Some(device) => format!("{device}: {why}"),
                    None => why.clone(),
                })
            })
            .collect()
    };
    let failed = lines(|outcome| match outcome {
        Outcome::Failed(why) => Some(why),
        _ => None,
    });
    if !failed.is_empty() {
        return Err(format!(
            "{check} failed on {} device(s):\n{}",
            failed.len(),
            failed.join("\n")
        ));
    }
    if findings
        .iter()
        .any(|finding| matches!(finding.outcome, Outcome::Passed(_)))
    {
        return Ok(());
    }
    let reasons = lines(|outcome| match outcome {
        Outcome::NotApplicable(why) => Some(why),
        _ => None,
    });
    Err(format!(
        "{check}: NOT CHECKED on any device:\n{}\n\
         If that is meant, name it in the lab file with the reason:\n\
         left_out:\n  {check}: <why>\n\
         (docs/dev/containerlab.md)",
        reasons.join("\n")
    ))
}

/// The record of a run, for one check.
pub struct Record {
    path: Option<PathBuf>,
    check: &'static str,
    /// What must not be in it, longest first.
    private: Vec<String>,
}

impl Record {
    /// The record [`RECORD_ENV`] names.
    pub fn from_environment(check: &'static str, lab: &Lab) -> Record {
        let path = std::env::var_os(RECORD_ENV)
            .filter(|path| !path.is_empty())
            .map(PathBuf::from);
        Record::at(path, check, lab)
    }

    /// Starts `check` in the record at `path` (`None`: nothing is written):
    /// the suite's checks, the lab's devices, and that the check began. One
    /// that began and never ended is a failure to the script.
    pub fn at(path: Option<PathBuf>, check: &'static str, lab: &Lab) -> Record {
        let record = Record {
            path,
            check,
            private: private_words(lab),
        };
        let devices: Vec<Value> = lab
            .devices
            .iter()
            .map(|device| {
                json!({
                    "name": device.name,
                    "platform": format!("{:?}", device.platform).to_lowercase(),
                    // Has no `ssh login and command` check to read it in.
                    "second_login": device.only.is_some(),
                })
            })
            .collect();
        let nodes: Vec<&str> = lab
            .legacy
            .iter()
            .map(|node| node.name.as_str())
            .chain(lab.logins.iter().map(|node| node.name.as_str()))
            .collect();
        record.line(json!({
            "started": check,
            "checks": all_checks(),
            "devices": devices,
            "nodes": nodes,
        }));
        record
    }

    /// `check` was left out on purpose.
    pub fn left_out(&self, why: &str) {
        self.line(json!({ "left_out": self.check, "why": self.public(why) }));
    }

    /// What the device says its version is.
    pub fn version(&self, device: &str, version: &str) {
        self.line(json!({ "device": device, "version": self.public(version) }));
    }

    /// What the check found, and with it that the check ended.
    pub fn findings(&self, findings: &[Finding]) {
        let findings: Vec<Value> = findings
            .iter()
            .map(|finding| {
                let (result, why) = match &finding.outcome {
                    Outcome::Passed(_) => ("passed", None),
                    Outcome::Failed(_) => ("failed", None),
                    Outcome::NotApplicable(why) => ("not checked", Some(self.public(why))),
                };
                json!({ "on": finding.on, "result": result, "why": why })
            })
            .collect();
        self.line(json!({ "check": self.check, "findings": findings }));
    }

    /// The first line of `text`, short, with nothing private in it.
    fn public(&self, text: &str) -> String {
        let mut text = text.trim().lines().next().unwrap_or_default().to_owned();
        for word in &self.private {
            text = text.replace(word, "[private]");
        }
        if text.chars().count() > LONGEST_REASON {
            text = text.chars().take(LONGEST_REASON).collect::<String>() + "...";
        }
        text
    }

    fn line(&self, line: Value) {
        let Some(path) = &self.path else { return };
        std::fs::OpenOptions::new()
            .create(true)
            .append(true)
            .open(path)
            .and_then(|mut file| writeln!(file, "{line}"))
            .unwrap_or_else(|error| panic!("cannot write {}: {error}", path.display()));
    }
}

/// The lab's addresses and secrets, longest first so that one inside another
/// does not leave the rest of it behind.
fn private_words(lab: &Lab) -> Vec<String> {
    let mut words: Vec<String> = Vec::new();
    if let Some(jump) = &lab.jump_host {
        words.push(jump.address.clone());
        match &jump.auth {
            enodix_core::credentials::ProfileAuth::Password { password } => {
                words.push(password.clone());
            }
            enodix_core::credentials::ProfileAuth::PrivateKey { key_file, .. } => {
                words.push(key_file.display().to_string());
            }
            _ => {}
        }
    }
    for device in &lab.devices {
        words.push(device.address.clone());
        words.extend(device.telnet_address.clone());
        words.extend(device.password.clone());
        words.extend(device.enable_secret.clone());
    }
    for node in &lab.legacy {
        words.extend([node.address.clone(), node.password.clone()]);
    }
    for node in &lab.logins {
        words.extend([node.address.clone(), node.password.clone()]);
    }
    words.retain(|word| !word.is_empty());
    words.sort_by_key(|word| std::cmp::Reverse(word.len()));
    words.dedup();
    words
}
