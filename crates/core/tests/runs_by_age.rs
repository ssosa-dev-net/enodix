//! Job runs deleted by age (#510): only once the user chose a number of
//! days, never the newest run of a saved job or a schedule, never one that
//! still runs, and never one a schedule's hold on a refused password
//! rests on. The runs are written as the store writes them, with the
//! times of days ago.

use std::collections::{BTreeMap, BTreeSet};
use std::fs;
use std::path::PathBuf;

use chrono::{Duration, Local};
use enodix_core::job::results::by_age::KnownJobs;
use enodix_core::job::results::{RunStore, StoredRun, RUN_FILE};
use enodix_core::job::{JobStep, JobTarget, ProfileLogin, RefusedLogin};
use enodix_core::workspace::Workspace;
use tempfile::TempDir;

const WS: &str = "ws-1";

struct Kept {
    temp: TempDir,
    store: RunStore,
}

fn snippet(name: &str, answers: &[(&str, &str)]) -> JobStep {
    JobStep::Snippet {
        name: name.into(),
        answers: answers
            .iter()
            .map(|(name, value)| (name.to_string(), value.to_string()))
            .collect::<BTreeMap<_, _>>(),
        carry_on: false,
    }
}

fn folder(path: &str) -> JobTarget {
    JobTarget::Folder { path: path.into() }
}

fn accepted(profile: &str) -> ProfileLogin {
    ProfileLogin {
        profile: profile.into(),
        refused: None,
        by_jump_host: false,
    }
}

/// A jump host alone accepted the password of `profile` (#658).
fn accepted_by_a_jump_host(profile: &str) -> ProfileLogin {
    ProfileLogin {
        by_jump_host: true,
        ..accepted(profile)
    }
}

/// A jump host refused the password of `profile`.
fn refused_by_a_jump_host(profile: &str) -> ProfileLogin {
    let mut login = refused(profile);
    login.refused.as_mut().unwrap().by_device = false;
    login
}

fn refused(profile: &str) -> ProfileLogin {
    ProfileLogin {
        profile: profile.into(),
        refused: Some(RefusedLogin {
            host: "r1".into(),
            at: Local::now().to_rfc3339(),
            unanswered: false,
            by_device: true,
        }),
        by_jump_host: false,
    }
}

/// Two devices hung up on the password of `profile` (#622).
fn unanswered(profile: &str) -> ProfileLogin {
    ProfileLogin {
        profile: profile.into(),
        refused: Some(RefusedLogin {
            host: "r1 and r2".into(),
            at: Local::now().to_rfc3339(),
            unanswered: true,
            by_device: true,
        }),
        by_jump_host: false,
    }
}

impl Kept {
    fn new() -> Self {
        let temp = TempDir::new().unwrap();
        let store = RunStore::new(temp.path().join("jobs"));
        Self { temp, store }
    }

    fn folder(&self, workspace: &str, run: &str) -> PathBuf {
        self.store.root().join(workspace).join(run)
    }

    /// Keeps a run of `step` on `Site` in the workspace `workspace` that
    /// ended `days` days ago, changed by `change`; its id.
    fn run_in(
        &self,
        workspace: &str,
        days: i64,
        step: &JobStep,
        change: impl FnOnce(&mut StoredRun),
    ) -> String {
        let made = self
            .store
            .keep_not_run(workspace, &folder("Site"), step, None, "made for a test")
            .unwrap();
        let mut run = self.store.run(workspace, &made).unwrap();
        let at = Local::now() - Duration::days(days);
        run.id = at.format("%Y-%m-%d_%H-%M-%S").to_string();
        run.started = at.to_rfc3339();
        run.ended = Some(at.to_rfc3339());
        run.not_run = None;
        change(&mut run);
        let to = self.folder(workspace, &run.id);
        fs::rename(self.folder(workspace, &made), &to).unwrap();
        fs::create_dir_all(to.join("output")).unwrap();
        fs::write(to.join("output/r1.txt"), "secret output\n").unwrap();
        fs::write(to.join(RUN_FILE), serde_norway::to_string(&run).unwrap()).unwrap();
        run.id
    }

