//! Asking a secret manager when a login needs it, once for every login that
//! wants the same thing.
//!
//! - **One run for all who wait.** Logins that ask for the same reference
//!   while its client runs share that run and its answer.
//! - **One client at a time per manager**, so that a manager that asks the
//!   user something asks one question at a time. The time limit of a run
//!   starts when its turn comes.
//! - **Held for a short while.** A secret read for a session is held for
//!   [`LOOKUP_HOLD`], so that the hops of one connection and tabs opened
//!   together ask once. A job has handles of its own
//!   ([`SecretLookups::for_job`]): what it read is held until it ends, and
//!   so is a failure, so that a job over many hosts asks once whatever the
//!   answer is. A failure that is about the account or the whole manager
//!   answers the job's other references of it too. Held means in memory,
//!   wiped after.
//! - **Shared only among those who would run the same.** The folders a
//!   client is never run from (the workspace's) are part of what is
//!   shared: a login never takes what a program gave that it would refuse.
//! - **Off the session threads.** Each run has a thread of its own. It ends
//!   when its time is up, when the user stops it, when the vault locks, and
//!   when no login waits for it any more.

use std::collections::{HashMap, HashSet};
use std::fmt;
use std::future::Future;
use std::path::PathBuf;
use std::pin::pin;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Condvar, Mutex, MutexGuard, PoisonError, Weak};
use std::task::{Context, Poll, Wake, Waker};
use std::thread;
use std::time::{Duration, Instant};

use serde::Serialize;
use tokio::sync::watch;

use super::client::{self, ManagerProgram, SecretPrograms};
use super::{
    FailureReason, Reach, SecretFailure, SecretManager, SecretPurpose, SecretReference,
    SecretValueOrReason,
};
use crate::credentials::SecretValue;
use crate::session::{app_folder, inside};

/// How long a client may take, the time the user needs to unlock or approve
/// it included.
pub const LOOKUP_TIME_LIMIT: Duration = Duration::from_secs(60);
/// The same when nobody is there to answer it (a scheduled run).
pub const UNATTENDED_TIME_LIMIT: Duration = Duration::from_secs(30);
/// How long a secret is held after it was read for a session, a Files tab
/// or a program asking the credential agent.
pub const LOOKUP_HOLD: Duration = Duration::from_secs(30);

/// How often a run waiting for its turn looks whether it is still wanted.
const TURN_POLL: Duration = Duration::from_millis(50);

/// What a login asks for.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Wanted {
    pub(crate) reference: SecretReference,
    pub(crate) what: SecretPurpose,
    /// The credential scope the profile is kept under.
    pub(crate) scope: String,
    /// The profile's name.
    pub(crate) profile: String,
}

impl Wanted {
    fn failed(&self, reason: FailureReason) -> SecretFailure {
        SecretFailure {
            manager: self.reference.manager(),
            what: self.what,
            profile: self.profile.clone(),
            reason,
        }
    }
}

/// Asks someone else for it, who is told the folders no client is run from:
/// the running app, for `enodix-cli`.
type AskElsewhere = Box<dyn Fn(&Wanted, &[PathBuf]) -> SecretValueOrReason + Send + Sync>;

/// Who gives the secrets.
enum Source {
    /// The managers' clients on this computer.
    Programs(Mutex<SecretPrograms>),
    Elsewhere(AskElsewhere),
    /// Nobody: every lookup fails.
    Nobody,
}

/// A lookup that runs now, for the interface to show who is asked.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct WaitingLookup {
    pub id: u64,
    pub manager: SecretManager,
    /// The manager's name.
    pub title: String,
    pub what: SecretPurpose,
    /// The profile it is for.
    pub profile: String,
    /// Its client runs: `false` while another one of that manager does.
    pub started: bool,
}

type Listener = Box<dyn Fn(&[WaitingLookup]) + Send + Sync>;

/// The folders no client is run from.
type Refused = Arc<[PathBuf]>;

/// Whose answers they are: the scope, and what it refuses to run.
type Asker = (u64, Refused);

/// What a kept failure answers beside its own reference ([`Reach`]).
#[derive(PartialEq, Eq, Hash)]
enum Failed {
    /// Everything of the manager.
    Manager(SecretManager),
    /// Everything of one account of it.
    Account(SecretManager, Option<String>),
}

