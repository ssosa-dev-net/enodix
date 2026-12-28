//! A system scheduler in memory (#329): what the app registers and removes,
//! for tests that must never touch the real Task Scheduler or the user's
//! systemd. Clones share one record, so a test keeps one to look at what a
//! `Scheduling` it gave the other to did.

use std::collections::BTreeMap;
use std::sync::{Arc, Mutex};

use enodix_core::schedule::{SystemScheduler, SystemTask};

#[derive(Default)]
struct Record {
    tasks: BTreeMap<String, SystemTask>,
    /// Tasks of the app's name that another user registered (the place
    /// is the whole computer's, as Task Scheduler's folder is).
    theirs: BTreeMap<String, SystemTask>,
    /// Ids registered or removed, in order (`+id`, `-id`).
    calls: Vec<String>,
    refuse_register: Option<String>,
    refuse_unregister: Option<String>,
    /// The one id registrations are refused for (none: every one).
    refused_id: Option<String>,
}

#[derive(Clone, Default)]
pub struct MemoryScheduler(Arc<Mutex<Record>>);

impl MemoryScheduler {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn boxed(&self) -> Box<dyn SystemScheduler> {
        Box::new(self.clone())
    }

    /// The tasks registered now, by id.
    pub fn tasks(&self) -> BTreeMap<String, SystemTask> {
        self.0.lock().unwrap().tasks.clone()
    }

    pub fn calls(&self) -> Vec<String> {
        self.0.lock().unwrap().calls.clone()
    }

    /// Every registration fails, saying `reason` (none: they succeed).
    pub fn refuse_registering(&self, reason: Option<&str>) {
        self.0.lock().unwrap().refuse_register = reason.map(str::to_string);
    }

    /// Registering the task `id` fails, saying `reason`; others succeed.
    pub fn refuse_registering_one(&self, id: &str, reason: &str) {
        let mut record = self.0.lock().unwrap();
        record.refuse_register = Some(reason.to_string());
        record.refused_id = Some(id.to_string());
    }

    /// Every removal fails, saying `reason` (none: they succeed).
    pub fn refuse_removing(&self, reason: Option<&str>) {
        self.0.lock().unwrap().refuse_unregister = reason.map(str::to_string);
    }

    /// Removes the task `id` behind the app's back (the user did, in the
    /// system's own tool).
    pub fn drop_task(&self, id: &str) {
        self.0.lock().unwrap().tasks.remove(id);
    }

    /// Puts `task` in as if registered by something else (an older copy).
    pub fn put(&self, task: SystemTask) {
        self.0.lock().unwrap().tasks.insert(task.id.clone(), task);
    }

    /// Puts `task` in as another user of the computer registered it.
    pub fn put_theirs(&self, task: SystemTask) {
        self.0.lock().unwrap().theirs.insert(task.id.clone(), task);
    }

    /// The other users' tasks there now, by id.
    pub fn theirs(&self) -> BTreeMap<String, SystemTask> {
        self.0.lock().unwrap().theirs.clone()
    }
}

impl SystemScheduler for MemoryScheduler {
    fn register(&self, task: &SystemTask) -> Result<(), String> {
        let mut record = self.0.lock().unwrap();
        if let Some(reason) = &record.refuse_register {
            if record.refused_id.as_ref().is_none_or(|id| *id == task.id) {
                return Err(reason.clone());
            }
        }
        if record.theirs.contains_key(&task.id) {
            return Err("another user's task: left as it is".into());
        }
        record.calls.push(format!("+{}", task.id));
        record.tasks.insert(task.id.clone(), task.clone());
        Ok(())
    }

    fn unregister(&self, id: &str) -> Result<(), String> {
        let mut record = self.0.lock().unwrap();
        if let Some(reason) = &record.refuse_unregister {
            return Err(reason.clone());
        }
        if record.theirs.contains_key(id) {
            // Another user's: none of the current user's to remove.
            return Ok(());
        }
        record.calls.push(format!("-{id}"));
        record.tasks.remove(id);
        Ok(())
    }

    fn fingerprint(&self, id: &str) -> Result<Option<String>, String> {
        Ok(self
            .0
            .lock()
            .unwrap()
            .tasks
            .get(id)
            .map(|task| task.fingerprint.clone()))
    }

    /// Every task of the current user: the fake's whole place is the
    /// app's.
    fn listed(&self) -> Result<Vec<String>, String> {
        Ok(self.0.lock().unwrap().tasks.keys().cloned().collect())
    }
}