    fn run(&self, days: i64, step: &JobStep) -> String {
        self.run_in(WS, days, step, |_| {})
    }

    /// The runs of `workspace` still there.
    fn left(&self, workspace: &str) -> BTreeSet<String> {
        let list = self.store.list(workspace).unwrap();
        assert!(list.damaged.is_empty(), "{:?}", list.damaged);
        list.runs.into_iter().map(|run| run.id).collect()
    }

    /// The saved jobs of a workspace with the id [`WS`] and this jobs file.
    fn known(&self, jobs: &str) -> Option<KnownJobs> {
        let root = self.temp.path().join("workspace");
        fs::create_dir_all(&root).unwrap();
        fs::write(root.join("_workspace.yaml"), format!("id: {WS}\n")).unwrap();
        fs::write(root.join("_jobs.yaml"), jobs).unwrap();
        let workspace = Workspace::open(&root).unwrap();
        assert_eq!(workspace.id(), Some(WS));
        KnownJobs::of(&workspace)
    }

    /// Deletes with 30 days kept, and checks that the count asked first
    /// was the number deleted.
    fn delete(&self, known: Option<&KnownJobs>) -> usize {
        let counted = self.store.count_older_than(30, known);
        let done = self.store.delete_older_than(30, known);
        assert!(done.failed.is_empty(), "{:?}", done.failed);
        assert_eq!(done.deleted, counted);
        done.deleted
    }
}

fn set(ids: &[&String]) -> BTreeSet<String> {
    ids.iter().map(|id| id.to_string()).collect()
}

#[test]
fn with_30_days_older_runs_go_and_the_newest_of_each_saved_job_stays() {
    let kept = Kept::new();
    let known = kept.known("Versions:\n  snippet: show\n  folder: Site\n");
    let oldest = kept.run(90, &snippet("show", &[]));
    let newest_of_job = kept.run(60, &snippet("show", &[]));
    let by_hand = kept.run(50, &snippet("other", &[]));
    let recent = kept.run(29, &snippet("other", &[]));

    assert_eq!(kept.delete(known.as_ref()), 2);

    assert_eq!(kept.left(WS), set(&[&newest_of_job, &recent]));
    // Gone from the disk, output and all: nothing is left aside.
    for gone in [&oldest, &by_hand] {
        assert!(!kept.folder(WS, gone).exists());
    }
    assert_eq!(fs::read_dir(kept.store.root().join(WS)).unwrap().count(), 2);
    assert_eq!(kept.delete(known.as_ref()), 0);
}

#[test]
fn without_the_setting_nothing_is_deleted() {
    let kept = Kept::new();
    let known = kept.known("{}\n");
    let old = kept.run(4000, &snippet("show", &[]));
    let done = kept.store.delete_older_than(0, known.as_ref());
    assert_eq!(done.deleted, 0);
    assert_eq!(kept.store.count_older_than(0, known.as_ref()), 0);
    assert_eq!(kept.left(WS), set(&[&old]));
}

/// Each schedule keeps its newest run and, when that one did not run at
/// all, the newest that did.
#[test]
fn the_newest_run_of_each_schedule_stays() {
    let kept = Kept::new();
    let known = kept.known("{}\n");
    let step = JobStep::ConfigBackup;
    let scheduled = |days: i64, name: &str, not_run: bool| {
        kept.run_in(WS, days, &step, |run| {
            run.schedule = Some(name.into());
            run.not_run = not_run.then(|| "the vault is locked".to_string());
        })
    };
    scheduled(80, "Nightly", false);
    let ran = scheduled(70, "Nightly", false);
    scheduled(60, "Nightly", true);
    let not_run = scheduled(50, "Nightly", true);
    scheduled(55, "Weekly", false);
    let weekly = scheduled(45, "Weekly", false);
    kept.run(40, &step);

    kept.delete(known.as_ref());
    assert_eq!(kept.left(WS), set(&[&ran, &not_run, &weekly]));
}

