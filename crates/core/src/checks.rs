//! Configuration checks: the rules a workspace keeps for its devices'
//! configurations (which lines must be there, which must not), checked
//! against the newest kept backup of each host.
//!
//! Nothing here connects to a device or sends anything: a rule reads the text
//! a backup saved ([`crate::configs::ConfigStore`]). A [`CheckRule`] has a
//! part for each kind of device ([`CheckPart`]), as the same setting is
//! written differently on each, and the workspace keeps the rules in its
//! checks file (`Workspace::check_rules`).
//!
//! [`CheckPlan::new`] takes what is needed from the workspace, so that
//! [`CheckPlan::run`], which reads a file per host, holds nothing. What a
//! rule did not look at is said, and never counted as passed: a host with no
//! backup, or of a platform the rule has no part for, is
//! [`Outcome::NotChecked`].
//!
//! A line quoted in a result has its secrets masked
//! ([`crate::configs::mask_config`]): results are copied into tickets and
//! reports, and the backup itself is one click away.

use std::cell::OnceCell;
use std::collections::HashSet;

use serde::{Deserialize, Serialize};

use crate::configs::{
    mask_config, BackedUpHost, ConfigError, ConfigStore, LastBackup, MaskRules, MASK,
};
use crate::job::JobTarget;
use crate::workspace::{HostId, Workspace};

mod csv;
mod examples;
mod lines;

pub use csv::report_csv;
pub use examples::example_rules;
use lines::{Block, Config, Pattern};

/// How many findings of one rule on one host are listed; more are counted.
pub const MAX_FINDINGS: usize = 50;

/// A rule about configurations.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct CheckRule {
    /// Unique in the workspace, ignoring case.
    pub name: String,
    /// Why the rule exists, for whoever reads a failed one. May be empty.
    #[serde(default)]
    pub why: String,
    /// A rule turned off is kept and not checked.
    pub enabled: bool,
    /// The hosts it is for.
    #[serde(default)]
    pub scope: CheckScope,
    /// What it asks, per platform.
    pub parts: Vec<CheckPart>,
    /// The hosts it is not checked on, each with the reason.
    #[serde(default)]
    pub exceptions: Vec<CheckException>,
}

/// The hosts a rule is for.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "camelCase")]
pub enum CheckScope {
    /// Those in the folder at `path` and below; `""` is every host.
    Folder { path: String },
    /// Those the saved filter `name` shows.
    Filter { name: String },
}

impl Default for CheckScope {
    fn default() -> Self {
        Self::Folder {
            path: String::new(),
        }
    }
}

/// What a rule asks of the configurations of some platforms. Every text is
/// a pattern for a whole line, without its indentation: words, ignoring case,
/// where a `*` that stands alone is any number of words (none too) and a `*`
/// inside a word is any text of that word.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct CheckPart {
    /// The platforms it is for, by name or other name.
    pub platforms: Vec<String>,
    /// Checks each block on its own: each line this matches, with the lines
    /// indented below it. `None`: the whole configuration at once.
    pub each: Option<String>,
    /// Only where all of these lines are there.
    pub when: Vec<String>,
    /// Not where one of these lines is there.
    pub unless: Vec<String>,
    /// Each of these must be there.
    pub must_have: Vec<String>,
    /// None of these may be there.
    pub must_not_have: Vec<String>,
    /// A line like this must be one that `must_have` asks for.
    pub nothing_else: Vec<String>,
}

/// A host a rule is not checked on.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct CheckException {
    pub host: HostId,
    pub reason: String,
}

/// What a rule found on a host.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub enum Outcome {
    /// Everything it asks is so.
    Passed,
    Failed,
    /// It could not look, or there was nothing to look at:
    /// [`HostResult::reason`] says which.
    NotChecked,
    /// The rule makes an exception of the host, for [`HostResult::reason`].
    Excepted,
}

impl Outcome {
    /// It as a word, for a report.
    pub fn word(self) -> &'static str {
        match self {
            Self::Passed => "passed",
            Self::Failed => "failed",
            Self::NotChecked => "not checked",
            Self::Excepted => "exception",
        }
    }
}

/// One thing that is not as a rule asks.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct Finding {
    /// What is wrong, in one line. Secrets of the quoted line are masked.
    pub message: String,
    /// The line of the backup to look at, from 1: the wrong one, or the
    /// first of the block that lacks one. `None`: the whole configuration
    /// lacks it.
    pub line: Option<usize>,
}

