use std::{
    fs::{self, DirBuilder, OpenOptions},
    io::{self, Write},
    path::{Path, PathBuf},
};

use borsh::{BorshDeserialize, BorshSerialize};
use common::HashType;
use tempfile::NamedTempFile;

const VERSION: u8 = 1;

#[derive(Debug, thiserror::Error)]
pub enum PrivateAttemptError {
    #[error("could not read or save the private attempt")]
    Storage(#[from] io::Error),
    #[error("a private attempt already exists for this intent")]
    IntentExists,
    #[error("the private attempt belongs to a different zone or wallet")]
    ScopeMismatch,
    #[error("the private attempt cannot be changed")]
    AttemptChanged,
}

/// Outcomes of a wallet call, not execution results.
#[derive(Clone, Copy, PartialEq, Eq)]
pub enum PrivateSubmission {
    UserDeclined,
    OutcomeUnknown,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PrivateAttemptStatus {
    Pending,
    Declined,
    Rejected,
    Confirmed { wallet_synced: bool },
}

#[derive(Clone)]
pub struct PrivateAttemptJournal {
    directory: PathBuf,
    zone: [u8; 32],
    wallet_scope: [u8; 16],
}

pub struct PrivateAttempt {
    journal: PrivateAttemptJournal,
    intent: [u8; 16],
    id: [u8; 16],
}

#[derive(BorshSerialize, BorshDeserialize, Clone, Copy, PartialEq, Eq)]
enum State {
    Pending(Option<[u8; 32]>),
    Declined,
    Rejected([u8; 32]),
    Confirmed { hash: [u8; 32], wallet_synced: bool },
}

#[derive(BorshSerialize, BorshDeserialize)]
struct Record {
    version: u8,
    zone: [u8; 32],
    wallet_scope: [u8; 16],
    intent: [u8; 16],
    attempt: [u8; 16],
    state: State,
}

impl PrivateAttemptJournal {
    /// Use a participant-local directory and a stable, opaque wallet scope.
    pub fn new(directory: impl Into<PathBuf>, zone: [u8; 32], wallet_scope: [u8; 16]) -> Self {
        Self {
            directory: directory.into(),
            zone,
            wallet_scope,
        }
    }

    /// Save an attempt before asking the wallet to approve and submit it.
    /// This boundary does not replace a recorded attempt, even after rejection.
    pub async fn start(
        &self,
        intent: [u8; 16],
        approve_and_submit: impl AsyncFnOnce(PrivateAttempt) -> PrivateSubmission,
    ) -> Result<PrivateAttemptStatus, PrivateAttemptError> {
        let id = rand::random();
        self.locked(|| {
            if self.path(intent).try_exists()? {
                return Err(PrivateAttemptError::IntentExists);
            }
            self.save(&Record {
                version: VERSION,
                zone: self.zone,
                wallet_scope: self.wallet_scope,
                intent,
                attempt: id,
                state: State::Pending(None),
            })
        })?;
        let result = approve_and_submit(PrivateAttempt {
            journal: self.clone(),
            intent,
            id,
        })
        .await;
        if result == PrivateSubmission::OutcomeUnknown {
            return Ok(PrivateAttemptStatus::Pending);
        }
        self.update(intent, id, |state| {
            if *state == State::Pending(None) {
                *state = State::Declined;
            }
            Ok(())
        })
        .map(|record| record.state.status())
    }

    /// Look up the original execution receipt and sync a confirmed trade. Missing receipts
    /// and inconclusive errors must return `None`; neither permits another submission.
    pub async fn reconcile(
        &self,
        intent: [u8; 16],
        lookup: impl AsyncFnOnce(HashType) -> Option<bool>,
        sync: impl AsyncFnOnce(HashType) -> bool,
    ) -> Result<PrivateAttemptStatus, PrivateAttemptError> {
        let mut record = self.locked(|| self.read(intent))?;
        if let State::Pending(Some(hash)) = record.state
            && let Some(success) = lookup(hash.into()).await
        {
            record = self.update(intent, record.attempt, |state| {
                if *state == State::Pending(Some(hash)) {
                    *state = if success {
                        State::Confirmed {
                            hash,
                            wallet_synced: false,
                        }
                    } else {
                        State::Rejected(hash)
                    };
                }
                Ok(())
            })?;
        }
        if let State::Confirmed {
            hash,
            wallet_synced: false,
        } = record.state
            && sync(hash.into()).await
        {
            record = self.update(intent, record.attempt, |state| {
                *state = State::Confirmed {
                    hash,
                    wallet_synced: true,
                };
                Ok(())
            })?;
        }
        Ok(record.state.status())
    }