/// Two saved jobs of one snippet differ in their answers; a run holds more
/// answers than its job when some were typed. A job whose folder moved has
/// runs only on the old one.
#[test]
fn a_saved_job_is_told_by_its_answers_and_found_after_its_folder_moved() {
    let kept = Kept::new();
    let known = kept.known(
        "One:\n  snippet: port\n  answers:\n    port: '1'\n  folder: Site\n\
         Two:\n  snippet: port\n  answers:\n    port: '2'\n  folder: Site\n\
         Moved:\n  snippet: show\n  folder: New/Site\n",
    );
    let one = kept.run(70, &snippet("port", &[("port", "1"), ("typed", "x")]));
    kept.run(65, &snippet("port", &[("port", "2")]));
    let two = kept.run(60, &snippet("port", &[("port", "2")]));
    kept.run(58, &snippet("show", &[]));
    let moved = kept.run(56, &snippet("show", &[]));

    assert_eq!(kept.delete(known.as_ref()), 2);
    assert_eq!(kept.left(WS), set(&[&one, &two, &moved]));
}

/// A job that asks for its answers fits every run of its snippet; one that
/// holds them is the closer fit, and does not cost the first its own run.
#[test]
fn a_job_that_asks_for_its_answers_keeps_its_own_newest_run() {
    let kept = Kept::new();
    let known = kept.known(
        "Asks:\n  snippet: port\n  folder: Site\n\
         Two:\n  snippet: port\n  answers:\n    port: '2'\n  folder: Site\n",
    );
    kept.run(70, &snippet("port", &[("port", "7")]));
    let asks = kept.run(60, &snippet("port", &[("port", "1")]));
    kept.run(50, &snippet("port", &[("port", "2")]));
    let two = kept.run(40, &snippet("port", &[("port", "2")]));

    assert_eq!(kept.delete(known.as_ref()), 2);
    assert_eq!(kept.left(WS), set(&[&asks, &two]));
}

/// Two saved jobs that send the same to the same hosts are told apart by the
/// name each run has (#602). A run on some of the hosts does not stand in for
/// the newest on all of them.
#[test]
fn a_run_that_names_its_saved_job_counts_for_that_one_alone() {
    let kept = Kept::new();
    let known = kept.known(
        "Quick:\n  snippet: show\n  folder: Site\n\
         Slow:\n  snippet: show\n  folder: Site\n",
    );
    let of = |days: i64, job: &str| {
        kept.run_in(WS, days, &snippet("show", &[]), |run| {
            run.saved_job = Some(job.into());
        })
    };
    of(90, "Quick");
    // Its name's case was changed since.
    let quick = of(80, "quick");
    of(70, "Slow");
    let slow = of(60, "Slow");
    let one_host = kept.run_in(WS, 50, &snippet("show", &[]), |run| {
        run.saved_job = Some("Slow".into());
        run.target = JobTarget::Hosts { ids: Vec::new() };
    });
    // Started from no saved job, it could be of either: it stays as well, and
    // stands in for neither.
    kept.run(45, &snippet("show", &[]));
    let by_hand = kept.run(40, &snippet("show", &[]));

    assert_eq!(kept.delete(known.as_ref()), 3);
    assert_eq!(kept.left(WS), set(&[&quick, &slow, &one_host, &by_hand]));

    // Where the saved jobs are not known, each name counts.
    let elsewhere = |days: i64, job: &str| {
        kept.run_in("ws-2", days, &snippet("show", &[]), |run| {
            run.saved_job = Some(job.into());
        })
    };
    elsewhere(90, "Quick");
    let quick = elsewhere(80, "Quick");
    let slow = elsewhere(70, "Slow");
    assert_eq!(kept.delete(known.as_ref()), 1);
    assert_eq!(kept.left("ws-2"), set(&[&quick, &slow]));
}

