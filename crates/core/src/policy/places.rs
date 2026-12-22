//! Where the policy file is, reading it so that nobody who may only read it
//! can hold it up for the others, and who could have written it.
//!
//! The place is a constant of the core and no environment variable names
//! it: whoever starts the program controls those.

use std::path::{Path, PathBuf};

#[cfg(unix)]
mod unix;
#[cfg(windows)]
mod windows;

#[cfg(unix)]
use unix as system;
#[cfg(windows)]
use windows as system;

/// The policy file's name.
pub const FILE_NAME: &str = "policy.yaml";

/// Where a policy file is, and who may have written it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Place {
    file: PathBuf,
    writers: Writers,
}

/// Who may have written a policy file for it to count without a notice.
/// Everything but [`Writers::default`] is for the tests, which cannot write
/// where an administrator does.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Writers {
    /// Unix: an owner beside root.
    pub owner: Option<u32>,
    /// Unix: the folders above this one are not looked at.
    pub below: Option<PathBuf>,
    /// Windows: whether the person running the program is asked about.
    pub user: AskUser,
    /// Nobody is asked about (the file of a test run).
    pub anyone: bool,
}

/// Whether it is asked if the person running the program could have written
/// the file.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub enum AskUser {
    /// Asked, unless that person is an administrator even without elevation
    /// (a computer with user account control off).
    #[default]
    UnlessAdministrator,
    Always,
    Never,
}

impl Place {
    /// This computer's policy file; the error is why the system does not
    /// say where that is.
    pub fn of_this_computer() -> Result<Self, String> {
        Ok(Self {
            file: system::computers_file()?,
            writers: Writers::default(),
        })
    }

    /// Any file, for the tests.
    #[doc(hidden)]
    pub fn for_tests(file: &Path, writers: Writers) -> Self {
        Self {
            file: file.to_path_buf(),
            writers,
        }
    }

    pub fn file(&self) -> &Path {
        &self.file
    }

    /// Reads the file. Never waits for another program that has it open.
    pub fn read(&self) -> Reading {
        system::read(&self.file, &self.writers)
    }
}

/// What came of reading the policy file.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Reading {
    /// There is none; `folder`: but its folder is there.
    Absent { folder: bool },
    /// What is in it, and who could have written that.
    Read(FileRead),
    /// It cannot be read, and only an administrator, or nobody, can have
    /// caused that: it is too large, or users may not read it.
    Unreadable(String),
    /// It cannot be read just now, and a user can have caused that.
    /// `exists`: the file is there for certain.
    KeptAway { reason: String, exists: bool },
}

/// A policy file as it was read.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct FileRead {
    pub bytes: Vec<u8>,
    /// Those who can change it and should not.
    pub changeable_by: Vec<Account>,
    /// Others who can change it: normal, but worth listing.
    pub others: Vec<Account>,
}

/// Somebody with the right to change the policy file.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub enum Account {
    /// The person running the program.
    ThisUser,
    Everyone,
    /// One of Windows' own groups, by the name everybody knows it by.
    WellKnown(&'static str),
    /// A Windows account or group, by its security identifier.
    Sid(String),
    /// A Unix user or group, by its number.
    User(u32),
    Group(u32),
    /// The system does not say who can change the file.
    Unknown,
}

impl Account {
    /// Who it is, for the user; `name` is what [`Self::look_up`] found.
    pub(super) fn describe(&self, name: Option<&str>) -> String {
        match (self, name) {
            (Self::ThisUser, _) => "the user of this program".into(),
            (Self::Everyone, _) => "everyone".into(),
            (Self::WellKnown(name), _) => format!("everyone in the group \"{name}\""),
            (Self::Sid(_), Some(name)) => name.into(),
            (Self::Sid(sid), None) => sid.clone(),
            (Self::User(_), Some(name)) => format!("the user \"{name}\""),
            (Self::User(id), None) => format!("the user {id}"),
            (Self::Group(_), Some(name)) => format!("anyone in the group \"{name}\""),
            (Self::Group(id), None) => format!("anyone in the group {id}"),
            (Self::Unknown, _) => "somebody (the system does not say who)".into(),
        }
    }

    /// Whether the system can say what it is called.
    pub(super) fn has_a_name(&self) -> bool {
        matches!(self, Self::Sid(_) | Self::User(_) | Self::Group(_))
    }

    /// The account's name. Asks the system, which can take seconds (a
    /// domain controller or a directory that does not answer): only ever
    /// after the policy itself is in force.
    pub(super) fn look_up(&self) -> Option<String> {
        system::name_of(self)
    }
}

/// Which file a user should be told about when the system did not even say
/// where it is.
pub(super) fn usual_file() -> &'static str {
    system::USUAL_FILE
}

/// Who should be the only one to write the file, as a sentence.
pub(super) fn who_may_write() -> &'static str {
    system::WHO_MAY_WRITE
}

/// Adds `account` unless it is there already.
fn add(accounts: &mut Vec<Account>, account: Account) {
    if !accounts.contains(&account) {
        accounts.push(account);
    }
}