impl Failed {
    fn account(reference: &SecretReference) -> Self {
        Self::Account(
            reference.manager(),
            reference.account().map(str::to_ascii_lowercase),
        )
    }
}

/// A run and who waits for it.
struct Flight {
    id: u64,
    wanted: Wanted,
    /// What those who wait refuse to run: all the same.
    refused: Refused,
    started: bool,
    /// The scopes of the logins that wait, each once per login.
    waiting: Vec<u64>,
    stop: Arc<AtomicBool>,
    done: watch::Sender<Option<SecretValueOrReason>>,
}

struct Held {
    outcome: SecretValueOrReason,
    /// `None`: until its scope ends.
    until: Option<Instant>,
}

struct State {
    next: u64,
    flights: Vec<Flight>,
    held: HashMap<(Asker, SecretReference), Held>,
    /// What a manager answered a job that is not about one item.
    failed: HashMap<(Asker, Failed), FailureReason>,
    /// The managers whose client runs.
    busy: HashSet<SecretManager>,
    limit: Duration,
    hold: Duration,
    unattended: bool,
}

struct Shared {
    source: Source,
    state: Mutex<State>,
    turn: Condvar,
    listener: Mutex<Option<Listener>>,
}

/// Whose lookups they are. Its secrets are wiped with its last handle.
struct Scope {
    id: u64,
    /// A job: held until it ends, failures too.
    job: bool,
    shared: Weak<Shared>,
}

impl Drop for Scope {
    fn drop(&mut self) {
        if let Some(shared) = self.shared.upgrade() {
            shared.end_scope(self.id);
        }
    }
}

/// Asks the secret managers for the secrets of credential profiles: see the
/// module. A handle: clones share the runs and what is held.
#[derive(Clone)]
pub struct SecretLookups {
    shared: Arc<Shared>,
    scope: Arc<Scope>,
    /// The folders no client is run from (the workspace's).
    refused: Refused,
}

impl fmt::Debug for SecretLookups {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("SecretLookups").finish_non_exhaustive()
    }
}

impl Shared {
    fn state(&self) -> MutexGuard<'_, State> {
        self.state.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// Tells the listener what waits now. Never called with the state
    /// locked.
    fn tell(&self) {
        let listener = self.listener.lock().unwrap_or_else(PoisonError::into_inner);
        if let Some(listener) = &*listener {
            // Read while the listener is held, so the last one told is told
            // the last state.
            let now = self.state().waiting();
            listener(&now);
        }
    }

    /// Ends the runs `which` picks: whoever waits is told `reason` at once,
    /// and the client is ended by its thread.
    fn cancel(&self, reason: &FailureReason, which: impl Fn(&Flight) -> bool) -> bool {
        let mut state = self.state();
        let (ended, going): (Vec<Flight>, Vec<Flight>) =
            state.flights.drain(..).partition(|flight| which(flight));
        state.flights = going;
        for flight in &ended {
            flight.stop.store(true, Ordering::SeqCst);
            if *reason != FailureReason::VaultLocked {
                state.keep(flight, Err(reason.clone()));
            }
            flight.done.send_replace(Some(Err(reason.clone())));
        }
        drop(state);
        self.turn.notify_all();
        if !ended.is_empty() {
            self.tell();
        }
        !ended.is_empty()
    }

    fn end_scope(&self, scope: u64) {
        // The runs first: one that ends meanwhile would hold its secret.
        self.cancel(&FailureReason::Stopped, |flight| {
            flight.waiting.iter().all(|of| *of == scope)
        });
        let mut state = self.state();
        state.held.retain(|((of, _), _), _| *of != scope);
        state.failed.retain(|((of, _), _), _| *of != scope);
    }