/// Runs kept before they named their job, and those of a job renamed since,
/// are matched by what they ran, and never take a run that is another job's.
#[test]
fn a_run_that_names_no_job_there_is_now_is_matched_by_what_it_ran() {
    let kept = Kept::new();
    let known = kept.known(
        "Before:\n  snippet: show\n  folder: Site\n\
         New name:\n  snippet: other\n  folder: Site\n\
         Same as before:\n  snippet: show\n  folder: Site\n",
    );
    let named = |days: i64, step: &str, job: &str, not_run: bool| {
        kept.run_in(WS, days, &snippet(step, &[]), |run| {
            run.saved_job = Some(job.into());
            run.not_run = not_run.then(|| "the vault is locked".to_string());
        })
    };
    kept.run(90, &snippet("show", &[]));
    // The newest that ran: every one since that names the job did not.
    let ran = kept.run(80, &snippet("show", &[]));
    let not_run = named(70, "show", "Before", true);
    let other = named(60, "show", "Same as before", false);
    named(55, "other", "Old name", false);
    let renamed = named(50, "other", "Old name", false);

    assert_eq!(kept.delete(known.as_ref()), 2);
    assert_eq!(kept.left(WS), set(&[&ran, &not_run, &other, &renamed]));
}

/// The first run that names its job is on one host only: the newest on all of
/// them is still the one kept before runs named their job (#602).
#[test]
fn a_run_on_some_hosts_does_not_cost_an_older_one_on_all_of_them() {
    let kept = Kept::new();
    let known = kept.known("Versions:\n  snippet: show\n  folder: Site\n");
    kept.run(95, &snippet("show", &[]));
    let whole = kept.run(90, &snippet("show", &[]));
    let one_host = kept.run_in(WS, 40, &snippet("show", &[]), |run| {
        run.saved_job = Some("Versions".into());
        run.target = JobTarget::Hosts { ids: Vec::new() };
    });
    assert_eq!(kept.delete(known.as_ref()), 1);
    assert_eq!(kept.left(WS), set(&[&whole, &one_host]));
}

/// A job was renamed, and its old name given to one that does something else:
/// the runs under that name are still told apart by what they ran.
#[test]
fn a_renamed_job_keeps_its_newest_run_though_another_has_its_name_now() {
    let kept = Kept::new();
    let known = kept.known(
        "Nightly old:\n  snippet: show\n  folder: Site\n\
         Nightly:\n  snippet: other\n  folder: Site\n",
    );
    let nightly = |days: i64, step: &str| {
        kept.run_in(WS, days, &snippet(step, &[]), |run| {
            run.saved_job = Some("Nightly".into());
        })
    };
    nightly(95, "show");
    let before = nightly(90, "show");
    let now = nightly(40, "other");
    assert_eq!(kept.delete(known.as_ref()), 1);
    assert_eq!(kept.left(WS), set(&[&before, &now]));
}

/// A job took the name of one that was deleted: the old run under that name
/// does not cost it its own newest one, which has the name it had then.
#[test]
fn a_job_that_took_anothers_name_keeps_its_own_newest_run() {
    let kept = Kept::new();
    let known = kept.known("Nightly:\n  snippet: show\n  folder: Site\n");
    let named = |days: i64, job: &str| {
        kept.run_in(WS, days, &snippet("show", &[]), |run| {
            run.saved_job = Some(job.into());
        })
    };
    let deleted_job = named(90, "Nightly");
    named(50, "Nightly v2");
    let own = named(40, "Nightly v2");
    assert_eq!(kept.delete(known.as_ref()), 1);
    assert_eq!(kept.left(WS), set(&[&deleted_job, &own]));
}

