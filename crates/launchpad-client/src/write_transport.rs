use std::{collections::BTreeMap, error::Error, io, sync::Arc};

use common::{
    HashType, PageLimit,
    block::{Block, TransactionReceipt},
    transaction::LeeTransaction,
};
use lee::{Account, AccountId, EncryptedNote, ProgramId, PublicationsPage};
use lee_core::{
    BlockId, Commitment, CommitmentPosition, CommitmentSetDigest, MembershipProof,
    account::{Actor, Nonce},
};
use wallet::{ExecutionFailureKind, FeeStateQuote, WalletCore, WalletSequencerClient};

/// A wallet that identifies errors from the sequencer send call.
pub type PublicWriteWallet<C> = WalletCore<WriteTransport<C>>;

type BeforeSend = dyn Fn(HashType) -> io::Result<()> + Send + Sync;

/// Wrap a sequencer client with this type before opening a wallet for Launchpad writes.
#[derive(Clone)]
pub struct WriteTransport<C> {
    inner: C,
    before_send: Option<Arc<BeforeSend>>,
}

impl<C> WriteTransport<C> {
    pub fn new(inner: C) -> Self {
        Self {
            inner,
            before_send: None,
        }
    }

    /// Run the callback with the signed public transaction hash before sending.
    /// If the callback fails, do not send the transaction.
    pub fn with_before_send(
        mut self,
        callback: impl Fn(HashType) -> io::Result<()> + Send + Sync + 'static,
    ) -> Self {
        self.before_send = Some(Arc::new(callback));
        self
    }
}

#[derive(Debug, thiserror::Error)]
pub enum TransportError<E> {
    #[error(transparent)]
    Read(E),
    #[error("showing the signed transaction hash before send")]
    BeforeSend(#[source] io::Error),
    #[error("sending transaction to sequencer")]
    Send {
        hash: HashType,
        #[source]
        source: E,
    },
}

#[derive(Debug, thiserror::Error)]
#[error("sending transaction to sequencer")]
struct SendAttemptFailed {
    hash: HashType,
    #[source]
    source: Box<dyn Error + Send + Sync>,
}

impl<E> From<TransportError<E>> for ExecutionFailureKind
where
    E: Error + Into<Self> + Send + Sync + 'static,
{
    fn from(error: TransportError<E>) -> Self {
        match error {
            TransportError::Read(source) => source.into(),
            TransportError::BeforeSend(_) => Self::SequencerError(error.into()),
            TransportError::Send { hash, source } => Self::SequencerError(
                SendAttemptFailed {
                    hash,
                    source: Box::new(source),
                }
                .into(),
            ),
        }
    }
}

pub(super) fn attempted_hash(error: &ExecutionFailureKind) -> Option<HashType> {
    let ExecutionFailureKind::SequencerError(source) = error else {
        return None;
    };
    source.downcast_ref::<SendAttemptFailed>().map(|e| e.hash)
}

impl<C: WalletSequencerClient> WalletSequencerClient for WriteTransport<C> {
    type Error = TransportError<C::Error>;

    async fn send_transaction(&self, tx: LeeTransaction) -> Result<HashType, Self::Error> {
        let hash = tx.hash();
        if matches!(tx, LeeTransaction::Public(_))
            && let Some(before_send) = &self.before_send
        {
            before_send(hash).map_err(TransportError::BeforeSend)?;
        }
        self.inner
            .send_transaction(tx)
            .await
            .map_err(|source| TransportError::Send { hash, source })
    }

    async fn get_zone_id(&self) -> Result<[u8; 32], Self::Error> {
        self.inner.get_zone_id().await.map_err(TransportError::Read)
    }

    async fn get_block(&self, id: BlockId) -> Result<Option<Block>, Self::Error> {
        self.inner.get_block(id).await.map_err(TransportError::Read)
    }

    async fn get_block_range(
        &self,
        start: BlockId,
        end: BlockId,
    ) -> Result<Vec<Block>, Self::Error> {
        self.inner
            .get_block_range(start, end)
            .await
            .map_err(TransportError::Read)
    }

    async fn get_last_block_id(&self) -> Result<BlockId, Self::Error> {
        self.inner
            .get_last_block_id()
            .await
            .map_err(TransportError::Read)
    }

    async fn get_account_balance(&self, id: AccountId) -> Result<u128, Self::Error> {
        self.inner
            .get_account_balance(id)
            .await
            .map_err(TransportError::Read)
    }

    async fn get_transaction(
        &self,
        hash: HashType,
    ) -> Result<Option<(LeeTransaction, BlockId)>, Self::Error> {
        self.inner
            .get_transaction(hash)
            .await
            .map_err(TransportError::Read)
    }

    async fn get_transaction_receipt(
        &self,
        hash: HashType,
    ) -> Result<Option<TransactionReceipt>, Self::Error> {
        self.inner
            .get_transaction_receipt(hash)
            .await
            .map_err(TransportError::Read)
    }

    async fn get_accounts_nonces(&self, ids: Vec<AccountId>) -> Result<Vec<Nonce>, Self::Error> {
        self.inner
            .get_accounts_nonces(ids)
            .await
            .map_err(TransportError::Read)
    }

    async fn get_account_view(&self, actor: Actor) -> Result<Option<Account>, Self::Error> {
        self.inner
            .get_account_view(actor)
            .await
            .map_err(TransportError::Read)
    }

    async fn get_proofs_and_root(
        &self,
        commitments: Vec<Commitment>,
        positions: Vec<CommitmentPosition>,
    ) -> Result<
        (
            Vec<Option<MembershipProof>>,
            Vec<Option<MembershipProof>>,
            CommitmentSetDigest,
        ),
        Self::Error,
    > {
        self.inner
            .get_proofs_and_root(commitments, positions)
            .await
            .map_err(TransportError::Read)
    }

    async fn get_fee_state(&self) -> Result<FeeStateQuote, Self::Error> {
        self.inner
            .get_fee_state()
            .await
            .map_err(TransportError::Read)
    }

    async fn get_account(&self, id: AccountId) -> Result<Option<Account>, Self::Error> {
        self.inner
            .get_account(id)
            .await
            .map_err(TransportError::Read)
    }

    async fn get_program_ids(&self) -> Result<BTreeMap<String, ProgramId>, Self::Error> {
        self.inner
            .get_program_ids()
            .await
            .map_err(TransportError::Read)
    }

    async fn get_publications(
        &self,
        from: CommitmentPosition,
        limit: PageLimit,
    ) -> Result<PublicationsPage, Self::Error> {
        self.inner
            .get_publications(from, limit)
            .await
            .map_err(TransportError::Read)
    }

    async fn get_recovery_binding(
        &self,
        id: AccountId,
    ) -> Result<Option<EncryptedNote>, Self::Error> {
        self.inner
            .get_recovery_binding(id)
            .await
            .map_err(TransportError::Read)
    }
}
