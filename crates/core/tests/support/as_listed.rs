//! Deletes and folder edits as made by a user who has seen everything the
//! workspace lists: what they were shown is what is loaded. A test of its own
//! (`tests/pulled_changes.rs`) has the user who was shown something older.

#![allow(dead_code)]

use enodix_core::checks::CheckRule;
use enodix_core::highlight::HighlightRule;
use enodix_core::platform::PlatformDefinition;
use enodix_core::workspace::{
    EditError, FolderDeletion, Host, HostId, HostsDeleted, SavedFilter, SavedJob, Snippet,
    Workspace,
};

type Done = Result<(), EditError>;

pub trait AsListed {
    fn delete_listed_host(&mut self, id: &HostId) -> Done;
    fn delete_listed_hosts(&mut self, ids: &[HostId]) -> Result<HostsDeleted, EditError>;
    /// Deleted without a question, or not at all.
    fn delete_listed_folder(&mut self, path: &str) -> Done;
    /// Deleted once the user said yes to what the question told them.
    fn delete_listed_folder_with_contents(&mut self, path: &str) -> Done;
    fn describe_folder(&mut self, path: &str, description: Option<&str>) -> Done;
    fn tag_folder(&mut self, path: &str, tags: &[String]) -> Done;
    fn listed_filter(&self, name: &str) -> SavedFilter;
    fn listed_snippet(&self, name: &str) -> Snippet;
    fn listed_job(&self, name: &str) -> SavedJob;
    fn listed_rule(&self, name: &str) -> HighlightRule;
    fn listed_check(&self, name: &str) -> CheckRule;
    fn listed_definition(&self, name: &str) -> PlatformDefinition;
}

fn not_found(what: &str) -> EditError {
    EditError::NotFound(what.into())
}

impl AsListed for Workspace {
    fn delete_listed_host(&mut self, id: &HostId) -> Done {
        let shown = self.host(id).cloned();
        self.delete_host(&shown.ok_or_else(|| not_found(id.as_str()))?)
    }

    fn delete_listed_hosts(&mut self, ids: &[HostId]) -> Result<HostsDeleted, EditError> {
        let shown: Vec<Host> = ids
            .iter()
            .map(|id| self.host(id).unwrap().clone())
            .collect();
        self.delete_hosts(&shown)
    }

    fn delete_listed_folder(&mut self, path: &str) -> Done {
        let shown = self.folder(path).cloned();
        let shown = shown.ok_or_else(|| not_found(path))?;
        self.delete_folder(&shown, FolderDeletion::IfEmpty)
    }

    fn delete_listed_folder_with_contents(&mut self, path: &str) -> Done {
        let shown = self.folder(path).unwrap().clone();
        match self.delete_folder(&shown, FolderDeletion::IfEmpty) {
            Err(EditError::FolderNotEmpty { contents, .. }) => {
                self.delete_folder(&shown, FolderDeletion::WithContents(contents))
            }
            other => other,
        }
    }

    fn describe_folder(&mut self, path: &str, description: Option<&str>) -> Done {
        let shown = self.folder(path).and_then(|f| f.description.clone());
        self.set_folder_description(path, shown.as_deref(), description)
    }

    fn tag_folder(&mut self, path: &str, tags: &[String]) -> Done {
        let shown = self.folder(path).map(|f| f.tags.clone());
        self.set_folder_tags(path, &shown.unwrap_or_default(), tags)
    }

    fn listed_filter(&self, name: &str) -> SavedFilter {
        self.filter(name).unwrap().clone()
    }

    fn listed_snippet(&self, name: &str) -> Snippet {
        self.snippet(name).unwrap().clone()
    }

    fn listed_job(&self, name: &str) -> SavedJob {
        self.saved_job(name).unwrap().clone()
    }

    fn listed_check(&self, name: &str) -> CheckRule {
        self.check_rule(name).unwrap().clone()
    }

    fn listed_rule(&self, name: &str) -> HighlightRule {
        let mut rules = self.highlight_rules().iter();
        let listed = rules.find(|listed| listed.rule.name.eq_ignore_ascii_case(name));
        listed.unwrap().rule.clone()
    }

    fn listed_definition(&self, name: &str) -> PlatformDefinition {
        let mut platforms = self.platforms().iter();
        let listed = platforms.find(|listed| listed.definition.is_named(name));
        listed.unwrap().definition.clone()
    }
}