/// Other answers were typed once: the newest run with those the job has stays
/// beside that one.
#[test]
fn a_run_with_other_answers_does_not_cost_the_one_with_the_jobs_own() {
    let kept = Kept::new();
    let known = kept.known("Port:\n  snippet: port\n  answers:\n    port: '1'\n  folder: Site\n");
    let with = |days: i64, port: &str| {
        kept.run_in(WS, days, &snippet("port", &[("port", port)]), |run| {
            run.saved_job = Some("Port".into());
        })
    };
    with(95, "1");
    let own = with(90, "1");
    let typed = with(40, "2");
    assert_eq!(kept.delete(known.as_ref()), 1);
    assert_eq!(kept.left(WS), set(&[&own, &typed]));
}

/// Another workspace's runs go too, but which jobs it has saved is not
/// known: the newest run of everything run there stays. The same for a
/// workspace whose jobs file cannot be read (a merge left half done).
#[test]
fn where_the_saved_jobs_are_not_known_the_newest_of_everything_stays() {
    let kept = Kept::new();
    let known = kept.known("{}\n");
    kept.run_in("ws-2", 80, &snippet("show", &[]), |_| {});
    let show = kept.run_in("ws-2", 70, &snippet("show", &[]), |_| {});
    let other = kept.run_in("ws-2", 60, &snippet("other", &[]), |_| {});
    assert_eq!(kept.delete(known.as_ref()), 1);
    assert_eq!(kept.left("ws-2"), set(&[&show, &other]));

    let broken = kept.known("<<<<<<< HEAD\nVersions:\n  snippet: [\n");
    assert!(broken.is_none());
    let one_bad = kept.known("Good:\n  snippet: show\n  folder: a\nBad:\n  snippet: show\n");
    assert!(one_bad.is_none());
}

/// A run still going is never deleted, whichever process records it; one
/// cut short is as old as its start. One that cannot be read stays.
#[test]
fn a_run_still_going_and_a_damaged_one_stay() {
    let kept = Kept::new();
    let known = kept.known("{}\n");
    let step = snippet("show", &[]);
    let going = kept.run_in(WS, 60, &step, |run| run.ended = None);
    let cut_short = kept.run_in(WS, 50, &step, |run| run.ended = None);
    let lock = fs::File::create(kept.folder(WS, &going).join(".running.lock")).unwrap();
    lock.try_lock().unwrap();
    let damaged = kept.folder(WS, "2020-01-01_00-00-00");
    fs::create_dir(&damaged).unwrap();
    fs::write(damaged.join(RUN_FILE), "hosts: [").unwrap();

    assert_eq!(kept.delete(known.as_ref()), 1);
    assert!(kept.folder(WS, &going).exists());
    assert!(!kept.folder(WS, &cut_short).exists());
    assert!(damaged.exists());

    drop(lock);
    assert_eq!(kept.delete(known.as_ref()), 1);
    assert!(!kept.folder(WS, &going).exists());
}

/// What a deletion cut short left behind is finished by the next one, and
/// was no run any more meanwhile.
#[test]
fn a_deletion_cut_short_is_finished_the_next_time() {
    let kept = Kept::new();
    let run = kept.run(60, &snippet("show", &[]));
    let aside = kept.folder(WS, &format!(".deleted-{run}"));
    fs::rename(kept.folder(WS, &run), &aside).unwrap();
    fs::remove_file(aside.join(RUN_FILE)).unwrap();
    assert!(kept.left(WS).is_empty());
    // Even with the setting turned off since.
    kept.store.delete_older_than(0, None);
    assert!(!aside.exists());
}

/// Which profiles a schedule of `step` must not log in with (#488).
fn held(kept: &Kept, step: &JobStep) -> Vec<String> {
    held_where(kept, step, true)
}