/// A rule on one host.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct HostResult {
    pub host: HostId,
    pub outcome: Outcome,
    /// Why it was not checked, or is an exception.
    pub reason: Option<String>,
    /// What is wrong, in the order of the rule: at most [`MAX_FINDINGS`].
    pub findings: Vec<Finding>,
    /// How many more there are.
    pub more: usize,
    /// It failed since the last backup: that one kept a changed
    /// configuration, and the version before it did not fail the rule.
    pub new: bool,
}

/// A rule on every host it is for.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct RuleReport {
    pub rule: String,
    pub why: String,
    /// What is gone, so that the rule cannot be checked as it is written
    /// ([`rule_problem`]).
    pub problem: Option<String>,
    /// In the order of the workspace.
    pub results: Vec<HostResult>,
}

impl RuleReport {
    pub fn count(&self, outcome: Outcome) -> usize {
        let of = |result: &&HostResult| result.outcome == outcome;
        self.results.iter().filter(of).count()
    }

    /// How many hosts failed since their last backup.
    pub fn new_failures(&self) -> usize {
        self.results.iter().filter(|result| result.new).count()
    }
}

/// What the checks of a workspace found.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize)]
pub struct CheckReport {
    /// In the order of the rules.
    pub rules: Vec<RuleReport>,
    /// The backup each host was checked by, in the order of the workspace;
    /// a host with none is not here.
    pub backups: Vec<BackedUpHost>,
}

impl CheckReport {
    /// Whether a host failed a rule, or a rule could not be checked at all.
    pub fn failed(&self) -> bool {
        self.rules
            .iter()
            .any(|rule| rule.problem.is_some() || rule.count(Outcome::Failed) > 0)
    }
}

/// `rule` as saving it would keep it, or why it cannot be saved: for trying
/// one that is not saved yet.
pub fn cleaned_rule(rule: &CheckRule) -> Result<CheckRule, String> {
    crate::workspace::cleaned_check(rule)
}

/// What `rule` names that is not in the workspace (any more): its folder or
/// filter, a platform, a host it makes an exception of. A rule with one is
/// still checked where it can be.
pub fn rule_problem(workspace: &Workspace, rule: &CheckRule) -> Option<String> {
    if let Err(gone) = crate::job::target_hosts(workspace, &target(&rule.scope)) {
        return Some(gone.to_string());
    }
    let platforms = rule.parts.iter().flat_map(|part| &part.platforms);
    if let Some(unknown) = platforms
        .into_iter()
        .find(|name| workspace.platform(name).is_none())
    {
        return Some(format!("there is no platform \"{unknown}\""));
    }
    let gone = |exception: &&CheckException| workspace.host(&exception.host).is_none();
    let exception = rule.exceptions.iter().find(gone)?;
    Some(format!(
        "it makes an exception of {}, which is not in the workspace",
        exception.host
    ))
}

fn target(scope: &CheckScope) -> JobTarget {
    match scope {
        CheckScope::Folder { path } => JobTarget::Folder { path: path.clone() },
        CheckScope::Filter { name } => JobTarget::Filter { name: name.clone() },
    }
}

/// Which rules are checked on which hosts, with all that takes of the
/// workspace.
#[derive(Debug, Clone)]
pub struct CheckPlan {
    /// `None`: the workspace has no id yet, so nothing is kept for it.
    workspace: Option<String>,
    rules: Vec<PlannedRule>,
    hosts: Vec<PlannedHost>,
}

#[derive(Debug, Clone)]
struct PlannedRule {
    rule: CheckRule,
    problem: Option<String>,
    /// The definitions each part's platforms find, by name.
    platforms: Vec<HashSet<String>>,
    /// The hosts it is for.
    hosts: HashSet<HostId>,
}

#[derive(Debug, Clone)]
struct PlannedHost {
    id: HostId,
    /// The name of its platform's definition, if it has a usable one.
    platform: Option<String>,
    mask: MaskRules,
}

