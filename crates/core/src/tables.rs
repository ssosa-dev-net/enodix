//! What the hosts of a job answered to a command, as one table.
//!
//! The templates of ntc-templates are shipped as published
//! (`data/ntc-templates`), and a workspace has its own in
//! [`TEMPLATES_FOLDER`]; [`textfsm`] reads them. A template can only read
//! text: it runs nothing and opens nothing.
//!
//! [`TablePlan::new`] takes what is needed from the workspace, so that
//! [`TablePlan::read`], which reads a file per host, holds nothing. A host
//! whose answer gives no table is listed with the reason, never left out in
//! silence and never half read: its text is in the run.

use std::collections::hash_map::Entry;
use std::collections::{BTreeMap, HashMap, HashSet};
use std::path::PathBuf;
use std::time::{Duration, Instant};

use serde::Serialize;

use crate::job::results::{OutputRef, ResultsError, RunStore, StoredRun};
use crate::workspace::{HostId, Workspace};

mod library;
pub mod textfsm;
mod transcript;

use library::{plain_command, Found, Library, NoTemplate, Source};
pub use library::{shipped_template, shipped_templates, TEMPLATES_FOLDER};
use textfsm::{Cell, ReadError, Table, Template};
use transcript::{Answer, Prompts};

/// The longest one answer is read.
const ANSWER_LIMIT: Duration = Duration::from_secs(5);
/// The longest all answers of a table are read.
const TABLE_LIMIT: Duration = Duration::from_secs(60);

/// The most commands of a host's output that are looked at. A device can
/// print its own prompt as often as it likes.
const MAX_ANSWERS: usize = 5_000;

/// The columns that have one name on every platform, by the shipped
/// template: what `show version` calls the same thing.
const SHARED_COLUMNS: [(&str, [(&str, &str); 4]); 4] = [
    (
        "cisco_ios_show_version.textfsm",
        [
            ("hardware", "model"),
            ("version", "version"),
            ("serial", "serial"),
            ("uptime", "uptime"),
        ],
    ),
    (
        "cisco_nxos_show_version.textfsm",
        [
            ("platform", "model"),
            ("os", "version"),
            ("serial", "serial"),
            ("uptime", "uptime"),
        ],
    ),
    (
        "arista_eos_show_version.textfsm",
        [
            ("model", "model"),
            ("image", "version"),
            ("serial_number", "serial"),
            ("uptime", "uptime"),
        ],
    ),
    (
        "juniper_junos_show_version.textfsm",
        [
            ("model", "model"),
            ("junos_version", "version"),
            ("serial_number", "serial"),
            ("uptime", "uptime"),
        ],
    ),
];

