//! One host tries a stored password first (#488).
//!
//! A job logs in to many hosts with the password of one credential profile.
//! When that password is wrong, every host sends it, and a shared account
//! (TACACS+, RADIUS, Active Directory) is locked for everybody within a
//! second. So a login that nobody sits at asks here before its password
//! goes: those of a job, of a schedule, of many tabs opened at once, and of
//! a tab that reconnects by itself.
//!
//! - **One first.** Until a device has accepted the password in this run
//!   (or [`ACCEPTED_FOR`] before it), one host sends it and the others
//!   wait. Once it is accepted, the rest log in side by side.
//! - **A refusal holds the rest.** The hosts that were waiting are not
//!   tried ([`NotTried`]), and say which host refused it. Each device may
//!   have an account of its own, so the user can go on anyway
//!   ([`LoginGate::job`]). Once a device has accepted it, one that refuses
//!   it fails alone.
//! - **Two at most.** A device that hangs up or says nothing after the
//!   password (but for "too many authentication failures") leaves open whether it counted it, so the next host tries;
//!   but a run sends a password that nobody has accepted
//!   [`MOST_SENT`] times in all. A schedule whose last run got that far is
//!   held like one whose password was refused (#622).
//! - **One way.** Over SSH the password goes the way the device took it
//!   before ([`super::login_methods`]), and the other way only once another
//!   host of the run accepted it. A device nothing is known of may be sent
//!   it both ways, if it is the first (#123).
//! - **The likeliest first.** While hosts of the run that took a login
//!   before are connecting, the others wait for them, so that one device
//!   with an account of its own does not hold a whole run.
//! - **No wait without an end.** A device may say nothing after the
//!   password, or never get to its login: the others wait [`PATIENCE`] for
//!   it and then go on without it. Longer only for one of the same tabs,
//!   where the user is being asked something.
//! - **Nothing after a cancel.** A cancelled job's logins wait until they are
//!   closed: ending the one that tries would let the next one go (#622).
//!
//! Passwords are told apart by a keyed hash made with a secret of this
//! process, with the username: a changed password is another one, never yet
//! tried. No password is kept here. A login by hand is never held, and
//! neither is a password that is typed, a key or the SSH agent.

use std::collections::{BTreeMap, HashMap};
use std::fmt;
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::time::{Duration, Instant, SystemTime};

use tokio::sync::watch;

use super::login_methods::{self, LoginMethod, LoginMethods};
use super::{LockGate, OpenError, Prompter, SessionEvent};

/// How long before a run began an accepted password still counts for it.
const ACCEPTED_FOR: Duration = Duration::from_secs(60);

/// For a tab that reconnects by itself, which belongs to no run: how long a
/// refusal holds it, and a password no device said anything of counts.
/// Directory services count failures over 10 to 30 minutes.
const REFUSED_FOR: Duration = Duration::from_secs(10 * 60);

/// How long a login waits for the one that tries the password to hear what
/// the device says, and for the hosts that took it before to get that far.
/// Directory servers that do not answer are given up on sooner.
const PATIENCE: Duration = Duration::from_secs(30);

/// How often a login that waits looks whether it has waited long enough.
const LOOK_AGAIN: Duration = Duration::from_millis(250);

/// How often a run sends a password nobody has accepted, at most.
const MOST_SENT: usize = 2;

/// Why a host was not tried: another host of the run did not take the same
/// password.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct NotTried {
    /// The hosts it was sent to, as the user knows them.
    pub hosts: Vec<String>,
    /// The device said no; otherwise it hung up or did not answer.
    pub refused: bool,
    /// For a schedule: that was in an earlier run.
    pub earlier: Option<HeldLogin>,
}

/// A credential profile that a schedule does not log in with, as a host
/// refused its password in an earlier run, or as many as a run sends it to
/// did not answer.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct HeldLogin {
    pub profile: String,
    /// The host that refused it; the hosts that did not answer.
    pub host: String,
    /// When, RFC 3339.
    pub at: String,
    /// Nobody refused it: they hung up on it or did not answer.
    pub unanswered: bool,
    /// A device is among them, not only jump hosts.
    pub by_device: bool,
}

impl fmt::Display for HeldLogin {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let at = chrono::DateTime::parse_from_rfc3339(&self.at).map_or_else(
            |_| "in an earlier run".to_owned(),
            |at| {
                at.with_timezone(&chrono::Local)
                    .format("on %Y-%m-%d at %H:%M")
                    .to_string()
            },
        );
        if self.unanswered {
            write!(
                f,
                "{} did not say {at} whether the password is right",
                self.host
            )?;
        } else {
            write!(f, "{} refused the password {at}", self.host)?;
        }
        write!(
            f,
            ", and the profile {} was not changed since: change it, or start the job by hand to try it again",
            self.profile
        )
    }
}

/// The names of `hosts` in a sentence.
pub(crate) fn listed(hosts: &[String]) -> String {
    match hosts {
        [] => "another host".to_owned(),
        [one] => one.clone(),
        [first @ .., last] => format!("{} and {last}", first.join(", ")),
    }
}

impl fmt::Display for NotTried {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        if let Some(earlier) = &self.earlier {
            return earlier.fmt(f);
        }
        let hosts = listed(&self.hosts);
        if self.refused {
            write!(f, "{hosts} refused the password")
        } else {
            write!(f, "{hosts} did not say whether the password is right")
        }
    }
}

/// What the logins of a run with one credential profile came to.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum ProfileOutcome {
    /// A device accepted its password.
    Accepted,
    /// Only a jump host did, and no device said anything against it.
    AcceptedByJumpHost,
    /// No device did, and this one refused it, at `at` (RFC 3339).
    /// `by_device`: it is no jump host, or devices gave no answer as well.
    Refused {
        host: String,
        at: String,
        by_device: bool,
    },
    /// No device said anything, and it went to as many as a run sends it to
    /// ([`MOST_SENT`]), these: they hung up on it or did not answer. It went
    /// to the first at `at` (RFC 3339). `by_device`: not only jump hosts.
    Unanswered {
        hosts: Vec<String>,
        at: String,
        by_device: bool,
    },
}

/// A login of a run whose password the server hung up on or did not answer
/// for, while none in its place has accepted it.
struct Silence {
    place: Place,
    host: String,
    /// The credential profile it was sent with.
    profile: Option<String>,
    /// When it went there, RFC 3339.
    at: String,
}

/// A username and password, as a keyed hash.
#[derive(Clone, Copy, PartialEq, Eq, Hash)]
struct CredentialKey([u8; 32]);

/// What a login goes to. A jump host may ask another directory than the
/// devices behind it, so that one accepted a password says nothing of the
/// other.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Place {
    Device,
    JumpHost,
}

/// Which logins began together.
#[derive(Clone, Copy, PartialEq, Eq)]
enum RunId {
    /// The tabs the user asked for at this time.
    Tabs(SystemTime),
    /// A job, or a login of its own.
    Own(u64),
}

/// The login that tries a password for the others.
struct Trying {
    turn: u64,
    host: String,
    run: RunId,
    since: Instant,
    /// The user is being asked something on the way.
    asking: bool,
}

impl Trying {
    /// Whether a login of `run` still waits for it.
    fn is_waited_for(&self, run: RunId, patience: Duration) -> bool {
        (self.asking && self.run == run) || self.since.elapsed() < patience
    }
}

