use common::HashType;
use curve_core::{
    events::{EventSubjectV1, PricingEngineV1, SaleEventKindV1, SaleEventV1, TradeFormV1},
    token_custody::{holding_address, token, token_actor},
};
use launchpad_client::{
    PrivateAttempt, PrivateAttemptError as Error, PrivateAttemptJournal as Journal,
    PrivateAttemptStatus as Status, PrivateReturns,
    PrivateStep::{self, *},
    PrivateSubmission, PrivateTradeSession,
};
use lee::AccountId;
use lee_core::{
    Nullifier, NullifierPublicKey, PrivateAccountKind, Recipient,
    encryption::ViewingPublicKey,
    program::{MessageBody, Publication},
};
use tempfile::{TempDir, tempdir};
use wallet::PendingMessage;

const ID: [u8; 16] = [1; 16];
const POOL: AccountId = AccountId::new([5; 32]);
const LAUNCH: AccountId = AccountId::new([6; 32]);
const COLLATERAL: AccountId = AccountId::new([7; 32]);
const TRADE: HashType = HashType([8; 32]);
const CLAIM: HashType = HashType([9; 32]);

fn open(home: &TempDir) -> Journal {
    Journal::new(home.path().join("attempts"), [2; 32], [3; 16])
}

fn recipient(opening: u8) -> Recipient {
    Recipient {
        npk: NullifierPublicKey([24; 32]),
        vpk: ViewingPublicKey::from_seed(&[25; 32], &[26; 32]),
        kind: PrivateAccountKind::Regular,
        opening: Some([opening; 32]),
    }
}

fn destinations() -> PrivateReturns {
    PrivateReturns {
        pool: POOL,
        output: recipient(11).address(),
        change: Some(recipient(12).address()),
    }
}

fn pending(opening: u8, definition: AccountId, amount: u128) -> PendingMessage {
    let recipient = recipient(opening);
    let body = MessageBody {
        from: token_actor(holding_address(POOL, definition)),
        to: token_actor(recipient.address()),
        message: borsh::to_vec(&token::Internal::IncreaseBalance { definition, amount }).unwrap(),
    };
    PendingMessage {
        position: 1,
        publication: Publication::Clear(body.clone()),
        body,
        recipient,
        rho: None,
        receipt: Nullifier::from_byte_array([27; 32]),
    }
}

fn event(change: u128) -> SaleEventV1 {
    SaleEventV1::new(
        [0; 32],
        PricingEngineV1::Curve,
        EventSubjectV1::Pool {
            pool: POOL.into_value(),
        },
        SaleEventKindV1::PrivateTrade {
            form: TradeFormV1::ExactOutput,
            token_in: COLLATERAL.into_value(),
            token_out: LAUNCH.into_value(),
            amount_in: 9,
            pricing_input: 9,
            gross_output: 98,
            amount_out: 98,
            fee_definition: COLLATERAL.into_value(),
            fee_amount: 0,
            fee_bps: 0,
            creator_fee: 0,
            creator_fee_bps: 0,
            pricing_time: None,
            payment: 9 + change,
            change,
        },
    )
}

fn send(attempt: PrivateAttempt, hash: HashType) -> PrivateSubmission {
    attempt.record_signed_hash(hash).unwrap();
    PrivateSubmission::OutcomeUnknown
}

async fn confirm(journal: &Journal, step: PrivateStep) {
    let status = journal
        .reconcile_step(ID, step, async |_| Some(true), async |_| true)
        .await
        .unwrap();
    assert_eq!(
        status,
        Status::Confirmed {
            wallet_synced: true
        }
    );
}

async fn buy(journal: &Journal, change: u128) -> PrivateTradeSession {
    let mut session = journal.begin_trade(ID, false).unwrap();
    session
        .submit_trade(destinations(), async |attempt| send(attempt, TRADE))
        .await
        .unwrap();
    assert!(journal.bind_returns(ID, TRADE, &event(change)).is_err());
    confirm(journal, Trade).await;
    assert!(journal.bind_returns(ID, CLAIM, &event(change)).is_err());
    journal.bind_returns(ID, TRADE, &event(change)).unwrap();
    assert!(journal.bind_returns(ID, TRADE, &event(change + 1)).is_err());
    session
}

#[tokio::test]
async fn setup_must_sync_and_a_hashless_trade_stays_unknown() {
    let home = tempdir().unwrap();
    let journal = open(&home);
    let mut session = journal.begin_trade(ID, true).unwrap();
    session
        .submit_setup(async |attempt| send(attempt, CLAIM))
        .await
        .unwrap();
    journal
        .reconcile_step(ID, Setup, async |_| Some(true), async |_| false)
        .await
        .unwrap();
    assert!(
        session
            .submit_trade(destinations(), async |_| panic!())
            .await
            .is_err()
    );
    confirm(&journal, Setup).await;
    session
        .submit_trade(destinations(), async |_| PrivateSubmission::OutcomeUnknown)
        .await
        .unwrap();
    assert!(
        session
            .submit_trade(destinations(), async |_| panic!())
            .await
            .is_err()
    );
    let reopened = open(&home);
    assert!(reopened.begin_trade(ID, false).is_err());
    assert_eq!(
        reopened.trade_progress(ID).unwrap().status(Trade),
        Some(Status::Pending)
    );
    assert!(
        reopened
            .resume_collection(ID, async |_| panic!())
            .await
            .is_err()
    );
}