impl CheckPlan {
    /// `rules`, on those of `only` (every host when `None`) that each is for.
    /// Rules that are turned off are left out.
    pub fn new(workspace: &Workspace, rules: &[CheckRule], only: Option<&JobTarget>) -> Self {
        let everything = target(&CheckScope::default());
        let among = |target: &JobTarget| -> Vec<HostId> {
            crate::job::target_hosts(workspace, target).unwrap_or_default()
        };
        let picked: HashSet<HostId> = among(only.unwrap_or(&everything)).into_iter().collect();
        let rules: Vec<PlannedRule> = rules
            .iter()
            .filter(|rule| rule.enabled)
            .map(|rule| PlannedRule {
                rule: rule.clone(),
                problem: rule_problem(workspace, rule),
                platforms: rule
                    .parts
                    .iter()
                    .map(|part| {
                        let found = part.platforms.iter().filter_map(|p| workspace.platform(p));
                        found.map(|definition| definition.name.clone()).collect()
                    })
                    .collect(),
                hosts: among(&target(&rule.scope))
                    .into_iter()
                    .filter(|host| picked.contains(host))
                    .collect(),
            })
            .collect();
        let hosts = among(&everything)
            .into_iter()
            .filter(|host| rules.iter().any(|rule| rule.hosts.contains(host)))
            .map(|id| {
                let platform = workspace.host_platform(&id);
                PlannedHost {
                    platform: platform.map(|definition| definition.name.clone()),
                    mask: MaskRules::of(platform),
                    id,
                }
            })
            .collect();
        Self {
            workspace: workspace.id().map(str::to_string),
            rules,
            hosts,
        }
    }

    /// Reads the newest backup of each host and checks it.
    pub fn run(&self, configs: &ConfigStore) -> CheckReport {
        let mut report = CheckReport {
            rules: self.rules.iter().map(PlannedRule::report).collect(),
            backups: Vec::new(),
        };
        for host in &self.hosts {
            let newest = self.newest(configs, host);
            let backup = match &newest {
                Ok(Some((kept, text))) => {
                    report.backups.push(kept.clone());
                    Ok(Backup::of(host, text))
                }
                Ok(None) => Err("it has no backup yet".to_string()),
                Err(error) => Err(format!("its backup cannot be read: {error}")),
            };
            // Read only for a host that fails.
            let before = OnceCell::new();
            for (planned, report) in self.rules.iter().zip(&mut report.rules) {
                if !planned.hosts.contains(&host.id) {
                    continue;
                }
                let mut result = planned.check(host, backup.as_ref());
                if let (Outcome::Failed, Ok(Some((kept, _)))) = (result.outcome, &newest) {
                    let before = before.get_or_init(|| self.before(configs, host, kept));
                    result.new = before.as_ref().is_some_and(|text| {
                        let before = planned.check(host, Ok(&Backup::of(host, text)));
                        before.outcome != Outcome::Failed
                    });
                }
                report.results.push(result);
            }
        }
        report
    }

    /// The configuration that the last backup, `kept`, found changed.
    fn before(
        &self,
        configs: &ConfigStore,
        host: &PlannedHost,
        kept: &BackedUpHost,
    ) -> Option<String> {
        if kept.last != LastBackup::Changed {
            return None;
        }
        let workspace = self.workspace.as_ref()?;
        let before = configs.version_before(workspace, &host.id, &kept.newest);
        configs.read(workspace, &host.id, &before.ok()??).ok()
    }

    fn newest(
        &self,
        configs: &ConfigStore,
        host: &PlannedHost,
    ) -> Result<Option<(BackedUpHost, String)>, ConfigError> {
        let Some(workspace) = &self.workspace else {
            return Ok(None);
        };
        let kept = configs.backed_up(workspace, std::slice::from_ref(&host.id))?;
        let Some(kept) = kept.into_iter().next() else {
            return Ok(None);
        };
        let text = configs.read(workspace, &host.id, &kept.newest)?;
        Ok(Some((kept, text)))
    }
}

/// The backup of a host while its rules are checked.
struct Backup<'a> {
    host: &'a PlannedHost,
    text: &'a str,
    config: Config,
    /// Its lines with their secrets masked; `None` when masking joined or
    /// left out lines, so that they are not the same lines.
    masked: OnceCell<Option<Vec<String>>>,
}

impl<'a> Backup<'a> {
    fn of(host: &'a PlannedHost, text: &'a str) -> Self {
        Self {
            config: Config::new(text),
            masked: OnceCell::new(),
            text,
            host,
        }
    }

    /// The line at `index` as a result may quote it.
    fn quoted(&self, index: usize) -> String {
        let masked = self.masked.get_or_init(|| {
            let masked = mask_config(self.text, &self.host.mask).text;
            let lines = crate::diff::lines(&masked);
            let same = lines.len() == crate::diff::lines(self.text).len();
            same.then(|| lines.iter().map(|line| line.trim().to_string()).collect())
        });
        match masked {
            Some(lines) => lines[index].clone(),
            None => {
                // What comes after a line changes nothing about how it is
                // masked, so up to there it is the last one.
                let above = crate::diff::lines(self.text)[..=index].join("\n");
                let masked = mask_config(&above, &self.host.mask).text;
                let last = crate::diff::lines(&masked).last().map(|line| line.trim());
                last.unwrap_or(MASK).to_string()
            }
        }
    }
}