/// A password on its way to a server, that nobody there has accepted.
struct Sent {
    at: Instant,
    host: String,
    place: Place,
}

/// What is known of one password.
#[derive(Default)]
struct Credential {
    /// When a device, and when a jump host, last accepted it.
    accepted: [Option<Instant>; 2],
    /// The last refusal, and whose.
    refused: Option<(Instant, String)>,
    /// When it was sent, and to whom, since it was last accepted there.
    sent: Vec<Sent>,
    trying: Option<Trying>,
    /// The hosts that took their login before and are connecting, each with
    /// its run.
    known: Vec<(RunId, String)>,
}

#[derive(Default)]
struct State {
    credentials: HashMap<CredentialKey, Credential>,
    turns: u64,
    runs: u64,
}

struct Inner {
    secret: [u8; 32],
    state: Mutex<State>,
    /// Counts what changed, for those who wait.
    changed: watch::Sender<u64>,
    methods: LoginMethods,
    /// [`PATIENCE`], but in tests.
    patience: Duration,
}

/// The gate every login goes through that sends a stored password with
/// nobody at the pane. Cloning gives another handle to the same.
#[derive(Clone)]
pub(crate) struct LoginGate(Arc<Inner>);

fn locked<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(PoisonError::into_inner)
}

impl LoginGate {
    pub(super) fn new(methods: LoginMethods) -> Self {
        let mut secret = [0u8; 32];
        getrandom::fill(&mut secret).expect("the system gives random bytes");
        Self(Arc::new(Inner {
            secret,
            state: Mutex::default(),
            changed: watch::channel(0).0,
            methods,
            patience: PATIENCE,
        }))
    }

    /// A login waits for another's for `patience` here. For a new gate.
    pub(super) fn be_patient_for(&mut self, patience: Duration) {
        Arc::get_mut(&mut self.0)
            .expect("set before the gate is shared")
            .patience = patience;
    }

    fn key(&self, username: &str, password: &str) -> CredentialKey {
        use hmac::{KeyInit, Mac};
        let mut mac =
            hmac::Hmac::<sha2::Sha256>::new_from_slice(&self.0.secret).expect("any key length");
        // An account is one whatever its case: directories fold it.
        let username = username.trim().to_lowercase();
        for field in [username.as_bytes(), password.as_bytes()] {
            mac.update(&(field.len() as u64).to_le_bytes());
            mac.update(field);
        }
        CredentialKey(mac.finalize().into_bytes().into())
    }

    /// Something changed: those who wait look again.
    fn tell(&self) {
        self.0
            .changed
            .send_modify(|changes| *changes = changes.wrapping_add(1));
    }

    fn run(&self, kind: Kind) -> LoginRun {
        let mut state = locked(&self.0.state);
        state.runs += 1;
        LoginRun {
            gate: self.clone(),
            id: RunId::Own(state.runs),
            kind,
            host: None,
            profile: None,
            outcomes: Arc::default(),
            silences: Arc::default(),
            sent: Arc::default(),
            held: Arc::default(),
            lock: None,
            cancelled: None,
        }
    }

    /// For a login a person asked for by itself: never held. What it finds
    /// out holds nobody either, but a password it saw accepted counts.
    pub(super) fn by_hand(&self) -> LoginRun {
        self.run(Kind::ByHand)
    }

    /// For one of the tabs that the user asked for together at `asked`.
    pub(super) fn together(&self, asked: SystemTime) -> LoginRun {
        let now = Instant::now();
        // The clock may have been set back since.
        let ago = asked.elapsed().unwrap_or_default();
        LoginRun {
            id: RunId::Tabs(asked),
            ..self.run(Kind::Run {
                since: now.checked_sub(ago).unwrap_or(now),
                anyway: false,
            })
        }
    }

    /// For a tab that reconnects by itself.
    pub(super) fn by_itself(&self) -> LoginRun {
        self.run(Kind::ByItself)
    }

    /// For the hosts of a job that starts now. `anyway`: the user knows that
    /// a host may refuse the password and wants every host tried. `lock`
    /// ends a wait once the vault is locked.
    pub(crate) fn job(&self, anyway: bool, lock: LockGate) -> LoginRun {
        LoginRun {
            lock: Some(lock),
            ..self.run(Kind::Run {
                since: Instant::now(),
                anyway,
            })
        }
    }
}

/// What kind of login asks.
#[derive(Clone, Copy)]
enum Kind {
    ByHand,
    /// One of many that began together.
    Run {
        since: Instant,
        /// Never held, and waits for nobody.
        anyway: bool,
    },
    /// One of no run, with nobody who asked for it.
    ByItself,
}

/// The logins that began together: a job's, or those of many tabs. Each
/// host has its own copy, with its name.
#[derive(Clone)]
pub(crate) struct LoginRun {
    gate: LoginGate,
    id: RunId,
    kind: Kind,
    /// The host's name, for those that are not tried because of it.
    host: Option<Arc<str>>,
    /// The credential profile the host logs in with.
    profile: Option<Arc<str>>,
    /// What each profile's logins to devices, and those to jump hosts, came
    /// to.
    outcomes: Arc<Mutex<[BTreeMap<String, ProfileOutcome>; 2]>>,
    /// The logins that nothing was said of, by password.
    silences: Arc<Mutex<HashMap<CredentialKey, Vec<Silence>>>>,
    /// The password that went to the device itself last ([`Self::let_in`]).
    sent: Arc<Mutex<Option<CredentialKey>>>,
    /// The profiles that are not logged in with at all, by name.
    held: Arc<BTreeMap<String, HeldLogin>>,
    lock: Option<LockGate>,
    /// Set once the job is cancelled.
    cancelled: Option<watch::Receiver<bool>>,
}

/// The login of one server, as the gate sees it.
pub(super) struct StoredLogin<'a> {
    /// It answers the questions of a telnet or serial console.
    pub(super) console: bool,
    pub(super) host: &'a str,
    pub(super) port: u16,
    pub(super) username: &'a str,
    pub(super) password: &'a str,
    /// The jump host's name and credential profile, if it is one.
    pub(super) jump_host: Option<(&'a str, Option<&'a str>)>,
}

impl LoginRun {
    /// The same run, for the login of the host called `name`, with its
    /// credential profile.
    pub(crate) fn for_host(mut self, name: &str, profile: Option<&str>) -> Self {
        self.host = Some(name.into());
        self.profile = profile.map(Into::into);
        self.sent = Arc::default();
        self
    }

    /// The same run, which does not log in with the profiles in `held`: it
    /// passes on what an earlier one found out.
    pub(crate) fn holding(mut self, held: Vec<HeldLogin>) -> Self {
        for login in &held {
            let (host, at) = (login.host.clone(), login.at.clone());
            let by_device = login.by_device;
            let outcome = if login.unanswered {
                ProfileOutcome::Unanswered {
                    hosts: vec![host],
                    at,
                    by_device,
                }
            } else {
                ProfileOutcome::Refused {
                    host,
                    at,
                    by_device,
                }
            };
            let outcomes = &mut locked(&self.outcomes)[Place::Device as usize];
            outcomes.insert(login.profile.clone(), outcome);
        }
        let held = held.into_iter().map(|login| (login.profile.clone(), login));
        self.held = Arc::new(held.collect());
        self
    }

