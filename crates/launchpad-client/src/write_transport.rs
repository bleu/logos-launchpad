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
    #[cfg(feature = "standalone-test")]
    private_lost_reply: bool,
    before_private_send: Option<Arc<BeforeSend>>,
}

impl<C> WriteTransport<C> {
    pub fn new(inner: C) -> Self {
        Self {
            inner,
            before_send: None,
            #[cfg(feature = "standalone-test")]
            private_lost_reply: false,
            before_private_send: None,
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

    /// Record the signed private hash before submission. A callback error blocks the send.
    pub fn with_before_private_send(
        mut self,
        callback: impl Fn(HashType) -> io::Result<()> + Send + Sync + 'static,
    ) -> Self {
        self.before_private_send = Some(Arc::new(callback));
        self
    }

    /// Save the signed private transaction hash before sending, then drop a successful reply.
    /// The callback must reject duplicate attempts. A callback error blocks the send.
    #[cfg(feature = "standalone-test")]
    pub fn with_private_lost_reply(
        mut self,
        callback: impl Fn(HashType) -> io::Result<()> + Send + Sync + 'static,
    ) -> Self {
        self.private_lost_reply = true;
        self.with_before_private_send(callback)
    }

    #[cfg(feature = "standalone-test")]
    pub fn is_private_lost_reply(error: &ExecutionFailureKind) -> bool
    where
        C: WalletSequencerClient,
    {
        let ExecutionFailureKind::SequencerError(source) = error else {
            return false;
        };
        matches!(
            source.downcast_ref::<TransportError<C::Error>>(),
            Some(TransportError::PrivateLostReply)
        )
    }
}

#[derive(Debug, thiserror::Error)]
pub enum TransportError<E> {
    #[error(transparent)]
    Read(E),
    #[error("showing the signed transaction hash before send")]
    BeforeSend(#[source] io::Error),
    #[cfg(feature = "standalone-test")]
    #[error("standalone test lost the private transaction reply")]
    PrivateLostReply,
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
            #[cfg(feature = "standalone-test")]
            TransportError::PrivateLostReply => Self::SequencerError(error.into()),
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
        let private = matches!(tx, LeeTransaction::PrivacyPreserving(_));
        let callback = if private {
            &self.before_private_send
        } else {
            &self.before_send
        };
        if let Some(before_send) = callback {
            before_send(hash).map_err(TransportError::BeforeSend)?;
        }
        let acknowledged = self
            .inner
            .send_transaction(tx)
            .await
            .map_err(|source| TransportError::Send { hash, source })?;
        #[cfg(feature = "standalone-test")]
        if private && self.private_lost_reply {
            return Err(TransportError::PrivateLostReply);
        }
        Ok(acknowledged)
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

#[cfg(all(test, feature = "standalone-test"))]
mod tests {
    use std::sync::Mutex;

    use lee::{
        PrivacyPreservingTransaction,
        privacy_preserving_transaction::{Message, WitnessSet, circuit::Proof},
    };
    use lee_core::{ProvenExecution, program::ValidityWindows};

    use super::*;

    #[allow(dead_code)]
    mod fixture {
        include!("../../../verify/fixtures/launchpad_transport.rs");
    }

    #[tokio::test]
    async fn private_lost_reply_journals_before_forwarding_and_blocks_duplicate() {
        let tx = LeeTransaction::from(PrivacyPreservingTransaction::new(
            Message {
                public_context: Default::default(),
                execution: ProvenExecution {
                    boundary: vec![],
                    async_messages: vec![],
                    recovery_bindings: vec![],
                    public_root: None,
                    private_actions: vec![],
                    validity: ValidityWindows::new_unbounded(),
                    program_image_claims: vec![],
                    proven_fee: None,
                },
                nonces: BTreeMap::new(),
                fee: None,
                admission_evidence: vec![],
            },
            WitnessSet::from_raw_parts(vec![], Proof::from_inner(vec![1])),
        ));
        let hash = tx.hash();
        let mut normal = fixture::FixtureTransport::default();
        normal.acknowledge(hash, None);
        let transport =
            WriteTransport::new(normal.clone()).with_before_private_send(move |saved| {
                assert_eq!(saved, hash);
                assert_eq!(normal.sent_count(), 0);
                Ok(())
            });
        assert_eq!(transport.send_transaction(tx.clone()).await.unwrap(), hash);

        let mut node = fixture::FixtureTransport::default();
        node.acknowledge(hash, None);
        let journal = Arc::new(Mutex::new(None));
        let transport = WriteTransport::new(node.clone()).with_private_lost_reply({
            let journal = journal.clone();
            let node = node.clone();
            move |signed_hash| {
                let mut entry = journal.lock().unwrap();
                if entry.is_some() {
                    return Err(io::Error::other("attempt already saved"));
                }
                assert_eq!(node.sent_count(), 0);
                *entry = Some(signed_hash);
                Ok(())
            }
        });

        let failure =
            ExecutionFailureKind::from(transport.send_transaction(tx.clone()).await.unwrap_err());
        assert!(WriteTransport::<fixture::FixtureTransport>::is_private_lost_reply(&failure));
        assert!(attempted_hash(&failure).is_none());
        assert_eq!(*journal.lock().unwrap(), Some(hash));
        assert_eq!(
            node.get_transaction(hash).await.unwrap(),
            Some((tx.clone(), 1))
        );

        assert!(matches!(
            transport.clone().send_transaction(tx).await,
            Err(TransportError::BeforeSend(_))
        ));
        assert_eq!(node.sent_count(), 1);
    }
}