#[tokio::test]
async fn lost_output_reply_blocks_change_until_reconciled_after_restart() {
    let home = tempdir().unwrap();
    let journal = open(&home);
    let mut session = buy(&journal, 1).await;
    let messages = vec![
        pending(12, COLLATERAL, 1),
        pending(13, LAUNCH, 98),
        pending(11, LAUNCH, 97),
        pending(11, LAUNCH, 98),
    ];
    session
        .submit_claim(messages, async |attempt, message| {
            assert_eq!(message.body.to.account_id, destinations().output);
            assert_eq!(
                journal.trade_progress(ID).unwrap().status(Output),
                Some(Status::Pending)
            );
            send(attempt, CLAIM)
        })
        .await
        .unwrap();
    let reopened = open(&home);
    assert_eq!(
        reopened
            .reconcile_step(
                ID,
                Output,
                async |hash| {
                    assert_eq!(hash, CLAIM);
                    None
                },
                async |_| panic!()
            )
            .await
            .unwrap(),
        Status::Pending
    );
    assert!(
        reopened
            .resume_collection(ID, async |_| panic!())
            .await
            .is_err()
    );
    confirm(&reopened, Output).await;
    let mut recovery = reopened
        .resume_collection(ID, async |progress| {
            assert_eq!(progress.outstanding().collect::<Vec<_>>(), [Change]);
            true
        })
        .await
        .unwrap();
    recovery
        .submit_claim(vec![pending(12, COLLATERAL, 1)], async |attempt, _| {
            send(attempt, HashType([10; 32]))
        })
        .await
        .unwrap();
    confirm(&reopened, Change).await;
    assert!(open(&home).trade_progress(ID).unwrap().collected());
    assert!(
        open(&home)
            .resume_collection(ID, async |_| panic!())
            .await
            .is_err()
    );
    let bytes = std::fs::read(home.path().join("attempts").join(hex::encode(ID))).unwrap();
    for private in [
        recipient(11).account_id().into_value(),
        [11; 32],
        [12; 32],
        [24; 32],
        [27; 32],
    ] {
        assert!(!bytes.windows(32).any(|part| part == private));
    }
}

#[tokio::test]
async fn rejected_claim_requires_new_approval_and_zero_change_needs_no_transaction() {
    let home = tempdir().unwrap();
    let journal = open(&home);
    let mut session = buy(&journal, 0).await;
    let messages = || vec![pending(11, LAUNCH, 98)];
    session
        .submit_claim(messages(), async |attempt, _| send(attempt, CLAIM))
        .await
        .unwrap();
    journal
        .reconcile_step(ID, Output, async |_| Some(false), async |_| panic!())
        .await
        .unwrap();
    assert!(
        session
            .submit_claim(messages(), async |_, _| panic!())
            .await
            .is_err()
    );
    assert!(matches!(
        journal.resume_collection(ID, async |_| false).await,
        Err(Error::NotApproved)
    ));
    let mut stale = journal.resume_collection(ID, async |_| true).await.unwrap();
    let mut retry = journal.resume_collection(ID, async |_| true).await.unwrap();
    retry
        .submit_claim(messages(), async |_, _| PrivateSubmission::UserDeclined)
        .await
        .unwrap();
    assert!(matches!(
        stale.submit_claim(messages(), async |_, _| panic!()).await,
        Err(Error::AttemptChanged)
    ));
    let mut retry = journal.resume_collection(ID, async |_| true).await.unwrap();
    retry
        .submit_claim(messages(), async |attempt, _| {
            send(attempt, HashType([10; 32]))
        })
        .await
        .unwrap();
    confirm(&journal, Output).await;
    assert!(journal.trade_progress(ID).unwrap().collected());
    assert!(
        retry
            .submit_claim(messages(), async |_, _| panic!())
            .await
            .is_err()
    );
}

#[tokio::test]
async fn confirmed_trade_without_execution_amounts_stays_pending_after_restart() {
    let home = tempdir().unwrap();
    let journal = open(&home);
    let mut session = journal.begin_trade(ID, false).unwrap();
    session
        .submit_trade(destinations(), async |attempt| send(attempt, TRADE))
        .await
        .unwrap();
    confirm(&journal, Trade).await;
    assert!(matches!(
        session
            .submit_claim(vec![pending(11, LAUNCH, 98)], async |_, _| panic!())
            .await,
        Err(Error::StepUnavailable)
    ));

    let restarted = open(&home);
    let progress = restarted.trade_progress(ID).unwrap();
    assert_eq!(progress.hash(Trade), Some(TRADE));
    assert!(!progress.collected());
    assert_eq!(progress.next_claim(), None);
    assert!(restarted.begin_trade(ID, false).is_err());
    assert!(matches!(
        restarted.resume_collection(ID, async |_| panic!()).await,
        Err(Error::StepUnavailable)
    ));
}

#[tokio::test]
async fn missing_or_ambiguous_credit_stops_automatic_collection() {
    let home = tempdir().unwrap();
    let journal = open(&home);
    let mut session = buy(&journal, 1).await;
    assert!(matches!(
        session
            .submit_claim(vec![pending(13, LAUNCH, 98)], async |_, _| panic!())
            .await,
        Err(Error::CreditUnavailable)
    ));
    assert!(
        session
            .submit_claim(vec![pending(11, LAUNCH, 98)], async |_, _| panic!())
            .await
            .is_err()
    );
    let mut retry = journal.resume_collection(ID, async |_| true).await.unwrap();
    assert!(matches!(
        retry
            .submit_claim(
                vec![pending(11, LAUNCH, 98), pending(11, LAUNCH, 98)],
                async |_, _| panic!()
            )
            .await,
        Err(Error::CreditUnavailable)
    ));
}