    /// The same run, whose logins send nothing more once `cancelled` says
    /// so: whoever cancels it closes them.
    pub(crate) fn until(mut self, cancelled: watch::Receiver<bool>) -> Self {
        self.cancelled = Some(cancelled);
        self
    }

    fn is_cancelled(&self) -> bool {
        self.cancelled.as_ref().is_some_and(|is| *is.borrow())
    }

    /// Whether its logins are broken off from here, by a cancel or a lock of
    /// the vault: then their end says nothing of the device.
    fn is_broken_off(&self) -> bool {
        self.is_cancelled() || self.lock.as_ref().is_some_and(LockGate::locked)
    }

    /// Whether the login of `username` at `host` was accepted before.
    pub(crate) fn knows(&self, console: bool, host: &str, port: u16, username: &str) -> bool {
        let login = login_methods::key(console, host, port, username);
        self.gate.0.methods.get(&login).is_some()
    }

    /// Why `login` is not to go now, if it is known yet: asked before
    /// anything is connected to.
    pub(super) fn holds(&self, login: &StoredLogin<'_>) -> Option<NotTried> {
        match self.pass(login).look(false) {
            Look::Held(why) => Some(why),
            Look::Go | Look::Wait(_) | Look::Cancelled => None,
        }
    }

    /// Whether a person asked for this one login: nothing holds it.
    pub(super) fn is_by_hand(&self) -> bool {
        matches!(self.kind, Kind::ByHand)
    }

    /// What the logins of the run came to so far, by profile. What a device
    /// said counts first: a jump host that accepts a password says nothing of
    /// the devices that did not answer for it.
    pub(crate) fn outcomes(&self) -> BTreeMap<String, ProfileOutcome> {
        let [mut outcomes, of_jump_hosts] = locked(&self.outcomes).clone();
        let (accepted, refused): (Vec<_>, Vec<_>) = of_jump_hosts
            .into_iter()
            .partition(|(_, outcome)| *outcome == ProfileOutcome::AcceptedByJumpHost);
        let unanswered = self.unanswered();
        let others = refused.into_iter().chain(unanswered.iter().cloned());
        for (profile, outcome) in others.chain(accepted) {
            outcomes.entry(profile).or_insert(outcome);
        }
        // A jump host's refusal is named first, but where every host is tried
        // anyway, devices may have given no answer beside it.
        for (profile, silent) in unanswered {
            if let (
                Some(ProfileOutcome::Refused { by_device, .. }),
                ProfileOutcome::Unanswered {
                    by_device: devices, ..
                },
            ) = (outcomes.get_mut(&profile), silent)
            {
                *by_device |= devices;
            }
        }
        outcomes
    }

    /// The profiles whose password went to as many servers as a run sends it
    /// to, with no word from any.
    fn unanswered(&self) -> Vec<(String, ProfileOutcome)> {
        let silences = locked(&self.silences);
        // One device may have trouble of its own.
        let enough = silences.values().filter(|of| of.len() >= MOST_SENT);
        let mut unanswered = Vec::new();
        for logins in enough {
            // Enough to name, where every host is tried anyway.
            let mut hosts: Vec<String> = Vec::new();
            for login in logins {
                if hosts.len() < MOST_SENT && !hosts.contains(&login.host) {
                    hosts.push(login.host.clone());
                }
            }
            let by_device = logins.iter().any(|login| login.place == Place::Device);
            for profile in logins.iter().filter_map(|login| login.profile.clone()) {
                let outcome = ProfileOutcome::Unanswered {
                    hosts: hosts.clone(),
                    at: logins[0].at.clone(),
                    by_device,
                };
                unanswered.push((profile, outcome));
            }
        }
        unanswered
    }

    /// The password `key` is right at `place`, where a login of `profile`
    /// sent it: what is known of it there so far no longer counts.
    fn right(&self, key: CredentialKey, place: Place, profile: Option<&str>) {
        let mut state = locked(&self.gate.0.state);
        let credential = state.credentials.entry(key).or_default();
        credential.accepted[place as usize] = Some(Instant::now());
        credential.sent.retain(|sent| sent.place != place);
        if let Some(silences) = locked(&self.silences).get_mut(&key) {
            silences.retain(|silence| silence.place != place);
        }
        if let Some(profile) = profile {
            let outcome = match place {
                Place::Device => ProfileOutcome::Accepted,
                Place::JumpHost => ProfileOutcome::AcceptedByJumpHost,
            };
            let outcomes = &mut locked(&self.outcomes)[place as usize];
            outcomes.insert(profile.to_owned(), outcome);
        }
    }

    /// The console of this run's host let in whoever drives it. If a password
    /// went there, the device took it, also when the login was no longer
    /// watched by then: a prompt may come late, or after a lot of output.
    pub(crate) fn let_in(&self) {
        let sent = locked(&self.sent).take();
        if let Some(key) = sent {
            self.right(key, Place::Device, self.profile.as_deref());
            self.gate.tell();
        }
    }

    /// `login`, on its way through the gate.
    pub(super) fn pass(&self, login: &StoredLogin<'_>) -> LoginPass {
        let key = self.gate.key(login.username, login.password);
        let name = login_methods::key(login.console, login.host, login.port, login.username);
        let method = self.gate.0.methods.get(&name);
        let known = method.is_some() && !matches!(self.kind, Kind::ByHand);
        let (host, profile, place) = match login.jump_host {
            Some((name, profile)) => (
                format!("the jump host {name}"),
                profile.map(str::to_owned),
                Place::JumpHost,
            ),
            None => (
                self.host.as_deref().unwrap_or(login.host).to_owned(),
                self.profile.as_deref().map(str::to_owned),
                Place::Device,
            ),
        };
        if known {
            let mut state = locked(&self.gate.0.state);
            let credential = state.credentials.entry(key).or_default();
            credential.known.push((self.id, host.clone()));
        }
        LoginPass {
            run: self.clone(),
            key,
            place,
            host,
            profile,
            login: name,
            method,
            known,
            turn: None,
            waiting: None,
            sent: None,
            refused: false,
            accepted: false,
        }
    }
}

/// What a login that asks is to do.
#[derive(Debug, PartialEq, Eq)]
pub(super) enum Look {
    /// Send the password.
    Go,
    /// Another login finds out first: this host's.
    Wait(String),
    /// Do not.
    Held(NotTried),
    /// The job was cancelled: wait to be closed.
    Cancelled,
}

/// One server's login on its way through the gate: dropped once it is over,
/// however it ended.
pub(super) struct LoginPass {
    run: LoginRun,
    key: CredentialKey,
    place: Place,
    /// Whose it is, for the others.
    host: String,
    profile: Option<String>,
    /// The login's name in [`LoginMethods`], and what it says.
    login: String,
    method: Option<LoginMethod>,
    /// Counted in [`Credential::known`].
    known: bool,
    /// It tries the password for the others.
    turn: Option<u64>,
    /// Since when it waits for the hosts that took the login before.
    waiting: Option<Instant>,
    /// When the password first went to the server, RFC 3339.
    sent: Option<String>,
    refused: bool,
    accepted: bool,
}

