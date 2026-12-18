use borsh::{BorshDeserialize, BorshSerialize};
use common::{HashType, block::OwnHasher};
use curve_core::{
    events::{EventSubjectV1, SaleEventKindV1, SaleEventV1},
    token_custody::{holding_address, token, token_actor},
};
use lee::AccountId;
use lee_core::program::{MessageBody, Publication};
use wallet::PendingMessage;

use crate::{
    PrivateAttempt, PrivateAttemptError as Error, PrivateAttemptJournal,
    PrivateAttemptStatus as Status, PrivateSubmission,
    private_attempt::{Entry, Record, State},
};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PrivateStep {
    Setup,
    Trade,
    Output,
    Change,
}
use PrivateStep::*;

/// Use fresh blinded addresses from `prepare_private_return`, never holding IDs.
#[derive(Clone, Copy, BorshDeserialize, BorshSerialize, PartialEq, Eq)]
pub struct PrivateReturns {
    pub pool: AccountId,
    pub output: AccountId,
    pub change: Option<AccountId>,
}

#[derive(Clone, BorshDeserialize, BorshSerialize, PartialEq, Eq)]
pub(super) struct Collection {
    needs_setup: bool,
    destinations: Option<PrivateReturns>,
    credits: Option<Credits>,
}

#[derive(Clone, Copy, BorshDeserialize, BorshSerialize, PartialEq, Eq)]
struct Credits {
    output: [u8; 32],
    change: Option<[u8; 32]>,
}

fn fingerprint(body: &MessageBody) -> Result<[u8; 32], Error> {
    Ok(OwnHasher::hash(&borsh::to_vec(body)?).0)
}

impl PrivateReturns {
    fn credits(self, event: &SaleEventV1) -> Result<Credits, Error> {
        let SaleEventKindV1::PrivateTrade {
            token_in,
            token_out,
            amount_out,
            change,
            ..
        } = event.kind
        else {
            return Err(Error::InvalidReturns);
        };
        if event.version != SaleEventV1::VERSION
            || event.subject
                != (EventSubjectV1::Pool {
                    pool: self.pool.into_value(),
                })
            || amount_out == 0
            || token_in == token_out
        {
            return Err(Error::InvalidReturns);
        }
        let credit = |to, asset, amount| {
            let definition = AccountId::new(asset);
            let message = token::Internal::IncreaseBalance { definition, amount };
            fingerprint(&MessageBody {
                from: token_actor(holding_address(self.pool, definition)),
                to: token_actor(to),
                message: borsh::to_vec(&message)?,
            })
        };
        Ok(Credits {
            output: credit(self.output, token_out, amount_out)?,
            change: if change == 0 {
                None
            } else {
                Some(credit(
                    self.change.ok_or(Error::InvalidReturns)?,
                    token_in,
                    change,
                )?)
            },
        })
    }
}

pub struct PrivateTradeProgress {
    steps: [Option<Entry>; 4],
    credits: Option<Credits>,
}

impl PrivateTradeProgress {
    fn read(record: &Record) -> Result<Self, Error> {
        let collection = record.collection.as_ref().ok_or(Error::StepUnavailable)?;
        Ok(Self {
            steps: record.steps,
            credits: collection.credits,
        })
    }

    fn latest_attempt(&self) -> Option<[u8; 16]> {
        self.steps.iter().rev().flatten().next().map(|e| e.id)
    }

    pub fn status(&self, step: PrivateStep) -> Option<Status> {
        Some(self.steps[step as usize]?.state.status())
    }

    pub fn hash(&self, step: PrivateStep) -> Option<HashType> {
        match self.steps[step as usize]?.state {
            State::Pending(hash) => hash.map(HashType),
            State::Declined => None,
            State::Rejected(hash) | State::Confirmed { hash, .. } => Some(HashType(hash)),
        }
    }

    fn synced(&self, step: PrivateStep) -> bool {
        self.status(step)
            == Some(Status::Confirmed {
                wallet_synced: true,
            })
    }

    pub fn collected(&self) -> bool {
        self.credits.is_some_and(|credits| {
            matches!(self.status(Output), Some(Status::Confirmed { .. }))
                && (credits.change.is_none()
                    || matches!(self.status(Change), Some(Status::Confirmed { .. })))
        })
    }

    /// Steps still due, including any unresolved submission. Check status before approval.
    pub fn outstanding(&self) -> impl Iterator<Item = PrivateStep> + '_ {
        [Output, Change].into_iter().filter(|&step| {
            self.credits
                .is_some_and(|credits| step == Output || credits.change.is_some())
                && !matches!(self.status(step), Some(Status::Confirmed { .. }))
        })
    }

    pub fn next_claim(&self) -> Option<PrivateStep> {
        let step = self.outstanding().next()?;
        (self.synced(Trade)
            && (step == Output || self.synced(Output))
            && self.status(step) != Some(Status::Pending))
        .then_some(step)
    }
}

/// Session approval is never written to the journal.
pub struct PrivateTradeSession {
    journal: PrivateAttemptJournal,
    intent: [u8; 16],
    next: Option<PrivateStep>,
    previous: Option<[u8; 16]>,
}