    fn path(&self, intent: [u8; 16]) -> PathBuf {
        self.directory.join(hex::encode(intent))
    }

    fn locked<T>(
        &self,
        operation: impl FnOnce() -> Result<T, PrivateAttemptError>,
    ) -> Result<T, PrivateAttemptError> {
        let mut builder = DirBuilder::new();
        #[cfg(unix)]
        {
            use std::os::unix::fs::DirBuilderExt;
            builder.mode(0o700);
        }
        match builder.create(&self.directory) {
            Ok(()) => sync_directory(parent(&self.directory))?,
            Err(err) if err.kind() == io::ErrorKind::AlreadyExists => (),
            Err(err) => return Err(err.into()),
        }
        let metadata = fs::symlink_metadata(&self.directory)?;
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            if metadata.permissions().mode() & 0o077 != 0 {
                return Err(io::Error::new(
                    io::ErrorKind::PermissionDenied,
                    "private attempt directory is accessible to other users",
                )
                .into());
            }
        }
        if !metadata.is_dir() {
            return Err(
                io::Error::new(io::ErrorKind::NotADirectory, "private attempt directory").into(),
            );
        }
        let lock = OpenOptions::new()
            .create(true)
            .read(true)
            .write(true)
            .truncate(false)
            .open(self.directory.join(".lock"))?;
        lock.lock()?;
        operation()
    }

    fn read(&self, intent: [u8; 16]) -> Result<Record, PrivateAttemptError> {
        let record = Record::try_from_slice(&fs::read(self.path(intent))?)?;
        if record.version != VERSION || record.intent != intent {
            return Err(
                io::Error::new(io::ErrorKind::InvalidData, "invalid private attempt").into(),
            );
        }
        if record.zone != self.zone || record.wallet_scope != self.wallet_scope {
            return Err(PrivateAttemptError::ScopeMismatch);
        }
        Ok(record)
    }

    fn save(&self, record: &Record) -> Result<(), PrivateAttemptError> {
        let mut file = NamedTempFile::new_in(&self.directory)?;
        file.write_all(&borsh::to_vec(record)?)?;
        file.as_file().sync_all()?;
        file.persist(self.path(record.intent))
            .map_err(|err| err.error)?;
        sync_directory(&self.directory)?;
        Ok(())
    }

    fn update(
        &self,
        intent: [u8; 16],
        id: [u8; 16],
        edit: impl FnOnce(&mut State) -> Result<(), PrivateAttemptError>,
    ) -> Result<Record, PrivateAttemptError> {
        self.locked(|| {
            let mut record = self.read(intent)?;
            if record.attempt != id {
                return Err(PrivateAttemptError::AttemptChanged);
            }
            let before = record.state;
            edit(&mut record.state)?;
            if record.state != before {
                self.save(&record)?;
            }
            Ok(record)
        })
    }
}

impl PrivateAttempt {
    /// The wallet adapter must call this before broadcast and stop if it fails.
    pub fn record_signed_hash(&self, hash: HashType) -> io::Result<()> {
        self.journal
            .update(self.intent, self.id, |state| {
                if *state != State::Pending(None) {
                    return Err(PrivateAttemptError::AttemptChanged);
                }
                *state = State::Pending(Some(hash.into()));
                Ok(())
            })
            .map(|_| ())
            .map_err(io::Error::other)
    }
}

impl State {
    fn status(self) -> PrivateAttemptStatus {
        match self {
            Self::Pending(_) => PrivateAttemptStatus::Pending,
            Self::Declined => PrivateAttemptStatus::Declined,
            Self::Rejected(_) => PrivateAttemptStatus::Rejected,
            Self::Confirmed { wallet_synced, .. } => {
                PrivateAttemptStatus::Confirmed { wallet_synced }
            }
        }
    }
}

fn parent(path: &Path) -> &Path {
    path.parent()
        .filter(|parent| !parent.as_os_str().is_empty())
        .unwrap_or_else(|| Path::new("."))
}

#[cfg(unix)]
fn sync_directory(path: &Path) -> io::Result<()> {
    fs::File::open(path)?.sync_all()
}

#[cfg(not(unix))]
fn sync_directory(_path: &Path) -> io::Result<()> {
    Ok(())
}