    /// Runs the lookup `id` once its manager's turn comes, on this thread.
    fn run(self: &Arc<Self>, id: u64, wanted: &Wanted, refused: &Refused, stop: &AtomicBool) {
        let manager = wanted.reference.manager();
        let (limit, unattended) = {
            let mut state = self.state();
            loop {
                if stop.load(Ordering::SeqCst) {
                    return;
                }
                if state.busy.insert(manager) {
                    break;
                }
                state = self
                    .turn
                    .wait_timeout(state, TURN_POLL)
                    .unwrap_or_else(PoisonError::into_inner)
                    .0;
            }
            // A run before it may have shown that the manager gives nothing
            // now: a job does not ask it again.
            if let Some(flight) = state.flights.iter_mut().find(|flight| flight.id == id) {
                flight.started = true;
            }
            (state.limit, state.unattended)
        };
        self.tell();
        let known = {
            let state = self.state();
            state
                .flights
                .iter()
                .find(|flight| flight.id == id)
                .and_then(|flight| {
                    let mut known = flight
                        .waiting
                        .iter()
                        .map(|scope| state.failure(&(*scope, refused.clone()), &wanted.reference));
                    let first = known.next().flatten()?;
                    known.all(|other| other.is_some()).then(|| first.clone())
                })
        };
        let outcome = match (known, &self.source) {
            (Some(reason), _) => Err(reason),
            (None, Source::Programs(programs)) => {
                let programs = programs
                    .lock()
                    .unwrap_or_else(PoisonError::into_inner)
                    .clone();
                programs.resolve(manager, refused).and_then(|program| {
                    client::run(
                        &program,
                        programs.path(),
                        &wanted.reference,
                        refused,
                        limit,
                        unattended,
                        stop,
                    )
                })
            }
            (None, Source::Elsewhere(ask)) => ask(wanted, refused),
            (None, Source::Nobody) => Err(FailureReason::Unavailable),
        };

        let mut state = self.state();
        state.busy.remove(&manager);
        let at = state.flights.iter().position(|flight| flight.id == id);
        // Gone: it was cancelled, and those who waited were told.
        if let Some(at) = at {
            let flight = state.flights.remove(at);
            state.keep(&flight, outcome.clone());
            flight.done.send_replace(Some(outcome));
        }
        let hold = state.hold;
        drop(state);
        self.turn.notify_all();
        self.tell();
        // Wiped when its time is up, not only when it is next looked for.
        let shared = Arc::downgrade(self);
        let _ = thread::Builder::new()
            .name("secret manager hold".into())
            .spawn(move || {
                thread::sleep(hold);
                if let Some(shared) = shared.upgrade() {
                    shared.state().drop_expired();
                }
            });
    }
}

impl State {
    fn waiting(&self) -> Vec<WaitingLookup> {
        self.flights
            .iter()
            .map(|flight| {
                let manager = flight.wanted.reference.manager();
                WaitingLookup {
                    id: flight.id,
                    manager,
                    title: manager.title().to_owned(),
                    what: flight.wanted.what,
                    profile: flight.wanted.profile.clone(),
                    started: flight.started,
                }
            })
            .collect()
    }

    fn drop_expired(&mut self) {
        let now = Instant::now();
        self.held
            .retain(|_, held| held.until.is_none_or(|until| until > now));
    }

    /// What a manager answered `asker` before that holds for `reference`
    /// too.
    fn failure(&self, asker: &Asker, reference: &SecretReference) -> Option<&FailureReason> {
        [
            Failed::Manager(reference.manager()),
            Failed::account(reference),
        ]
        .into_iter()
        .find_map(|failed| self.failed.get(&(asker.clone(), failed)))
    }

    /// Holds `outcome` for the scopes that wait for `flight`: a job's until
    /// it ends, others only a secret, for the hold.
    fn keep(&mut self, flight: &Flight, outcome: SecretValueOrReason) {
        let reference = &flight.wanted.reference;
        for scope in flight.waiting.iter().copied().collect::<HashSet<u64>>() {
            let asker = (scope, flight.refused.clone());
            let job = scope % 2 == 1;
            let until = (!job).then(|| Instant::now() + self.hold);
            let failed = match &outcome {
                Err(_) if !job => continue,
                Err(reason) => match reason.reach() {
                    Reach::Reference => None,
                    Reach::Account => Some((Failed::account(reference), reason)),
                    Reach::Manager => Some((Failed::Manager(reference.manager()), reason)),
                },
                Ok(_) => None,
            };
            if let Some((failed, reason)) = failed {
                self.failed.insert((asker, failed), reason.clone());
            } else {
                let held = Held {
                    outcome: outcome.clone(),
                    until,
                };
                self.held.insert((asker, reference.clone()), held);
            }
        }
    }
}

/// A login waiting for a run. Dropping the last one of a run ends it.
struct Waiter {
    lookups: SecretLookups,
    id: u64,
    done: watch::Receiver<Option<SecretValueOrReason>>,
}