impl PrivateAttemptJournal {
    /// Call after approval, before setup or trade submission.
    pub fn begin_trade(
        &self,
        intent: [u8; 16],
        needs_setup: bool,
    ) -> Result<PrivateTradeSession, Error> {
        let mut record = self.new_record(intent);
        record.collection = Some(Collection {
            needs_setup,
            destinations: None,
            credits: None,
        });
        self.create(&record)?;
        Ok(PrivateTradeSession {
            journal: self.clone(),
            intent,
            next: Some(if needs_setup { Setup } else { Trade }),
            previous: None,
        })
    }

    pub fn trade_progress(&self, intent: [u8; 16]) -> Result<PrivateTradeProgress, Error> {
        PrivateTradeProgress::read(&self.snapshot(intent)?)
    }

    /// Use the pool event from the verified receipt of this transaction only.
    pub fn bind_returns(
        &self,
        intent: [u8; 16],
        hash: HashType,
        event: &SaleEventV1,
    ) -> Result<(), Error> {
        self.edit(intent, |record| {
            let progress = PrivateTradeProgress::read(record)?;
            if progress.hash(Trade) != Some(hash)
                || !matches!(progress.status(Trade), Some(Status::Confirmed { .. }))
            {
                return Err(Error::InvalidReturns);
            }
            let collection = record.collection.as_mut().ok_or(Error::InvalidReturns)?;
            let credits = collection
                .destinations
                .ok_or(Error::InvalidReturns)?
                .credits(event)?;
            if collection.credits.is_some_and(|saved| saved != credits) {
                return Err(Error::InvalidReturns);
            }
            collection.credits = Some(credits);
            Ok(())
        })
    }

    pub async fn resume_collection(
        &self,
        intent: [u8; 16],
        approve: impl AsyncFnOnce(PrivateTradeProgress) -> bool,
    ) -> Result<PrivateTradeSession, Error> {
        let progress = self.trade_progress(intent)?;
        let step = progress.next_claim().ok_or(Error::StepUnavailable)?;
        let previous = progress.latest_attempt();
        if !approve(progress).await {
            return Err(Error::NotApproved);
        }
        Ok(PrivateTradeSession {
            journal: self.clone(),
            intent,
            next: Some(step),
            previous,
        })
    }
}

impl PrivateTradeSession {
    pub async fn submit_setup(
        &mut self,
        submit: impl AsyncFnOnce(PrivateAttempt) -> PrivateSubmission,
    ) -> Result<Status, Error> {
        let entry = self.reserve(Setup, None)?;
        self.journal.submit(self.intent, Setup, entry, submit).await
    }

    /// Refresh the quote after setup and retain the participant's approved limits.
    pub async fn submit_trade(
        &mut self,
        destinations: PrivateReturns,
        submit: impl AsyncFnOnce(PrivateAttempt) -> PrivateSubmission,
    ) -> Result<Status, Error> {
        let entry = self.reserve(Trade, Some(destinations))?;
        self.journal.submit(self.intent, Trade, entry, submit).await
    }

    pub async fn submit_claim(
        &mut self,
        pending: Vec<PendingMessage>,
        submit: impl AsyncFnOnce(PrivateAttempt, PendingMessage) -> PrivateSubmission,
    ) -> Result<Status, Error> {
        let progress = self.journal.trade_progress(self.intent)?;
        let step = progress.next_claim().ok_or(Error::StepUnavailable)?;
        let credits = progress.credits.ok_or(Error::InvalidReturns)?;
        let expected = if step == Output {
            credits.output
        } else {
            credits.change.ok_or(Error::InvalidReturns)?
        };
        let mut matches = pending.into_iter().filter(|m| {
            m.recipient.opening.is_some()
                && m.recipient.address() == m.body.to.account_id
                && matches!(&m.publication, Publication::Clear(body) if body == &m.body)
                && fingerprint(&m.body).is_ok_and(|hash| hash == expected)
        });
        let Some(message) = matches.next().filter(|_| matches.next().is_none()) else {
            self.next = None;
            return Err(Error::CreditUnavailable);
        };
        let entry = self.reserve(step, None)?;
        self.journal
            .submit(self.intent, step, entry, async move |attempt| {
                submit(attempt, message).await
            })
            .await
    }

    fn reserve(
        &mut self,
        step: PrivateStep,
        destinations: Option<PrivateReturns>,
    ) -> Result<Entry, Error> {
        if self.next != Some(step) {
            return Err(Error::StepUnavailable);
        }
        let entry = self.journal.edit(self.intent, |record| {
            let progress = PrivateTradeProgress::read(record)?;
            let collection = record.collection.as_mut().ok_or(Error::StepUnavailable)?;
            // A concurrent session may have attempted and failed this claim since approval.
            if progress.latest_attempt() != self.previous {
                return Err(Error::AttemptChanged);
            }
            match step {
                Setup if collection.needs_setup => (),
                Trade if !collection.needs_setup || progress.synced(Setup) => {
                    let returns = destinations.ok_or(Error::InvalidReturns)?;
                    if returns.change == Some(returns.output) {
                        return Err(Error::InvalidReturns);
                    }
                    collection.destinations = Some(returns);
                }
                Output | Change if progress.next_claim() == Some(step) => (),
                _ => return Err(Error::StepUnavailable),
            }
            Ok(record.reserve(step))
        })?;
        self.previous = Some(entry.id);
        self.next = match step {
            Setup => Some(Trade),
            Trade => Some(Output),
            Output => Some(Change),
            Change => None,
        };
        Ok(entry)
    }
}