impl Credential {
    /// A login is through: the `turn` it had, and its run and host if it was
    /// counted as one of the `known`.
    fn let_go(&mut self, turn: Option<u64>, known: Option<(RunId, &str)>) {
        let counted = known.and_then(|(run, host)| {
            let mut known = self.known.iter();
            known.position(|(of, name)| *of == run && name == host)
        });
        if let Some(counted) = counted {
            self.known.swap_remove(counted);
        }
        self.trying.take_if(|trying| Some(trying.turn) == turn);
    }

    /// Whether the login with this `turn` is the one that tries.
    fn has_the_turn(&self, turn: Option<u64>) -> bool {
        self.trying.as_ref().map(|trying| trying.turn) == turn
    }

    /// Whether a login of `kind` at `place` may take it that the password is
    /// right.
    fn stands(&self, kind: Kind, place: Place) -> bool {
        let Some(accepted) = self.accepted[place as usize] else {
            return false;
        };
        let began = match kind {
            Kind::Run { since, .. } => since,
            Kind::ByHand | Kind::ByItself => Instant::now(),
        };
        // One that refused it since the run began fails alone; before that,
        // the last word counts.
        accepted >= began
            || (began.duration_since(accepted) < ACCEPTED_FOR
                && self.refused.as_ref().is_none_or(|(at, _)| *at < accepted))
    }

    /// Why the password is not to be sent, if it is not.
    fn held(&self, kind: Kind, place: Place) -> Option<NotTried> {
        let now = Instant::now();
        let within = |at: Instant| match kind {
            Kind::Run { since, .. } => at >= since,
            Kind::ByHand | Kind::ByItself => now.duration_since(at) < REFUSED_FOR,
        };
        let accepted = self.accepted[place as usize];
        if let Some((at, host)) = &self.refused {
            if within(*at) && accepted.is_none_or(|accepted| accepted < *at) {
                return Some(NotTried {
                    hosts: vec![host.clone()],
                    refused: true,
                    earlier: None,
                });
            }
        }
        let mut hosts: Vec<String> = Vec::new();
        let mut times = 0;
        for sent in self.sent.iter().filter(|sent| within(sent.at)) {
            times += 1;
            if !hosts.contains(&sent.host) {
                hosts.push(sent.host.clone());
            }
        }
        (times >= MOST_SENT).then_some(NotTried {
            hosts,
            refused: false,
            earlier: None,
        })
    }
}

impl LoginPass {
    /// Nothing holds it: a person asked for this one login, or for every
    /// host to be tried.
    fn free(&self) -> bool {
        matches!(self.run.kind, Kind::ByHand | Kind::Run { anyway: true, .. })
    }

    /// What the login is to do now; with `take`, it is the one to try if
    /// nobody else does.
    pub(super) fn look(&mut self, take: bool) -> Look {
        if self.run.is_cancelled() {
            return Look::Cancelled;
        }
        if self.free() {
            return Look::Go;
        }
        let held = self
            .profile
            .as_ref()
            .and_then(|name| self.run.held.get(name));
        if let Some(earlier) = held {
            return Look::Held(NotTried {
                hosts: vec![earlier.host.clone()],
                refused: !earlier.unanswered,
                earlier: Some(earlier.clone()),
            });
        }
        let mut state = locked(&self.run.gate.0.state);
        let state = &mut *state;
        let credential = state.credentials.entry(self.key).or_default();
        if credential.stands(self.run.kind, self.place) {
            return Look::Go;
        }
        // Its turn may have gone to another since, as it took too long.
        if self.turn.is_some() {
            if credential.has_the_turn(self.turn) {
                return Look::Go;
            }
            self.turn = None;
        }
        let patience = self.run.gate.0.patience;
        // Someone is still finding out: the device may yet take the other
        // way of sending it.
        if let Some(trying) = &credential.trying {
            if trying.is_waited_for(self.run.id, patience) {
                return Look::Wait(trying.host.clone());
            }
        }
        if let Some(why) = credential.held(self.run.kind, self.place) {
            return Look::Held(why);
        }
        if !self.known {
            let of_the_run = |(run, _): &&(RunId, String)| *run == self.run.id;
            let mut likely = credential.known.iter().filter(of_the_run);
            if let Some((_, host)) = likely.next() {
                let since = *self.waiting.get_or_insert_with(Instant::now);
                if since.elapsed() < patience {
                    let others = likely.next().map_or("", |_| " or another host");
                    return Look::Wait(format!("{host}{others}"));
                }
            }
        }
        if take {
            state.turns += 1;
            self.turn = Some(state.turns);
            credential.trying = Some(Trying {
                turn: state.turns,
                host: self.host.clone(),
                run: self.run.id,
                since: Instant::now(),
                asking: false,
            });
        }
        Look::Go
    }

    /// The user is being asked something before the login goes on, or no
    /// longer: the device has its time to answer from then on.
    pub(super) fn asks(&mut self, asking: bool) {
        let mut state = locked(&self.run.gate.0.state);
        let trying = state
            .credentials
            .get_mut(&self.key)
            .and_then(|credential| credential.trying.as_mut())
            .filter(|trying| Some(trying.turn) == self.turn);
        if let Some(trying) = trying {
            trying.asking = asking;
            trying.since = Instant::now();
        }
    }

    /// Whether the login that tries the password asks its user something.
    fn waits_for_a_person(&self) -> bool {
        let state = locked(&self.run.gate.0.state);
        let credential = state.credentials.get(&self.key);
        credential
            .and_then(|credential| credential.trying.as_ref())
            .is_some_and(|trying| trying.asking)
    }

    /// The password goes to the server now.
    pub(super) fn sending(&mut self) {
        self.sent.get_or_insert_with(now);
        if self.place == Place::Device {
            *locked(&self.run.sent) = Some(self.key);
        }
        if matches!(self.run.kind, Kind::ByHand) {
            return;
        }
        let mut state = locked(&self.run.gate.0.state);
        let credential = state.credentials.entry(self.key).or_default();
        let now = Instant::now();
        // The device has its time to answer from now on, each time.
        if self.turn.is_some() && credential.has_the_turn(self.turn) {
            if let Some(trying) = &mut credential.trying {
                trying.since = now;
            }
        }
        if !credential.stands(self.run.kind, self.place) {
            // Only what may still hold somebody is kept: the last ones may
            // always, in a run that takes long.
            let last = (credential.sent.len() + 1).saturating_sub(MOST_SENT);
            let over = credential.sent[..last]
                .iter()
                .take_while(|sent| now.duration_since(sent.at) >= REFUSED_FOR)
                .count();
            credential.sent.drain(..over);
            credential.sent.push(Sent {
                at: now,
                host: self.host.clone(),
                place: self.place,
            });
        }
    }

    /// The server refused it, by one way of sending it at least. The others
    /// learn so once this login is over, unless it is accepted yet.
    pub(super) fn refused(&mut self) {
        self.refused = true;
    }

    /// The server ended the connection as it takes no more logins: it refused
    /// the password, if that went to it (#658).
    pub(super) fn refused_if_sent(&mut self) {
        self.refused |= self.sent.is_some();
    }

    /// The login goes on by other answers, and whether the password was
    /// right is not known: it stays counted as sent.
    pub(super) fn undecided(&mut self) {
        self.refused = false;
    }

