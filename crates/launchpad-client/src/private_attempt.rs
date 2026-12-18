use std::{
    fs::{self, DirBuilder, OpenOptions},
    io::{self, Write},
    path::{Path, PathBuf},
};

use borsh::{BorshDeserialize, BorshSerialize};
use common::HashType;
use tempfile::NamedTempFile;

use crate::private_collection::{Collection, PrivateStep};

const VERSION: u8 = 2;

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
    #[error("the private step is not ready or was already attempted")]
    StepUnavailable,
    #[error("the confirmed trade does not match the private returns")]
    InvalidReturns,
    #[error("expected one pending Token credit for this trade")]
    CreditUnavailable,
    #[error("collection was not approved")]
    NotApproved,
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
    step: PrivateStep,
}

#[derive(BorshSerialize, BorshDeserialize, Clone, Copy, PartialEq, Eq)]
pub(super) enum State {
    Pending(Option<[u8; 32]>),
    Declined,
    Rejected([u8; 32]),
    Confirmed { hash: [u8; 32], wallet_synced: bool },
}

#[derive(BorshSerialize, BorshDeserialize, Clone, Copy, PartialEq, Eq)]
pub(super) struct Entry {
    pub id: [u8; 16],
    pub state: State,
}

#[derive(BorshSerialize, BorshDeserialize, PartialEq, Eq, Clone)]
pub(super) struct Record {
    version: u8,
    zone: [u8; 32],
    wallet_scope: [u8; 16],
    intent: [u8; 16],
    pub steps: [Option<Entry>; 4],
    pub collection: Option<Collection>,
}

impl Record {
    pub fn reserve(&mut self, step: PrivateStep) -> Entry {
        let entry = Entry {
            id: rand::random(),
            state: State::Pending(None),
        };
        self.steps[step as usize] = Some(entry);
        entry
    }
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
        let mut record = self.new_record(intent);
        let entry = record.reserve(PrivateStep::Trade);
        self.create(&record)?;
        self.submit(intent, PrivateStep::Trade, entry, approve_and_submit)
            .await
    }

    pub(super) fn new_record(&self, intent: [u8; 16]) -> Record {
        Record {
            version: VERSION,
            zone: self.zone,
            wallet_scope: self.wallet_scope,
            intent,
            steps: [None; 4],
            collection: None,
        }
    }

    pub(super) fn create(&self, record: &Record) -> Result<(), PrivateAttemptError> {
        self.locked(|| {
            if self.path(record.intent).try_exists()? {
                return Err(PrivateAttemptError::IntentExists);
            }
            self.save(record)
        })
    }

    pub(super) async fn submit(
        &self,
        intent: [u8; 16],
        step: PrivateStep,
        entry: Entry,
        submit: impl AsyncFnOnce(PrivateAttempt) -> PrivateSubmission,
    ) -> Result<PrivateAttemptStatus, PrivateAttemptError> {
        let result = submit(PrivateAttempt {
            journal: self.clone(),
            intent,
            id: entry.id,
            step,
        })
        .await;
        if result == PrivateSubmission::OutcomeUnknown {
            return Ok(PrivateAttemptStatus::Pending);
        }
        self.update(intent, step, entry.id, |state| {
            if *state == State::Pending(None) {
                *state = State::Declined;
            }
            Ok(())
        })
        .map(State::status)
    }

    /// Look up the original execution receipt and sync a confirmed trade. Missing receipts
    /// and inconclusive errors must return `None`; neither permits another submission.
    pub async fn reconcile(
        &self,
        intent: [u8; 16],
        lookup: impl AsyncFnOnce(HashType) -> Option<bool>,
        sync: impl AsyncFnOnce(HashType) -> bool,
    ) -> Result<PrivateAttemptStatus, PrivateAttemptError> {
        self.reconcile_step(intent, PrivateStep::Trade, lookup, sync)
            .await
    }

    /// Use the signed hash to verify inclusion. Only a definitive receipt can reject a step.
    pub async fn reconcile_step(
        &self,
        intent: [u8; 16],
        step: PrivateStep,
        lookup: impl AsyncFnOnce(HashType) -> Option<bool>,
        sync: impl AsyncFnOnce(HashType) -> bool,
    ) -> Result<PrivateAttemptStatus, PrivateAttemptError> {
        let Entry { id, mut state } = self.snapshot(intent)?.steps[step as usize]
            .ok_or(PrivateAttemptError::StepUnavailable)?;
        if let State::Pending(Some(hash)) = state
            && let Some(success) = lookup(hash.into()).await
        {
            state = self.update(intent, step, id, |state| {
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
        } = state
            && sync(hash.into()).await
        {
            state = self.update(intent, step, id, |state| {
                *state = State::Confirmed {
                    hash,
                    wallet_synced: true,
                };
                Ok(())
            })?;
        }
        Ok(state.status())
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
        let bytes = fs::read(self.path(intent))?;
        let record = if bytes.first() == Some(&1) {
            // Version 1 stored one standalone attempt.
            let (_, zone, wallet_scope, original, entry): (u8, _, _, _, Entry) =
                borsh::from_slice(&bytes)?;
            let mut old = self.new_record(original);
            old.zone = zone;
            old.wallet_scope = wallet_scope;
            old.steps[PrivateStep::Trade as usize] = Some(entry);
            old
        } else {
            Record::try_from_slice(&bytes)?
        };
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

    pub(super) fn snapshot(&self, intent: [u8; 16]) -> Result<Record, PrivateAttemptError> {
        self.locked(|| self.read(intent))
    }

    pub(super) fn edit<T>(
        &self,
        intent: [u8; 16],
        edit: impl FnOnce(&mut Record) -> Result<T, PrivateAttemptError>,
    ) -> Result<T, PrivateAttemptError> {
        self.locked(|| {
            let mut record = self.read(intent)?;
            let before = record.clone();
            let result = edit(&mut record)?;
            if before != record {
                self.save(&record)?;
            }
            Ok(result)
        })
    }

    fn update(
        &self,
        intent: [u8; 16],
        step: PrivateStep,
        id: [u8; 16],
        edit: impl FnOnce(&mut State) -> Result<(), PrivateAttemptError>,
    ) -> Result<State, PrivateAttemptError> {
        self.edit(intent, |record| {
            let entry = record.steps[step as usize]
                .as_mut()
                .filter(|e| e.id == id)
                .ok_or(PrivateAttemptError::AttemptChanged)?;
            edit(&mut entry.state)?;
            Ok(entry.state)
        })
    }
}

impl PrivateAttempt {
    /// The wallet adapter must call this before broadcast and stop if it fails.
    pub fn record_signed_hash(&self, hash: HashType) -> io::Result<()> {
        self.journal
            .update(self.intent, self.step, self.id, |state| {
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
    pub(super) fn status(self) -> PrivateAttemptStatus {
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