impl Waiter {
    async fn outcome(mut self) -> SecretValueOrReason {
        match self.done.wait_for(Option::is_some).await {
            Ok(outcome) => outcome.clone().unwrap_or(Err(FailureReason::Stopped)),
            Err(_) => Err(FailureReason::Stopped),
        }
    }
}

impl Drop for Waiter {
    fn drop(&mut self) {
        let shared = &self.lookups.shared;
        let scope = self.lookups.scope.id;
        let unwanted = {
            let mut state = shared.state();
            let Some(flight) = state.flights.iter_mut().find(|flight| flight.id == self.id) else {
                return;
            };
            if let Some(at) = flight.waiting.iter().position(|of| *of == scope) {
                flight.waiting.remove(at);
            }
            flight.waiting.is_empty()
        };
        if unwanted {
            shared.cancel(&FailureReason::Stopped, |flight| {
                flight.id == self.id && flight.waiting.is_empty()
            });
        }
    }
}

impl SecretLookups {
    fn from_source(source: Source) -> Self {
        let shared = Arc::new(Shared {
            source,
            state: Mutex::new(State {
                next: 0,
                flights: Vec::new(),
                held: HashMap::new(),
                failed: HashMap::new(),
                busy: HashSet::new(),
                limit: LOOKUP_TIME_LIMIT,
                hold: LOOKUP_HOLD,
                unattended: false,
            }),
            turn: Condvar::new(),
            listener: Mutex::new(None),
        });
        let scope = Arc::new(Scope {
            id: 0,
            job: false,
            shared: Arc::downgrade(&shared),
        });
        Self {
            shared,
            scope,
            refused: Arc::from([]),
        }
    }

    /// Lookups that run `programs` on this computer.
    pub fn new(programs: SecretPrograms) -> Self {
        Self::from_source(Source::Programs(Mutex::new(programs)))
    }

    /// Lookups that never run anything: each fails
    /// ([`FailureReason::Unavailable`]). What [`super::super::Profiles`]
    /// has until it is given others.
    pub fn unavailable() -> Self {
        Self::from_source(Source::Nobody)
    }

    /// Lookups answered by `ask`.
    pub(crate) fn elsewhere(
        ask: impl Fn(&Wanted, &[PathBuf]) -> SecretValueOrReason + Send + Sync + 'static,
    ) -> Self {
        Self::from_source(Source::Elsewhere(Box::new(ask)))
    }

    /// These, with nobody there to answer a client that asks something: it
    /// has [`UNATTENDED_TIME_LIMIT`], and its failure says so.
    pub fn unattended(self) -> Self {
        {
            let mut state = self.shared.state();
            state.unattended = true;
            state.limit = UNATTENDED_TIME_LIMIT;
        }
        self
    }

    /// These, giving a client `limit` ([`LOOKUP_TIME_LIMIT`]).
    pub fn with_time_limit(self, limit: Duration) -> Self {
        self.shared.state().limit = limit;
        self
    }

    /// These, holding a secret for `hold` ([`LOOKUP_HOLD`]).
    pub fn with_hold(self, hold: Duration) -> Self {
        self.shared.state().hold = hold;
        self
    }

    /// The same lookups for one job, or one command of the headless binary:
    /// what it asks for is held until the last handle of them is dropped,
    /// a failure too.
    pub fn for_job(&self) -> Self {
        let id = {
            let mut state = self.shared.state();
            state.next += 1;
            // Odd ones are jobs' ([`State::keep`]).
            state.next * 2 + 1
        };
        Self {
            shared: self.shared.clone(),
            scope: Arc::new(Scope {
                id,
                job: true,
                shared: Arc::downgrade(&self.shared),
            }),
            refused: self.refused.clone(),
        }
    }

    /// Ends what these ask for and hold (a job that ended), while other
    /// handles of them may still be there.
    pub(crate) fn end(&self) {
        if self.scope.job {
            self.shared.end_scope(self.scope.id);
        }
    }

    /// These, never running a client from one of `folders` (the
    /// workspace's), whoever's `PATH` or preference it is.
    pub(crate) fn refusing_folders(&self, folders: Vec<PathBuf>) -> Self {
        Self {
            refused: folders.into(),
            ..self.clone()
        }
    }