    /// The server accepted it, sent by `method`.
    pub(super) fn accepted(&mut self, method: LoginMethod) {
        self.accepted = true;
        self.run
            .right(self.key, self.place, self.profile.as_deref());
        {
            let mut state = locked(&self.run.gate.0.state);
            let credential = state.credentials.entry(self.key).or_default();
            // Those behind it need not wait until this login is over.
            let known = std::mem::take(&mut self.known).then_some((self.run.id, &*self.host));
            credential.let_go(self.turn.take(), known);
        }
        self.run.gate.0.methods.remember(&self.login, method);
        self.run.gate.tell();
    }

    /// Whether the device is known to take the password at its own question
    /// alone: the password method is not tried first. A person's own login
    /// goes as it always did.
    pub(super) fn asks_itself(&self) -> bool {
        !matches!(self.run.kind, Kind::ByHand)
            && self.method == Some(LoginMethod::KeyboardInteractive)
    }

    /// Whether the password may go to the same server by the other method,
    /// refused by the first.
    pub(super) fn may_try_the_other_way(&self) -> bool {
        if matches!(self.run.kind, Kind::ByHand) {
            return true;
        }
        let state = locked(&self.run.gate.0.state);
        let credential = state.credentials.get(&self.key);
        if credential.is_some_and(|known| known.stands(self.run.kind, self.place)) {
            return true;
        }
        self.method.is_none()
            && (self.free()
                || credential.is_none_or(|known| known.held(self.run.kind, self.place).is_none()))
    }
}

impl Drop for LoginPass {
    /// The login is over: what it found out holds the others, or lets the
    /// next one try.
    fn drop(&mut self) {
        let refused = self.refused && !self.accepted;
        // Sent, and no word.
        let unanswered = (!refused && !self.accepted && !self.run.is_broken_off())
            .then(|| self.sent.take())
            .flatten();
        if refused {
            self.run.gate.0.methods.forget(&self.login);
            // A prompt it shows after that is of something else.
            if self.place == Place::Device {
                locked(&self.run.sent).take();
            }
        }
        if matches!(self.run.kind, Kind::ByHand) {
            return;
        }
        if unanswered.is_some() {
            // It goes last next time.
            self.run.gate.0.methods.forget(&self.login);
        }
        {
            let mut state = locked(&self.run.gate.0.state);
            let credential = state.credentials.entry(self.key).or_default();
            credential.let_go(self.turn, self.known.then_some((self.run.id, &*self.host)));
            if refused {
                credential.refused = Some((Instant::now(), self.host.clone()));
            }
            let stands = credential.stands(self.run.kind, self.place);
            if let Some(at) = unanswered.filter(|_| !stands) {
                let mut silences = locked(&self.run.silences);
                silences.entry(self.key).or_default().push(Silence {
                    place: self.place,
                    host: self.host.clone(),
                    profile: self.profile.clone(),
                    at,
                });
            }
        }
        if let Some(profile) = self.profile.as_ref().filter(|_| refused) {
            locked(&self.run.outcomes)[self.place as usize]
                .entry(profile.clone())
                .or_insert_with(|| ProfileOutcome::Refused {
                    host: self.host.clone(),
                    at: now(),
                    by_device: self.place == Place::Device,
                });
        }
        self.run.gate.tell();
    }
}

/// The time here and now, RFC 3339.
fn now() -> String {
    chrono::Local::now().to_rfc3339_opts(chrono::SecondsFormat::Millis, false)
}

/// A device that hung up on a login that was waiting for its turn, as many
/// do after a minute or two without one: nothing went to it, so it is
/// connected to again.
pub(super) struct ConnectAgain {
    times: u8,
    now: bool,
}

impl ConnectAgain {
    /// How often one login is connected again at most.
    const MOST: u8 = 3;
}

impl Prompter {
    /// The device hung up while the login waited: the error if it does so
    /// each time.
    pub(super) fn hung_up_waiting(&mut self) -> OpenError {
        let times = self.again.as_ref().map_or(0, |again| again.times) + 1;
        self.again = Some(ConnectAgain { times, now: true });
        OpenError::Connect(
            "the device closed the connection while the login waited for another host's".into(),
        )
    }

    /// Whether what failed is worth connecting to again, as
    /// [`Self::hung_up_waiting`] was called since this was last asked.
    pub(super) fn connect_again(&mut self) -> bool {
        self.again.as_mut().is_some_and(|again| {
            std::mem::take(&mut again.now) && again.times <= ConnectAgain::MOST
        })
    }

    /// Whether the password that was refused may go to the same server by
    /// the other method (#488).
    pub(super) fn may_try_the_other_way(&self) -> bool {
        self.pass
            .as_ref()
            .is_none_or(LoginPass::may_try_the_other_way)
    }

    /// The stored password was accepted, sent by `method`.
    pub(super) fn password_accepted(&mut self, method: LoginMethod) {
        if let Some(pass) = &mut self.pass {
            pass.accepted(method);
        }
    }

    /// The login went on by other answers than the stored password's.
    pub(super) fn password_undecided(&mut self) {
        if let Some(pass) = &mut self.pass {
            pass.undecided();
        }
    }

    /// Waits until the login's stored password may go to the server, if it
    /// has one ([`Prompter::pass`]); with `take`, this login may be the one
    /// that finds out for the others. Whether it had to wait, or why it is
    /// not to go. The connect timeout stops meanwhile, and a lock of the
    /// vault ends the wait.
    pub(super) async fn password_turn(&mut self, take: bool) -> Result<bool, OpenError> {
        let Some(mut pass) = self.pass.take() else {
            return Ok(false);
        };
        let waited = self.wait_for_turn(&mut pass, take).await;
        self.pass = Some(pass);
        waited
    }

    async fn wait_for_turn(&self, pass: &mut LoginPass, take: bool) -> Result<bool, OpenError> {
        let mut changes = pass.run.gate.0.changed.subscribe();
        let mut look = pass.look(take);
        match look {
            Look::Go => return Ok(false),
            Look::Held(why) => return Err(OpenError::NotTried(why)),
            Look::Wait(_) | Look::Cancelled => {}
        }
        let lock = pass.run.lock.clone();
        // It ends by itself, unless the login it waits for asks its user.
        let (asked, asking) = watch::channel(pass.waits_for_a_person());
        let turn = async {
            let mut said = None;
            loop {
                match look {
                    Look::Go => return Some(Ok(true)),
                    Look::Held(why) => return Some(Err(OpenError::NotTried(why))),
                    Look::Wait(host) => {
                        if said.as_ref() != Some(&host) {
                            self.waits_for_password(Some(&host));
                            said = Some(host);
                        }
                    }
                    // Whoever cancelled the job closes it: an error here
                    // would only be passed on to those who wait for it.
                    Look::Cancelled => return std::future::pending().await,
                }
                // Also without a change: it does not wait for good.
                if let Ok(changed) = tokio::time::timeout(LOOK_AGAIN, changes.changed()).await {
                    changed.ok()?;
                }
                look = pass.look(take);
                let person = matches!(look, Look::Wait(_)) && pass.waits_for_a_person();
                asked.send_if_modified(|asked| std::mem::replace(asked, person) != person);
            }
        };
        let turn = self.user.during_anothers(asking, async {
            match &lock {
                Some(lock) => lock.until_lock(turn).await,
                None => turn.await,
            }
        });
        let waited = turn.await.unwrap_or(Err(OpenError::VaultLocked));
        self.waits_for_password(None);
        waited
    }