impl PlannedRule {
    fn report(&self) -> RuleReport {
        RuleReport {
            rule: self.rule.name.clone(),
            why: self.rule.why.clone(),
            problem: self.problem.clone(),
            results: Vec::new(),
        }
    }

    fn check(&self, host: &PlannedHost, backup: Result<&Backup<'_>, &String>) -> HostResult {
        let mut result = HostResult {
            host: host.id.clone(),
            outcome: Outcome::NotChecked,
            reason: None,
            findings: Vec::new(),
            more: 0,
            new: false,
        };
        let excepted = |exception: &&CheckException| {
            crate::names::same_trimmed_name(exception.host.as_str(), host.id.as_str())
        };
        if let Some(exception) = self.rule.exceptions.iter().find(excepted) {
            result.outcome = Outcome::Excepted;
            result.reason = Some(exception.reason.clone());
            return result;
        }
        let Some(platform) = &host.platform else {
            result.reason = Some("it has no platform set".into());
            return result;
        };
        let parts: Vec<&CheckPart> = self
            .rule
            .parts
            .iter()
            .zip(&self.platforms)
            .filter(|(_, platforms)| platforms.contains(platform))
            .map(|(part, _)| part)
            .collect();
        if parts.is_empty() {
            result.reason = Some(format!("the rule says nothing for {platform}"));
            return result;
        }
        let backup = match backup {
            Ok(backup) => backup,
            Err(reason) => {
                result.reason = Some(reason.clone());
                return result;
            }
        };
        let mut looked = false;
        for part in parts {
            match check_part(part, backup, &mut result) {
                Ok(()) => looked = true,
                Err(reason) => result.reason = Some(reason),
            }
        }
        if !result.findings.is_empty() {
            result.outcome = Outcome::Failed;
            result.reason = None;
        } else if looked {
            result.outcome = Outcome::Passed;
            result.reason = None;
        }
        result
    }
}

/// Checks `part` and adds what it finds to `result`; `Err`: why there was
/// nothing to look at.
fn check_part(
    part: &CheckPart,
    backup: &Backup<'_>,
    result: &mut HostResult,
) -> Result<(), String> {
    let config = &backup.config;
    let mut blocks = match &part.each {
        None => vec![config.whole()],
        Some(_) if config.is_flat() => {
            return Err(
                "this backup has every setting on a line of its own, with no blocks for `each`"
                    .into(),
            )
        }
        Some(header) => config.blocks(&Pattern::new(header)),
    };
    let (when, unless) = (Pattern::all(&part.when), Pattern::all(&part.unless));
    let there = |block: &Block, pattern: &Pattern| {
        let mut lines = block.lines.clone();
        lines.any(|index| config.is(index, pattern))
    };
    blocks.retain(|block| {
        when.iter().all(|pattern| there(block, pattern))
            && !unless.iter().any(|pattern| there(block, pattern))
    });
    if blocks.is_empty() {
        return Err(match &part.each {
            Some(header) => format!("it has no `{header}` that the rule is about"),
            None => "its configuration is not one the rule is about".into(),
        });
    }
    let must_have = Pattern::all(&part.must_have);
    let mut found = |line: Option<usize>, message: String| {
        if result.findings.len() < MAX_FINDINGS {
            let line = line.map(|index| index + 1);
            result.findings.push(Finding { message, line });
        } else {
            result.more += 1;
        }
    };
    let (must_not, nothing_else) = (
        Pattern::all(&part.must_not_have),
        Pattern::all(&part.nothing_else),
    );
    for block in &blocks {
        let place = block
            .header
            .map(|index| format!("{}: ", backup.quoted(index)))
            .unwrap_or_default();
        for (pattern, wanted) in must_have.iter().zip(&part.must_have) {
            if !there(block, pattern) {
                found(block.header, format!("{place}missing `{wanted}`"));
            }
        }
        for index in block.lines.clone() {
            let any = |patterns: &[Pattern]| patterns.iter().any(|p| config.is(index, p));
            let wrong = if any(&must_not) {
                "must not have"
            } else if any(&nothing_else) && !any(&must_have) {
                "not one of those asked for:"
            } else {
                continue;
            };
            found(
                Some(index),
                format!("{place}{wrong} `{}`", backup.quoted(index)),
            );
        }
    }
    Ok(())
}