/// A run's commands, and one of them as a table.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct RunTables {
    /// The commands that have a template, in the order they were sent.
    pub commands: Vec<TabledCommand>,
    /// What was typed that has none, or is too short to tell.
    pub untabled: Vec<UntabledCommand>,
    /// The one asked for, or the first.
    pub table: Option<CommandTable>,
    /// Hosts nothing can be read from, whatever the command.
    pub unread: Vec<WithoutTable>,
    /// What is wrong with the workspace's own templates.
    pub problems: Vec<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct TabledCommand {
    /// The command in full (`show version`), however it was typed: that is
    /// how the answers of several platforms come together.
    pub name: String,
    pub hosts: usize,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct UntabledCommand {
    pub typed: String,
    /// It is short for several commands, so none was guessed.
    pub unclear: bool,
    /// The names of the hosts it was typed on.
    pub hosts: Vec<String>,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct CommandTable {
    pub name: String,
    /// In small letters, as in `interface` and `ip_address`.
    pub columns: Vec<String>,
    pub rows: Vec<TableRow>,
    /// Rows left out past the most that was asked for.
    pub more: usize,
    /// The columns that no host has anything in.
    pub empty_columns: Vec<String>,
    /// The hosts that answered something and have no row, and why: also
    /// those whose platform has no template for the command.
    pub without: Vec<WithoutTable>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct TableRow {
    pub host: HostId,
    pub name: String,
    /// One for each column.
    pub cells: Vec<Cell>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct WithoutTable {
    pub host: HostId,
    pub name: String,
    pub reason: String,
}

/// What is needed to make tables of a run.
#[derive(Debug)]
pub struct TablePlan {
    run: StoredRun,
    /// The workspace's folder: its own templates are read as they are asked
    /// for.
    root: PathBuf,
    /// As [`StoredRun::hosts`].
    platforms: Vec<Result<HostPlatform, &'static str>>,
}

#[derive(Debug, Clone)]
struct HostPlatform {
    names: Vec<String>,
    /// What a job types itself before the snippet: nobody asked for a table
    /// of it.
    own_lines: Vec<String>,
    prompts: Prompts,
}

/// A command as a host was sent it, in small letters, and the name of its
/// table or why it has none.
type Typed = (String, Result<String, String>);

/// The answers of a run's hosts to one command.
struct Asked<'t> {
    name: String,
    /// The host's place in the run, the template and what it said.
    answers: Vec<(usize, Found, Answer<'t>)>,
}

impl TablePlan {
    pub fn new(workspace: &Workspace, run: StoredRun) -> Self {
        // One set of patterns for each platform, not for each host.
        let mut known: HashMap<String, Result<HostPlatform, &'static str>> = HashMap::new();
        let platforms = run
            .hosts
            .iter()
            .map(|host| {
                if run.step.runs_script() {
                    return Err("a script's output has no commands to tell apart");
                }
                if workspace.host(&host.id).is_none() {
                    return Err("it is no longer in the workspace, so its platform is not known");
                }
                let definition = workspace
                    .host_platform(&host.id)
                    .ok_or("it has no platform: set one to read its output")?;
                let read = || {
                    let ignored = definition.ignored_lines.as_deref();
                    let prompts = Prompts::new(&definition.prompt, ignored)
                        .ok_or("the prompt of its platform cannot be read")?;
                    let mut names = vec![definition.name.clone()];
                    names.extend(definition.other_names.iter().cloned());
                    let own = [&definition.privilege_command, &definition.disable_paging];
                    let own_lines = own.into_iter().flatten().flat_map(|text| text.lines());
                    Ok(HostPlatform {
                        names,
                        own_lines: own_lines.map(|line| line.trim().to_string()).collect(),
                        prompts,
                    })
                };
                let known = known.entry(definition.name.clone());
                known.or_insert_with(read).clone()
            })
            .collect();
        Self {
            root: workspace.root().to_path_buf(),
            run,
            platforms,
        }
    }

    /// The commands of the run, with the table of `command` (one of their
    /// names; the first when `None`) and at most `most` of its rows.
    pub fn read(
        &self,
        store: &RunStore,
        command: Option<&str>,
        most: usize,
    ) -> Result<RunTables, ResultsError> {
        let library = Library::new(&self.root);
        let mut found = RunTables::default();
        let mut outputs = Vec::new();
        for (index, host) in self.run.hosts.iter().enumerate() {
            match &self.platforms[index] {
                Ok(platform) => {
                    let output = OutputRef {
                        run: self.run.id.clone(),
                        host: host.id.clone(),
                    };
                    outputs.push((index, platform, store.output(&self.run.workspace, &output)?));
                }
                Err(reason) => found.unread.push(self.without(index, *reason)),
            }
        }
        let mut asked: Vec<Asked<'_>> = Vec::new();
        // What each host that answered was sent.
        let mut sent: Vec<(usize, Vec<Typed>)> = Vec::new();
        // The places in `untabled`.
        let mut places = HashMap::new();
        for (index, platform, output) in &outputs {
            let host = &self.run.hosts[*index];
            let answers = platform.prompts.answers(output);
            if answers.is_empty() && host.state.is_final() {
                found
                    .unread
                    .push(self.without(*index, "it answered no command"));
            }
            if answers.len() > MAX_ANSWERS {
                let reason = format!("only its first {MAX_ANSWERS} commands are looked at");
                found.unread.push(self.without(*index, reason));
            }
            let mut typed: Vec<Typed> = Vec::new();
            let mut templates = HashMap::new();
            for answer in answers.into_iter().take(MAX_ANSWERS) {
                let plain = plain_command(answer.command).to_lowercase();
                let template = templates
                    .entry(answer.command)
                    .or_insert_with(|| library.find(&host.name, &platform.names, answer.command));
                let template = match template.clone() {
                    Ok(template) => template,
                    Err(why) => {
                        if !platform.own_lines.iter().any(|l| l == answer.command) {
                            let unclear = why == NoTemplate::Unclear;
                            let place = places.entry((answer.command, unclear));
                            untabled(&mut found.untabled, place, &host.name);
                            typed.push((plain, Err(platform.no_template(why))));
                        }
                        continue;
                    }
                };
                let name = template.title.clone();
                typed.push((plain, Ok(name.clone())));
                let answer = (*index, template, answer);
                match asked.iter_mut().find(|asked| asked.name == name) {
                    Some(asked) => asked.answers.push(answer),
                    None => asked.push(Asked {
                        name,
                        answers: vec![answer],
                    }),
                }
            }
            if !typed.is_empty() {
                sent.push((*index, typed));
            }
        }
        found.commands = asked
            .iter()
            .map(|asked| {
                let mut hosts: Vec<usize> = asked.answers.iter().map(|answer| answer.0).collect();
                hosts.dedup();
                TabledCommand {
                    name: asked.name.clone(),
                    hosts: hosts.len(),
                }
            })
            .collect();
        let shown = match command {
            Some(name) => asked.iter().find(|asked| asked.name == name),
            None => asked.first(),
        };
        found.table = shown.map(|asked| self.table(&library, asked, &sent, most));
        found.problems = library.problems();
        Ok(found)
    }

    /// The hosts that were sent something and have no answer among `asked`,
    /// by their place in the run, and why.
    fn others(&self, asked: &Asked<'_>, sent: &[(usize, Vec<Typed>)]) -> Vec<(usize, String)> {
        let commands = asked.answers.iter().map(|(.., answer)| answer.command);
        let commands: HashSet<String> = commands
            .map(|command| plain_command(command).to_lowercase())
            .collect();
        let have: HashSet<usize> = asked.answers.iter().map(|answer| answer.0).collect();
        let mut others = Vec::new();
        for (index, typed) in sent.iter().filter(|(index, _)| !have.contains(index)) {
            let same = typed.iter().find(|(command, _)| commands.contains(command));
            let reason = match same {
                Some((_, Ok(table))) => format!("its answer is in the table “{table}”"),
                Some((_, Err(reason))) => reason.clone(),
                // It may be on its way there.
                None if !self.run.hosts[*index].state.is_final() => continue,
                None if typed.iter().any(|(_, table)| table.is_err()) => {
                    "it was sent no command that has this table".into()
                }
                None => "it was not sent this command".into(),
            };
            others.push((*index, reason));
        }
        others
    }

    fn without(&self, index: usize, reason: impl Into<String>) -> WithoutTable {
        let host = &self.run.hosts[index];
        WithoutTable {
            host: host.id.clone(),
            name: host.name.clone(),
            reason: reason.into(),
        }
    }

    fn table(
        &self,
        library: &Library,
        asked: &Asked<'_>,
        sent: &[(usize, Vec<Typed>)],
        most: usize,
    ) -> CommandTable {
        let end = Instant::now() + TABLE_LIMIT;
        let mut whole = CommandTable {
            name: asked.name.clone(),
            ..CommandTable::default()
        };
        let mut loaded: HashMap<&Source, Result<Template, String>> = HashMap::new();
        let mut tables = Vec::new();
        // The memory that the answers of each host take.
        let mut sizes: HashMap<usize, usize> = HashMap::new();
        let mut left_of_most = most;
        let mut without = self.others(asked, sent);
        for (index, found, answer) in &asked.answers {
            for source in &found.sources {
                loaded.entry(source).or_insert_with(|| library.load(source));
            }
            let templates = found
                .sources
                .iter()
                .map(|source| Ok((source, loaded[source].as_ref()?)));
            let left = end.saturating_duration_since(Instant::now());
            let read = templates
                .collect::<Result<Vec<_>, _>>()
                .map_err(|error: &String| error.clone())
                .and_then(|templates| answer_table(&templates, answer, left.min(ANSWER_LIMIT)));
            match read {
                Ok(table) if table.rows.is_empty() => {
                    let reason = "its answer has nothing that the template looks for";
                    without.push((*index, reason.into()));
                }
                Ok(table) => {
                    let mut table = with_shared_names(&found.sources[0].name, table);
                    let size = sizes.entry(*index).or_default();
                    *size += table.size();
                    if *size > textfsm::MAX_TABLE {
                        without.push((*index, ReadError::TooLarge.to_string()));
                        continue;
                    }
                    let used = (0..table.header.len())
                        .map(|at| table.rows.iter().any(|row| !row[at].is_empty()))
                        .collect::<Vec<_>>();
                    // Rows past the most are only counted.
                    whole.more += table.rows.len().saturating_sub(left_of_most);
                    table.rows.truncate(left_of_most);
                    left_of_most -= table.rows.len();
                    tables.push((*index, table, used));
                }
                Err(reason) => without.push((*index, reason)),
            }
        }
        without.sort_by_key(|(index, _)| *index);
        let without = without.into_iter();
        whole.without = without.map(|(i, why)| self.without(i, why)).collect();

        // The columns of all of them, the shared ones first.
        let mut places: BTreeMap<String, usize> = BTreeMap::new();
        let shared = SHARED_COLUMNS[0].1.iter().map(|(_, name)| *name);
        let is_shared = |table: &Table| shared.clone().all(|n| table.header.iter().any(|h| h == n));
        if tables.iter().any(|(_, table, _)| is_shared(table)) {
            whole.columns.extend(shared.clone().map(str::to_string));
        }
        for (index, name) in whole.columns.iter().enumerate() {
            places.insert(name.clone(), index);
        }
        for (_, table, _) in &tables {
            for name in &table.header {
                if !places.contains_key(name) {
                    places.insert(name.clone(), whole.columns.len());
                    whole.columns.push(name.clone());
                }
            }
        }
        let mut used = vec![false; whole.columns.len()];
        for (_, table, own) in &tables {
            for (name, own) in table.header.iter().zip(own) {
                used[places[name]] |= own;
            }
        }
        for (index, table, _) in tables {
            let host = &self.run.hosts[index];
            for row in table.rows {
                let mut cells = vec![Cell::Text(String::new()); used.len()];
                for (name, cell) in table.header.iter().zip(row) {
                    cells[places[name]] = cell;
                }
                whole.rows.push(TableRow {
                    host: host.id.clone(),
                    name: host.name.clone(),
                    cells: kept(cells, &used),
                });
            }
        }
        for (name, used) in whole.columns.iter().zip(&used) {
            if !used {
                whole.empty_columns.push(name.clone());
            }
        }
        whole.columns = kept(whole.columns, &used);
        whole
    }
}

impl HostPlatform {
    fn no_template(&self, why: NoTemplate) -> String {
        match why {
            NoTemplate::None => format!(
                "there is no template for this command on its platform, {}",
                self.names[0]
            ),
            NoTemplate::Unclear => "what was typed is short for several commands: \
                 type more of it to get a table"
                .into(),
        }
    }
}

/// Notes that what was typed, as said by its `place` in `untabled`, has no
/// table for `host`.
fn untabled(
    untabled: &mut Vec<UntabledCommand>,
    place: Entry<'_, (&str, bool), usize>,
    host: &str,
) {
    let (typed, unclear) = *place.key();
    let place = *place.or_insert_with(|| {
        untabled.push(UntabledCommand {
            typed: typed.to_string(),
            unclear,
            hosts: Vec::new(),
        });
        untabled.len() - 1
    });
    let hosts = &mut untabled[place].hosts;
    if hosts.last().is_none_or(|last| last != host) {
        hosts.push(host.to_string());
    }
}

/// Those of `items` whose column is used.
fn kept<T>(items: Vec<T>, used: &[bool]) -> Vec<T> {
    let items = items.into_iter().zip(used);
    items.filter(|(_, used)| **used).map(|(i, _)| i).collect()
}

/// What the shipped templates make of `text`, the answer of a device of
/// `platform` (a name of ntc-templates) to `command`. `None`: they have none
/// for it. The columns have the templates' own names.
pub fn shipped_table(platform: &str, command: &str, text: &str) -> Option<Result<Table, String>> {
    let library = Library::shipped();
    let found = library.find("", &[platform.to_string()], command).ok()?;
    let answer = Answer {
        command,
        lines: textfsm::lines(text)
            .enumerate()
            .map(|(index, line)| (index + 1, line))
            .collect(),
        complete: true,
    };
    let sources = found.sources.iter().map(|source| library.load(source));
    let templates: Result<Vec<Template>, String> = sources.collect();
    Some(templates.and_then(|templates| {
        let templates: Vec<(&Source, &Template)> = found.sources.iter().zip(&templates).collect();
        answer_table(&templates, &answer, ANSWER_LIMIT)
    }))
}

/// The table `templates` make of an answer, or why they make none.
fn answer_table(
    templates: &[(&Source, &Template)],
    answer: &Answer<'_>,
    limit: Duration,
) -> Result<Table, String> {
    if !answer.complete {
        return Err("its answer was cut off".into());
    }
    let text: Vec<&str> = answer.lines.iter().map(|(_, line)| *line).collect();
    let text = text.join("\n") + "\n";
    let in_run = |line: usize| {
        answer
            .lines
            .get(line - 1)
            .map_or(line, |(number, _)| *number)
    };
    let end = Instant::now() + limit;
    let mut whole: Option<(Table, Vec<bool>)> = None;
    for (source, template) in templates {
        let left = end.saturating_duration_since(Instant::now());
        let table = template.read(&text, left).map_err(|error| match error {
            ReadError::Unknown { line, .. } => {
                let line = in_run(line);
                if source.own {
                    format!(
                        "your template {} does not know line {line} of its output",
                        source.name
                    )
                } else {
                    format!(
                        "ntc-templates has no template for output in this form: \
                         the one it has does not know line {line}"
                    )
                }
            }
            ReadError::TooHard { line, .. } | ReadError::TooLong { line } => {
                format!(
                    "it takes too long to read: stopped at line {}",
                    in_run(line)
                )
            }
            ReadError::TooMany | ReadError::TooLarge => error.to_string(),
        })?;
        match &mut whole {
            None => whole = Some((table, template.keys().collect())),
            Some((whole, keys)) => {
                extend(whole, keys, table).map_err(|error| error.to_string())?;
            }
        }
    }
    let (mut table, _) = whole.ok_or("it has no template")?;
    for name in &mut table.header {
        *name = name.to_lowercase();
    }
    Ok(table)
}

/// Adds the columns of `other` that `table` does not have, taken from the
/// first row of it with the same `keys` (as said for `table`'s columns), or
/// from the row at the same place where there are no keys. As TextFSM's own
/// `clitable` does it.
fn extend(table: &mut Table, keys: &[bool], other: Table) -> Result<(), ReadError> {
    let at = |name: &String| other.header.iter().position(|column| column == name);
    let new: Vec<usize> = (0..other.header.len())
        .filter(|index| !table.header.contains(&other.header[*index]))
        .collect();
    let keys: Vec<(usize, Option<usize>)> = (0..keys.len())
        .filter(|index| keys[*index])
        .map(|index| (index, at(&table.header[index])))
        .collect();
    let mut size = table.size();
    // The first row of each key; none where a key is no column of `other`.
    let mut by_key: HashMap<Vec<&Cell>, &Vec<Cell>> = HashMap::new();
    let theirs: Option<Vec<usize>> = keys.iter().map(|(_, theirs)| *theirs).collect();
    if let Some(theirs) = theirs.filter(|theirs| !theirs.is_empty()) {
        for from in &other.rows {
            let key = theirs.iter().map(|theirs| &from[*theirs]).collect();
            by_key.entry(key).or_insert(from);
        }
    }
    for (index, row) in table.rows.iter_mut().enumerate() {
        let from = if keys.is_empty() {
            other.rows.get(index)
        } else {
            let key: Vec<&Cell> = keys.iter().map(|(mine, _)| &row[*mine]).collect();
            by_key.get(&key).copied()
        };
        let cell =
            |column: &usize| from.map_or(Cell::Text(String::new()), |from| from[*column].clone());
        let cells: Vec<Cell> = new.iter().map(cell).collect();
        size += cells.iter().map(Cell::size).sum::<usize>();
        if size > textfsm::MAX_TABLE {
            return Err(ReadError::TooLarge);
        }
        row.extend(cells);
    }
    let names = new.iter().map(|index| other.header[*index].clone());
    table.header.extend(names);
    Ok(())
}

/// `table` with the names of [`SHARED_COLUMNS`].
fn with_shared_names(template: &str, mut table: Table) -> Table {
    let Some((_, names)) = SHARED_COLUMNS.iter().find(|(name, _)| *name == template) else {
        return table;
    };
    for (own, shared) in names {
        let taken = table.header.iter().any(|name| name == shared);
        if let Some(name) = table.header.iter_mut().find(|name| name == own) {
            if !taken {
                *name = (*shared).to_string();
            }
        }
    }
    table
}

/// `cell` in one line.
pub fn cell_text(cell: &Cell) -> String {
    match cell {
        Cell::Text(text) => text.clone(),
        Cell::List(items) => {
            let items: Vec<String> = items
                .iter()
                .map(|item| match item {
                    textfsm::Item::Text(text) => text.clone(),
                    textfsm::Item::Groups(groups) => {
                        let groups = groups.iter().filter_map(|(name, text)| {
                            let text = text.as_deref().filter(|text| !text.is_empty())?;
                            Some(format!("{name}={text}"))
                        });
                        groups.collect::<Vec<_>>().join(" ")
                    }
                })
                .collect();
            items.join(", ")
        }
    }
}

/// `table` as CSV (UTF-8 with a byte order mark, for spreadsheets): a row
/// for each row, and one for each host without, which says why.
pub fn table_csv(table: &CommandTable) -> String {
    use crate::export::csv_row;
    let mut text = String::from('\u{feff}');
    let mut header = vec!["host".to_string()];
    header.extend(table.columns.iter().cloned());
    if !table.without.is_empty() {
        header.push("no table".into());
    }
    csv_row(&mut text, &header);
    let blank = |count| std::iter::repeat_n(String::new(), count);
    for row in &table.rows {
        let mut cells = vec![row.host.to_string()];
        cells.extend(row.cells.iter().map(cell_text));
        cells.extend(blank(header.len() - cells.len()));
        csv_row(&mut text, &cells);
    }
    for without in &table.without {
        let mut cells = vec![without.host.to_string()];
        cells.extend(blank(table.columns.len()));
        cells.push(without.reason.clone());
        csv_row(&mut text, &cells);
    }
    text
}