    /// Says what the login waits for: that `host` has accepted the same
    /// password; `None` once it is over.
    fn waits_for_password(&self, host: Option<&str>) {
        let _ = self.events.send(SessionEvent::Waiting(host.map(waits_for)));
    }
}

/// What a login that waits says it waits for: that `host` has accepted the
/// same password.
pub(super) fn waits_for(host: &str) -> String {
    format!("{host} to accept the same password")
}

/// A pass of a run of many hosts, for the tests of what uses one.
#[cfg(test)]
pub(super) fn a_pass() -> LoginPass {
    let gate = LoginGate::new(LoginMethods::in_memory());
    gate.together(SystemTime::now()).pass(&StoredLogin {
        console: true,
        host: "r1",
        port: 23,
        username: "admin",
        password: "secret",
        jump_host: None,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    const RIGHT: &str = "right";

    fn gate() -> LoginGate {
        LoginGate::new(LoginMethods::in_memory())
    }

    fn login<'a>(host: &'a str, password: &'a str) -> StoredLogin<'a> {
        StoredLogin {
            console: false,
            host,
            port: 22,
            username: "admin",
            password,
            jump_host: None,
        }
    }

    fn refused_by(host: &str) -> Look {
        Look::Held(NotTried {
            hosts: vec![host.into()],
            refused: true,
            earlier: None,
        })
    }

    #[test]
    fn one_host_tries_and_the_others_go_once_it_is_in() {
        let run = gate().together(SystemTime::now());
        let mut r1 = run.pass(&login("r1", RIGHT));
        let mut r2 = run.pass(&login("r2", RIGHT));
        assert_eq!(r1.look(true), Look::Go);
        assert_eq!(r2.look(true), Look::Wait("r1".into()));
        r1.sending();
        r1.accepted(LoginMethod::Password);
        let mut r3 = run.pass(&login("r3", RIGHT));
        assert_eq!(r2.look(true), Look::Go);
        assert_eq!(r3.look(true), Look::Go);
        // One that refuses it now fails alone.
        r2.sending();
        r2.refused();
        drop(r2);
        assert_eq!(r3.look(true), Look::Go);
    }

    #[test]
    fn a_refusal_holds_the_rest_of_its_run_only() {
        let gate = gate();
        let run = gate.together(SystemTime::now());
        let mut r1 = run.pass(&login("r1", "wrong"));
        let mut r2 = run.pass(&login("r2", "wrong"));
        assert_eq!(r1.look(true), Look::Go);
        r1.sending();
        r1.refused();
        // It may still take the password the other way.
        assert_eq!(r2.look(true), Look::Wait("r1".into()));
        assert!(r1.may_try_the_other_way());
        r1.sending();
        assert!(!r1.may_try_the_other_way());
        drop(r1);
        assert_eq!(r2.look(true), refused_by("r1"));
        // The changed password is another one.
        assert_eq!(run.pass(&login("r2", RIGHT)).look(true), Look::Go);
        // Someone sees to it: by hand, anyway, or a run begun since.
        assert_eq!(
            gate.by_hand().pass(&login("r2", "wrong")).look(true),
            Look::Go
        );
        let next = gate.together(SystemTime::now());
        assert_eq!(next.pass(&login("r2", "wrong")).look(true), Look::Go);
        // A tab that reconnects by itself is held for longer.
        let tab = gate.by_itself();
        assert_eq!(tab.pass(&login("r2", "wrong")).look(true), refused_by("r1"));
    }

    #[test]
    fn a_password_nobody_answers_for_is_sent_twice_at_most() {
        let run = gate().together(SystemTime::now());
        for host in ["r1", "r2"] {
            let mut pass = run.pass(&login(host, "wrong"));
            assert_eq!(pass.look(true), Look::Go);
            pass.sending();
        }
        let held = run.pass(&login("r3", "wrong")).look(true);
        let Look::Held(why) = held else {
            panic!("{held:?}");
        };
        assert_eq!(
            why.to_string(),
            "r1 and r2 did not say whether the password is right"
        );
    }

    #[test]
    fn a_login_that_lost_its_turn_sends_nothing_more_unasked() {
        let mut gate = gate();
        gate.be_patient_for(Duration::ZERO);
        let run = gate.together(SystemTime::now());
        let mut r1 = run.pass(&login("r1", "wrong"));
        assert_eq!(r1.look(true), Look::Go);
        r1.sending();
        // r1 says nothing for too long: r2 takes over.
        let mut r2 = run.pass(&login("r2", "wrong"));
        assert_eq!(r2.look(true), Look::Go);
        r2.sending();
        let look = r1.look(true);
        assert!(matches!(&look, Look::Held(why) if !why.refused), "{look:?}");
        r2.accepted(LoginMethod::Password);
        assert_eq!(r1.look(true), Look::Go);
    }

    #[test]
    fn a_tab_by_itself_is_held_as_long_by_silence_as_by_a_refusal() {
        let gate = gate();
        for host in ["r1", "r2"] {
            let mut pass = gate.by_itself().pass(&login(host, "wrong"));
            assert_eq!(pass.look(true), Look::Go);
            pass.sending();
        }
        // The devices take longer than one login may.
        for credential in locked(&gate.0.state).credentials.values_mut() {
            for sent in &mut credential.sent {
                let ago = Duration::from_secs(90);
                sent.at = sent.at.checked_sub(ago).unwrap_or(sent.at);
            }
        }
        let look = gate.by_itself().pass(&login("r3", "wrong")).look(true);
        assert!(matches!(look, Look::Held(_)), "{look:?}");
    }

    #[test]
    fn a_run_that_takes_long_still_sends_it_twice_at_most() {
        let gate = gate();
        let mut run = gate.together(SystemTime::now());
        let long_ago = Instant::now().checked_sub(REFUSED_FOR * 3);
        // A computer that was started just now has no such time.
        let Some(since) = long_ago else {
            return;
        };
        run.kind = Kind::Run {
            since,
            anyway: false,
        };
        for host in ["r1", "r2"] {
            let mut pass = run.pass(&login(host, "wrong"));
            assert_eq!(pass.look(true), Look::Go);
            pass.sending();
            // The next one comes to its login long after.
            for credential in locked(&gate.0.state).credentials.values_mut() {
                for sent in &mut credential.sent {
                    sent.at = sent.at.checked_sub(REFUSED_FOR).unwrap_or(sent.at);
                }
            }
        }
        let look = run.pass(&login("r3", "wrong")).look(true);
        assert!(matches!(look, Look::Held(_)), "{look:?}");
    }

    /// A job's run and what cancels it.
    fn job(gate: &LoginGate, anyway: bool) -> (LoginRun, watch::Sender<bool>) {
        let (cancel, cancelled) = watch::channel(false);
        let lock = LockGate::new(watch::channel(0).1, 0);
        (gate.job(anyway, lock).until(cancelled), cancel)
    }

    #[test]
    fn a_cancelled_job_sends_nothing_more() {
        for anyway in [false, true] {
            let gate = gate();
            let (run, cancel) = job(&gate, anyway);
            let mut r1 = run.pass(&login("r1", "wrong"));
            assert_eq!(r1.look(true), Look::Go);
            r1.sending();
            let mut r2 = run.pass(&login("r2", "wrong"));
            cancel.send_replace(true);
            // Its connection is closed before the others'.
            drop(r1);
            assert_eq!(r2.look(true), Look::Cancelled);
            // Another job is none of its business.
            let (next, _cancel) = job(&gate, false);
            assert_eq!(next.pass(&login("r2", "wrong")).look(true), Look::Go);
        }
    }

    /// What the profile `core` came to in `run`.
    fn core_of(run: &LoginRun) -> Option<ProfileOutcome> {
        run.outcomes().remove("core")
    }

    /// The device `host` is sent the password and never answers.
    fn hangs_up(run: &LoginRun, host: &str) {
        let run = run.clone().for_host(host, Some("core"));
        let mut pass = run.pass(&login(host, "wrong"));
        assert_eq!(pass.look(true), Look::Go);
        pass.sending();
    }

    #[test]
    fn a_run_says_so_once_two_devices_did_not_answer_for_a_password() {
        let (run, _cancel) = job(&gate(), false);
        hangs_up(&run, "r1");
        // It may have trouble of its own.
        assert_eq!(core_of(&run), None);
        hangs_up(&run, "r2");
        let outcome = core_of(&run);
        assert!(
            matches!(&outcome, Some(ProfileOutcome::Unanswered { hosts, .. }) if *hosts == ["r1", "r2"]),
            "{outcome:?}"
        );
    }

    #[test]
    fn an_answer_counts_more_than_two_devices_that_gave_none() {
        for refused in [true, false] {
            let (run, _cancel) = job(&gate(), true);
            hangs_up(&run, "r1");
            hangs_up(&run, "r2");
            let r3 = run.clone().for_host("r3", Some("core"));
            let mut r3 = r3.pass(&login("r3", "wrong"));
            assert_eq!(r3.look(true), Look::Go);
            r3.sending();
            if refused {
                r3.refused();
            } else {
                r3.accepted(LoginMethod::Password);
            }
            drop(r3);
            // One more says nothing of the password that was accepted.
            hangs_up(&run, "r4");
            let outcome = core_of(&run);
            let as_answered = match &outcome {
                Some(ProfileOutcome::Refused { host, .. }) => refused && host == "r3",
                Some(ProfileOutcome::Accepted) => !refused,
                _ => false,
            };
            assert!(as_answered, "{outcome:?}");
        }
    }

    #[test]
    fn a_console_whose_prompt_comes_late_took_the_password() {
        let (run, _cancel) = job(&gate(), false);
        let consoles = ["r1", "r2"].map(|host| run.clone().for_host(host, Some("core")));
        // Nobody watches their logins any more, and then the job is at the
        // prompt of one.
        for (host, own) in ["r1", "r2"].iter().zip(&consoles) {
            let mut pass = own.pass(&login(host, RIGHT));
            assert_eq!(pass.look(true), Look::Go);
            pass.sending();
        }
        let r3 = run.clone().for_host("r3", Some("core"));
        let mut third = r3.pass(&login("r3", RIGHT));
        assert!(matches!(third.look(true), Look::Held(_)));
        // One that was sent nothing says nothing.
        r3.let_in();
        assert!(matches!(third.look(true), Look::Held(_)));
        consoles[1].let_in();
        assert_eq!(core_of(&run), Some(ProfileOutcome::Accepted));
        assert_eq!(third.look(true), Look::Go);

        // The job may see it before the watch of the login gives up.
        let (run, _cancel) = job(&gate(), true);
        for host in ["r1", "r2"] {
            let own = run.clone().for_host(host, Some("core"));
            let mut pass = own.pass(&login(host, RIGHT));
            pass.sending();
            own.let_in();
            drop(pass);
        }
        assert_eq!(core_of(&run), Some(ProfileOutcome::Accepted));

        // After a refusal the prompt is of something else.
        let (run, _cancel) = job(&gate(), false);
        let own = run.clone().for_host("r1", Some("core"));
        let mut pass = own.pass(&login("r1", "wrong"));
        assert_eq!(pass.look(true), Look::Go);
        pass.sending();
        pass.refused();
        drop(pass);
        own.let_in();
        let outcome = core_of(&run);
        assert!(
            matches!(outcome, Some(ProfileOutcome::Refused { .. })),
            "{outcome:?}"
        );
    }

    /// The jump host `bastion`, which logs in with the profile `core` too.
    fn bastion(password: &str) -> StoredLogin<'_> {
        StoredLogin {
            jump_host: Some(("bastion", Some("core"))),
            ..login("bastion", password)
        }
    }

    #[test]
    fn a_jump_host_that_accepts_a_password_does_not_hide_what_the_devices_did() {
        for refused in [true, false] {
            for jump_host_first in [true, false] {
                let (run, _cancel) = job(&gate(), true);
                let accepts = || {
                    let mut jump = run.pass(&bastion("wrong"));
                    jump.sending();
                    jump.accepted(LoginMethod::Password);
                };
                if jump_host_first {
                    accepts();
                }
                for host in ["r1", "r2"] {
                    let own = run.clone().for_host(host, Some("core"));
                    let mut pass = own.pass(&login(host, "wrong"));
                    pass.sending();
                    if refused {
                        pass.refused();
                    }
                }
                if !jump_host_first {
                    accepts();
                }
                let outcome = core_of(&run);
                let as_the_devices = match &outcome {
                    Some(ProfileOutcome::Refused { host, .. }) => refused && host == "r1",
                    Some(ProfileOutcome::Unanswered { hosts, .. }) => {
                        !refused && *hosts == ["r1", "r2"]
                    }
                    _ => false,
                };
                assert!(as_the_devices, "{outcome:?}");
            }
        }
    }

    /// Where every host is tried anyway, the jump host's refusal is named, and
    /// the devices that gave no answer hold the schedule as well.
    #[test]
    fn a_jump_host_that_refuses_a_password_does_not_hide_the_silent_devices() {
        for silent in [0, 2] {
            let (run, _cancel) = job(&gate(), true);
            let mut jump = run.pass(&bastion("wrong"));
            jump.sending();
            jump.refused();
            drop(jump);
            for host in &["r1", "r2"][..silent] {
                let own = run.clone().for_host(host, Some("core"));
                own.pass(&login(host, "wrong")).sending();
            }
            let outcome = core_of(&run);
            let Some(ProfileOutcome::Refused {
                host, by_device, ..
            }) = outcome
            else {
                panic!("{outcome:?}");
            };
            assert_eq!(host, "the jump host bastion");
            assert_eq!(by_device, silent > 0);
        }
    }

    #[test]
    fn a_jump_host_that_accepts_a_password_gives_the_devices_no_more_tries() {
        let (run, _cancel) = job(&gate(), false);
        let mut jump = run.pass(&bastion("wrong"));
        assert_eq!(jump.look(true), Look::Go);
        // Two devices time out before it answers.
        jump.sending();
        for host in ["r1", "r2"] {
            run.pass(&login(host, "wrong")).sending();
        }
        jump.accepted(LoginMethod::Password);
        let look = run.pass(&login("r3", "wrong")).look(true);
        assert!(
            matches!(&look, Look::Held(why) if why.hosts == ["r1", "r2"]),
            "{look:?}"
        );
    }

    #[test]
    fn a_device_that_accepts_a_password_counts_more_than_its_jump_hosts() {
        for refused in [true, false] {
            let (run, _cancel) = job(&gate(), true);
            for _ in 0..2 {
                let mut jump = run.pass(&bastion(RIGHT));
                jump.sending();
                if refused {
                    jump.refused();
                }
            }
            assert_ne!(core_of(&run), None);
            let own = run.clone().for_host("r1", Some("core"));
            let mut r1 = own.pass(&login("r1", RIGHT));
            r1.sending();
            r1.accepted(LoginMethod::Password);
            assert_eq!(core_of(&run), Some(ProfileOutcome::Accepted));
        }
    }

    #[test]
    fn a_login_that_a_cancel_or_a_lock_broke_off_says_nothing_of_the_password() {
        for cancelled in [true, false] {
            let gate = gate();
            let (cancel, cancels) = watch::channel(false);
            let (locks, as_of) = watch::channel(0);
            let run = gate.job(true, LockGate::new(as_of, 0)).until(cancels);
            let r2 = run.clone().for_host("r2", Some("core"));
            let mut before = r2.pass(&login("r2", "last month's"));
            before.sending();
            before.accepted(LoginMethod::KeyboardInteractive);
            drop(before);

            hangs_up(&run, "r1");
            let mut pass = r2.pass(&login("r2", "wrong"));
            assert_eq!(pass.look(true), Look::Go);
            pass.sending();
            if cancelled {
                cancel.send_replace(true);
            } else {
                locks.send_replace(1);
            }
            drop(pass);
            assert_eq!(core_of(&run), Some(ProfileOutcome::Accepted));
            assert!(run.unanswered().is_empty());
            // Nor of how the device takes one.
            assert!(run.knows(false, "r2", 22, "admin"));
        }
    }

    #[test]
    fn a_held_run_passes_on_what_held_it() {
        let earlier = HeldLogin {
            profile: "core".into(),
            host: "r1 and r2".into(),
            // The same day by nearly every computer's clock.
            at: "2026-12-24T11:00:00+00:00".into(),
            unanswered: true,
            by_device: true,
        };
        let (run, _cancel) = job(&gate(), false);
        let run = run.holding(vec![earlier.clone()]);
        let r3 = run.clone().for_host("r3", Some("core"));
        let look = r3.pass(&login("r3", "wrong")).look(true);
        let Look::Held(why) = look else {
            panic!("{look:?}");
        };
        assert!(!why.refused);
        let why = why.to_string();
        assert!(
            why.starts_with("r1 and r2 did not say on 2026-12-24")
                && why.contains(
                    "whether the password is right, and the profile core was not changed since"
                ),
            "{why}"
        );
        let outcome = core_of(&run);
        let Some(ProfileOutcome::Unanswered {
            hosts,
            at,
            by_device,
        }) = outcome
        else {
            panic!("{outcome:?}");
        };
        assert!(by_device);
        assert_eq!((listed(&hosts), at), (earlier.host, earlier.at));
    }

    #[test]
    fn a_login_given_up_before_the_password_went_counts_for_nothing() {
        let run = gate().together(SystemTime::now());
        for host in ["r1", "r2", "r3"] {
            let mut pass = run.pass(&login(host, RIGHT));
            assert_eq!(pass.look(true), Look::Go);
        }
        assert_eq!(run.pass(&login("r4", RIGHT)).look(true), Look::Go);
    }

    #[test]
    fn hosts_that_took_the_login_before_go_first_and_one_way() {
        let gate = gate();
        let first = gate.together(SystemTime::now());
        let mut r1 = first.pass(&login("r1", RIGHT));
        assert_eq!(r1.look(true), Look::Go);
        r1.sending();
        r1.accepted(LoginMethod::KeyboardInteractive);
        drop(r1);

        // The password was changed on the devices alone, or here alone.
        let run = gate.together(SystemTime::now());
        let mut stranger = run.pass(&login("r2", "new"));
        let mut r1 = run.pass(&login("r1", "new"));
        assert_eq!(stranger.look(true), Look::Wait("r1".into()));
        assert_eq!(r1.look(true), Look::Go);
        assert!(r1.asks_itself());
        r1.sending();
        r1.refused();
        assert!(!r1.may_try_the_other_way());
        drop(r1);
        assert_eq!(stranger.look(true), refused_by("r1"));
        // It said no: nothing is known of it any more.
        assert!(!run.pass(&login("r1", "new")).asks_itself());
    }

    #[test]
    fn a_login_that_waits_names_a_host_it_waits_for() {
        let gate = gate();
        let first = gate.together(SystemTime::now());
        for host in ["r1", "r2"] {
            let mut pass = first.pass(&login(host, RIGHT));
            assert_eq!(pass.look(true), Look::Go);
            pass.sending();
            pass.accepted(LoginMethod::Password);
        }

        // Both took the login before, and are connecting.
        let run = gate.together(SystemTime::now());
        let r1 = run.pass(&login("r1", "new"));
        let mut r2 = run.pass(&login("r2", "new"));
        let mut r3 = run.pass(&login("r3", "new"));
        assert_eq!(r3.look(true), Look::Wait("r1 or another host".into()));
        drop(r1);
        assert_eq!(r3.look(true), Look::Wait("r2".into()));
        assert_eq!(r2.look(true), Look::Go);
        assert_eq!(r3.look(true), Look::Wait("r2".into()));
        drop(r2);
        assert_eq!(r3.look(true), Look::Go);
    }

    #[test]
    fn a_jump_host_vouches_for_no_device_and_a_refusal_counts_everywhere() {
        let run = gate().together(SystemTime::now());
        let bastion = StoredLogin {
            jump_host: Some(("bastion", None)),
            ..login("bastion", RIGHT)
        };
        let mut jump = run.pass(&bastion);
        assert_eq!(jump.look(true), Look::Go);
        jump.sending();
        jump.accepted(LoginMethod::Password);
        let mut r1 = run.pass(&login("r1", RIGHT));
        let mut r2 = run.pass(&login("r2", RIGHT));
        assert_eq!(r1.look(true), Look::Go);
        assert_eq!(r2.look(true), Look::Wait("r1".into()));

        let run = gate().together(SystemTime::now());
        let mut jump = run.pass(&bastion);
        assert_eq!(jump.look(true), Look::Go);
        jump.sending();
        jump.refused();
        drop(jump);
        assert_eq!(
            run.pass(&login("r1", RIGHT)).look(true),
            refused_by("the jump host bastion")
        );
    }

    #[test]
    fn a_run_says_what_each_profile_came_to() {
        let run = gate().together(SystemTime::now());
        let r1 = run.clone().for_host("r1", Some("core"));
        let r2 = run.clone().for_host("r2", Some("edge"));
        let mut wrong = r1.pass(&login("10.0.0.1", "wrong"));
        assert_eq!(wrong.look(true), Look::Go);
        wrong.sending();
        wrong.refused();
        drop(wrong);
        let mut right = r2.pass(&login("10.0.0.2", RIGHT));
        assert_eq!(right.look(true), Look::Go);
        right.sending();
        right.accepted(LoginMethod::Password);
        let outcomes = run.outcomes();
        assert!(
            matches!(outcomes.get("core"), Some(ProfileOutcome::Refused { host, .. }) if host == "r1")
        );
        assert_eq!(outcomes.get("edge"), Some(&ProfileOutcome::Accepted));
    }
}