    /// These, never running a client from one of `folders` either. One that
    /// is in a folder refused already changes nothing, so that what is held
    /// is still shared.
    pub(crate) fn refusing_too(&self, folders: &[PathBuf]) -> Self {
        let mut refused = self.refused.to_vec();
        for folder in folders {
            if inside(&app_folder(folder), &refused).is_none() {
                refused.push(folder.clone());
            }
        }
        if refused.len() == self.refused.len() {
            return self.clone();
        }
        self.refusing_folders(refused)
    }

    /// Uses the clients of `programs` from now on (the preferences
    /// changed). What is held goes, as it may be another program's.
    pub fn set_programs(&self, programs: SecretPrograms) {
        if let Source::Programs(current) = &self.shared.source {
            *current.lock().unwrap_or_else(PoisonError::into_inner) = programs;
            self.forget_recent();
        }
    }

    /// The client run for each manager, for the preferences; empty when
    /// these run none.
    pub fn programs(&self) -> Vec<ManagerProgram> {
        match &self.shared.source {
            Source::Programs(programs) => {
                let programs = programs
                    .lock()
                    .unwrap_or_else(PoisonError::into_inner)
                    .clone();
                programs.list()
            }
            _ => Vec::new(),
        }
    }

    /// Calls `listener` with the lookups that run or wait, at each change.
    /// It must not block.
    pub fn on_change(&self, listener: impl Fn(&[WaitingLookup]) + Send + Sync + 'static) {
        *self
            .shared
            .listener
            .lock()
            .unwrap_or_else(PoisonError::into_inner) = Some(Box::new(listener));
    }

    /// The lookups that run or wait for their turn, oldest first.
    pub fn waiting(&self) -> Vec<WaitingLookup> {
        self.shared.state().waiting()
    }

    /// Stops the lookup `id`: its client is ended, and every login that
    /// waits for it fails ([`FailureReason::Stopped`]). `false` if it was
    /// over already.
    pub fn stop(&self, id: u64) -> bool {
        self.shared
            .cancel(&FailureReason::Stopped, |flight| flight.id == id)
    }

    /// Drops every secret held, a running job's too, and stops every lookup
    /// ([`FailureReason::VaultLocked`]): the vault was locked.
    pub fn forget(&self) {
        // The runs first: one that ends meanwhile would hold its secret.
        self.shared.cancel(&FailureReason::VaultLocked, |_| true);
        self.shared.state().held.clear();
    }

    /// Drops the secrets held for sessions, not a running job's: the
    /// computer was locked, with no vault to lock.
    pub fn forget_recent(&self) {
        self.shared
            .state()
            .held
            .retain(|((scope, _), _), _| *scope != 0);
    }

    /// The device refused `value`, read for `reference`: it is not held for
    /// the next login, by which time the user may have corrected it in the
    /// manager. A job keeps it, as nobody corrects anything between two of
    /// its hosts.
    fn refused_by_device(&self, reference: &SecretReference, value: &str) {
        if self.scope.job {
            return;
        }
        let key = (self.asker(), reference.clone());
        let mut state = self.shared.state();
        let same = |held: &Held| matches!(&held.outcome, Ok(held) if held.expose() == value);
        if state.held.get(&key).is_some_and(same) {
            state.held.remove(&key);
        }
    }

    /// Whether `wanted` is answered without asking the manager now.
    fn holds(&self, wanted: &Wanted) -> bool {
        let asker = self.asker();
        let mut state = self.shared.state();
        state.drop_expired();
        state.failure(&asker, &wanted.reference).is_some()
            || state.held.contains_key(&(asker, wanted.reference.clone()))
    }

    fn asker(&self) -> Asker {
        (self.scope.id, self.refused.clone())
    }

    /// The secret `wanted`, held already or asked for now.
    pub(crate) async fn fetch(&self, wanted: &Wanted) -> Result<SecretValue, SecretFailure> {
        let outcome = match self.join(wanted) {
            Ok(outcome) => outcome,
            Err(waiter) => waiter.outcome().await,
        };
        outcome.map_err(|reason| wanted.failed(reason))
    }

    /// [`Self::fetch`] for a thread that may block. Never call it on one
    /// that serves sessions.
    pub(crate) fn fetch_blocking(&self, wanted: &Wanted) -> Result<SecretValue, SecretFailure> {
        block_on(self.fetch(wanted))
    }