/// `of_devices`: the hosts log in with them, and not only their jump hosts.
fn held_where(kept: &Kept, step: &JobStep, of_devices: bool) -> Vec<String> {
    let profiles = ["lab", "core"].map(|name| (name.to_string(), of_devices));
    let profiles = BTreeMap::from(profiles);
    kept.store
        .held_logins(WS, &folder("Site"), step, &profiles, |_| None)
        .into_iter()
        .map(|held| held.profile)
        .collect()
}

/// A schedule held after a refused password adds runs that tried no login.
/// The run that was refused stays, or the schedule would send the password
/// again and lock the account. The same for one that no device answered for.
#[test]
fn deleting_by_age_never_lets_a_held_schedule_log_in_again() {
    for why in [refused, unanswered] {
        let kept = Kept::new();
        let known = kept.known("{}\n");
        let step = JobStep::ConfigBackup;
        let nightly = |days: i64, logins: Vec<ProfileLogin>| {
            kept.run_in(WS, days, &step, |run| {
                run.schedule = Some("Nightly".into());
                run.logins = logins;
            })
        };
        nightly(80, vec![why("lab")]);
        let refusal = nightly(70, vec![why("lab")]);
        nightly(60, vec![]);
        let newest = nightly(50, vec![]);
        assert_eq!(held(&kept, &step), ["lab"]);

        assert_eq!(kept.delete(known.as_ref()), 2);
        assert_eq!(kept.left(WS), set(&[&refusal, &newest]));
        assert_eq!(held(&kept, &step), ["lab"]);
    }
}

/// Versions of the app from before #622 know refusals only: they must hold
/// the schedule too, and what they kept must read as before.
#[test]
fn a_password_nobody_answered_for_is_kept_as_a_refusal_is() {
    let text = |login: &ProfileLogin| serde_norway::to_string(login).unwrap();
    let kept = text(&unanswered("lab"));
    for line in [
        "refused:\n",
        "  host: r1 and r2\n",
        "  at: ",
        "  unanswered: true\n",
    ] {
        assert!(kept.contains(line), "{kept}");
    }

    let refusal = refused("lab");
    let before = text(&refusal);
    assert!(!before.contains("unanswered"), "{before}");
    let read: ProfileLogin = serde_norway::from_str(&before).unwrap();
    assert_eq!(read, refusal);
}

/// The other way round: a schedule whose last run was refused is let go by
/// another job's accepted login. That run stays as long as the refusal
/// does, or the schedule would be held again for no reason.
#[test]
fn deleting_by_age_never_holds_a_schedule_that_was_let_go() {
    let kept = Kept::new();
    let known = kept.known("{}\n");
    let step = JobStep::ConfigBackup;
    let refusal = kept.run_in(WS, 90, &step, |run| {
        run.schedule = Some("Nightly".into());
        run.logins = vec![refused("lab")];
    });
    let other = snippet("other", &[]);
    // It accepted the one login and was refused another, which a later
    // run accepted in its turn.
    let let_go = kept.run_in(WS, 80, &other, |run| {
        run.logins = vec![accepted("lab"), refused("core")];
    });
    let core = kept.run_in(WS, 70, &other, |run| run.logins = vec![accepted("core")]);
    kept.run_in(WS, 60, &other, |run| run.logins = vec![]);
    assert!(held(&kept, &step).is_empty());
    assert!(held(&kept, &other).is_empty());

    assert_eq!(kept.delete(known.as_ref()), 1);
    assert_eq!(kept.left(WS), set(&[&refusal, &let_go, &core]));
    assert!(held(&kept, &step).is_empty());
    assert!(held(&kept, &other).is_empty());
}