    /// What is held for `wanted`, else a place among those waiting for it.
    fn join(&self, wanted: &Wanted) -> Result<SecretValueOrReason, Waiter> {
        let shared = &self.shared;
        let scope = self.scope.id;
        let mut state = shared.state();
        state.drop_expired();
        let key = (self.asker(), wanted.reference.clone());
        if let Some(held) = state.held.get(&key) {
            return Ok(held.outcome.clone());
        }
        if let Some(reason) = state.failure(&key.0, &wanted.reference) {
            return Ok(Err(reason.clone()));
        }
        if let Some(flight) = state.flights.iter_mut().find(|flight| {
            flight.wanted.reference == wanted.reference && flight.refused == self.refused
        }) {
            flight.waiting.push(scope);
            return Err(Waiter {
                lookups: self.clone(),
                id: flight.id,
                done: flight.done.subscribe(),
            });
        }
        state.next += 1;
        let id = state.next;
        let stop = Arc::new(AtomicBool::new(false));
        let (done, outcome) = watch::channel(None);
        state.flights.push(Flight {
            id,
            wanted: wanted.clone(),
            refused: self.refused.clone(),
            started: false,
            waiting: vec![scope],
            stop: stop.clone(),
            done,
        });
        drop(state);
        let waiter = Waiter {
            lookups: self.clone(),
            id,
            done: outcome,
        };
        let started = {
            let shared = shared.clone();
            let wanted = wanted.clone();
            let refused = self.refused.clone();
            thread::Builder::new()
                .name("secret manager".into())
                .spawn(move || shared.run(id, &wanted, &refused, &stop))
        };
        match started {
            Ok(_) => Err(waiter),
            Err(error) => Ok(Err(FailureReason::NotStarted {
                why: error.kind().to_string(),
            })),
        }
    }
}

/// A secret of a profile that a login reads from its manager when it needs
/// it: the reference, and who to ask.
#[derive(Clone)]
pub struct ManagedSecret {
    pub(crate) wanted: Wanted,
    pub(crate) lookups: SecretLookups,
}

impl ManagedSecret {
    /// Where the secret is.
    pub fn reference(&self) -> &SecretReference {
        &self.wanted.reference
    }

    /// The secret, asked for now.
    pub(crate) async fn get(&self) -> Result<SecretValue, SecretFailure> {
        self.lookups.fetch(&self.wanted).await
    }

    /// Whether [`Self::get`] asks nobody now: it was read a moment ago
    /// ([`LOOKUP_HOLD`]).
    pub(crate) fn is_held(&self) -> bool {
        self.lookups.holds(&self.wanted)
    }

    /// The device refused `value`, which this gave: see
    /// [`SecretLookups::refused_by_device`].
    pub(crate) fn refused_by_device(&self, value: &str) {
        self.lookups.refused_by_device(self.reference(), value);
    }

    /// Who is asked for what, for a person to read while it takes time.
    pub(crate) fn asking(&self) -> String {
        format!(
            "asking {} for {} of the profile {}",
            self.wanted.reference.manager().title(),
            self.wanted.what,
            self.wanted.profile
        )
    }

    /// Lookups of a job that asks whom this asks.
    pub(crate) fn lookups_of_a_job(&self) -> SecretLookups {
        self.lookups.for_job()
    }

    /// Asks through `lookups` instead (a job's).
    pub(crate) fn ask_through(&mut self, lookups: &SecretLookups) {
        let refused = self.lookups.refused.clone();
        self.lookups = SecretLookups {
            refused,
            ..lookups.clone()
        };
    }
}

/// By what is asked for, not by who asks.
impl PartialEq for ManagedSecret {
    fn eq(&self, other: &Self) -> bool {
        self.wanted == other.wanted
    }
}

impl Eq for ManagedSecret {}

impl fmt::Debug for ManagedSecret {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_tuple("ManagedSecret")
            .field(&self.wanted.reference)
            .finish()
    }
}

/// Waits for `future` on this thread, which has no runtime of its own or is
/// one of a runtime's blocking threads.
fn block_on<T>(future: impl Future<Output = T>) -> T {
    struct Unpark(thread::Thread);
    impl Wake for Unpark {
        fn wake(self: Arc<Self>) {
            self.0.unpark();
        }
    }
    let waker = Waker::from(Arc::new(Unpark(thread::current())));
    let mut context = Context::from_waker(&waker);
    let mut future = pin!(future);
    loop {
        match future.as_mut().poll(&mut context) {
            Poll::Ready(value) => return value,
            Poll::Pending => thread::park(),
        }
    }
}