/// A jump host may ask another directory than the devices: the password it
/// accepts lets go what a jump host refused, and nothing that rests on a
/// device (#658). Deleting runs by age changes neither.
#[test]
fn a_jump_host_that_accepts_a_password_lets_go_no_schedule_that_devices_hold() {
    let step = JobStep::ConfigBackup;
    let other = snippet("other", &[]);
    for (by_a_device, still_held) in [(true, true), (false, false)] {
        let kept = Kept::new();
        let known = kept.known("{}\n");
        let night = |days: i64, step: &JobStep, logins: Vec<ProfileLogin>| {
            kept.run_in(WS, days, step, |run| run.logins = logins)
        };
        let mut stay = Vec::new();
        if by_a_device {
            stay.push(night(95, &step, vec![refused("lab")]));
        }
        // Let go by the next one, which hides no older hold.
        let by_a_jump_host = night(90, &step, vec![refused_by_a_jump_host("lab")]);
        let accepted_there = night(80, &other, vec![accepted_by_a_jump_host("lab")]);
        night(70, &step, vec![]);
        let holds: &[&str] = if still_held { &["lab"] } else { &[] };
        assert_eq!(held(&kept, &step), holds);

        kept.delete(known.as_ref());
        assert_eq!(held(&kept, &step), holds);
        let left = kept.left(WS);
        for run in &stay {
            assert!(left.contains(run), "{run}: {left:?}");
        }
        // The two go together, or the refusal would hold again.
        assert!(!left.contains(&by_a_jump_host) || left.contains(&accepted_there));

        night(50, &other, vec![accepted("lab")]);
        assert!(held(&kept, &step).is_empty());
    }
}

/// A run kept before #658 does not say who refused the password: its hold
/// ends as it did then.
#[test]
fn a_hold_kept_by_an_older_version_ends_with_any_accepted_login() {
    let kept = Kept::new();
    let step = JobStep::ConfigBackup;
    let old = "profile: lab\nrefused:\n  host: r1\n  at: 2026-12-01T00:00:00+00:00\n";
    let old: ProfileLogin = serde_norway::from_str(old).unwrap();
    kept.run_in(WS, 90, &step, |run| run.logins = vec![old]);
    assert_eq!(held(&kept, &step), ["lab"]);
    kept.run_in(WS, 80, &step, |run| {
        run.logins = vec![accepted_by_a_jump_host("lab")];
    });
    assert!(held(&kept, &step).is_empty());
}

/// A jump host refused the password last, and devices before it: the older run
/// stays too, or a jump host that accepts it later would let the schedule go
/// (#658).
#[test]
fn a_jump_hosts_refusal_hides_no_older_one_by_a_device_from_deleting_by_age() {
    let step = JobStep::ConfigBackup;
    for deleted in [false, true] {
        let kept = Kept::new();
        let known = kept.known("{}\n");
        let night = |days: i64, step: &JobStep, logins: Vec<ProfileLogin>| {
            kept.run_in(WS, days, step, |run| run.logins = logins)
        };
        night(95, &step, vec![refused("lab")]);
        night(90, &step, vec![refused_by_a_jump_host("lab")]);
        night(70, &step, vec![]);
        if deleted {
            kept.delete(known.as_ref());
        }
        night(
            50,
            &snippet("other", &[]),
            vec![accepted_by_a_jump_host("lab")],
        );
        assert_eq!(held(&kept, &step), ["lab"], "deleted: {deleted}");
    }
}

/// The devices log in with another profile by now, and only their jump host
/// with the one that a device refused: no device will ever accept it, so the
/// jump host lets the schedule go (#658).
#[test]
fn a_profile_that_only_jump_hosts_use_is_let_go_by_one() {
    let step = JobStep::ConfigBackup;
    let kept = Kept::new();
    let known = kept.known("{}\n");
    kept.run_in(WS, 90, &step, |run| run.logins = vec![refused("lab")]);
    assert_eq!(held_where(&kept, &step, false), ["lab"]);
    kept.run_in(WS, 80, &step, |run| {
        run.logins = vec![accepted_by_a_jump_host("lab")];
    });
    kept.run_in(WS, 70, &step, |run| run.logins = vec![]);
    for _ in 0..2 {
        assert!(held_where(&kept, &step, false).is_empty());
        assert_eq!(held(&kept, &step), ["lab"]);
        kept.delete(known.as_ref());
    }
}
