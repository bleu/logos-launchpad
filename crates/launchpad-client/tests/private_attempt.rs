use common::HashType;
use launchpad_client::{
    PrivateAttemptError, PrivateAttemptJournal, PrivateAttemptStatus, PrivateSubmission,
};
use tempfile::tempdir;

const INTENT: [u8; 16] = [1; 16];
const ZONE: [u8; 32] = [2; 32];
const WALLET: [u8; 16] = [3; 16];
const HASH: HashType = HashType([4; 32]);

#[tokio::test]
async fn cannot_send_when_the_attempt_cannot_be_saved() {
    let home = tempdir().unwrap();
    let journal = PrivateAttemptJournal::new(home.path().join("missing/attempts"), ZONE, WALLET);

    let result = journal
        .start(INTENT, async |_| panic!("wallet must not be called"))
        .await;
    assert!(matches!(result, Err(PrivateAttemptError::Storage(_))));
}

#[tokio::test]
async fn approval_refusal_stays_declined() {
    let home = tempdir().unwrap();
    let journal = PrivateAttemptJournal::new(home.path().join("attempts"), ZONE, WALLET);

    let result = journal
        .start(INTENT, async |_| PrivateSubmission::UserDeclined)
        .await
        .unwrap();
    assert_eq!(result, PrivateAttemptStatus::Declined);
    let status = journal
        .reconcile(
            INTENT,
            async |_| panic!("a declined attempt has no transaction"),
            async |_| panic!("a declined attempt cannot sync"),
        )
        .await
        .unwrap();
    assert_eq!(status, PrivateAttemptStatus::Declined);
}

#[tokio::test]
async fn lost_reply_recovers_the_original_trade_and_retries_only_sync() {
    let home = tempdir().unwrap();
    let path = home.path().join("attempts");
    let journal = PrivateAttemptJournal::new(&path, ZONE, WALLET);
    let result = journal
        .start(INTENT, async |attempt| {
            attempt.record_signed_hash(HASH).unwrap();
            assert!(attempt.record_signed_hash(HashType([5; 32])).is_err());
            PrivateSubmission::OutcomeUnknown
        })
        .await
        .unwrap();
    assert_eq!(result, PrivateAttemptStatus::Pending);

    let reopened = PrivateAttemptJournal::new(&path, ZONE, WALLET);
    let pending = reopened
        .reconcile(
            INTENT,
            async |hash| {
                assert_eq!(hash, HASH);
                None
            },
            async |_| panic!("no receipt yet"),
        )
        .await
        .unwrap();
    assert_eq!(pending, PrivateAttemptStatus::Pending);
    let replacement = reopened
        .start(INTENT, async |_| panic!("must not replace a pending trade"))
        .await;
    assert!(matches!(
        replacement,
        Err(PrivateAttemptError::IntentExists)
    ));

    let executed = reopened
        .reconcile(INTENT, async |_| Some(true), async |_| false)
        .await
        .unwrap();
    assert_eq!(
        executed,
        PrivateAttemptStatus::Confirmed {
            wallet_synced: false
        }
    );
    let synced = PrivateAttemptJournal::new(&path, ZONE, WALLET)
        .reconcile(
            INTENT,
            async |_| panic!("a failed sync did not undo the receipt"),
            async |hash| hash == HASH,
        )
        .await
        .unwrap();
    assert_eq!(
        synced,
        PrivateAttemptStatus::Confirmed {
            wallet_synced: true
        }
    );
}

#[tokio::test]
async fn crash_before_the_hash_is_known_still_blocks_a_replacement() {
    let home = tempdir().unwrap();
    let path = home.path().join("attempts");
    PrivateAttemptJournal::new(&path, ZONE, WALLET)
        .start(INTENT, async |_| PrivateSubmission::OutcomeUnknown)
        .await
        .unwrap();
    let journal = PrivateAttemptJournal::new(&path, ZONE, WALLET);
    assert_eq!(
        journal
            .reconcile(
                INTENT,
                async |_| panic!("no hash to look up"),
                async |_| panic!("no receipt yet"),
            )
            .await
            .unwrap(),
        PrivateAttemptStatus::Pending
    );
    assert!(matches!(
        journal
            .start(INTENT, async |_| panic!("must not submit a replacement"))
            .await,
        Err(PrivateAttemptError::IntentExists)
    ));
}

#[tokio::test]
async fn storage_loss_after_broadcast_does_not_report_a_failed_submission() {
    let home = tempdir().unwrap();
    let path = home.path().join("attempts");
    let journal = PrivateAttemptJournal::new(&path, ZONE, WALLET);

    let result = journal
        .start(INTENT, async |attempt| {
            attempt.record_signed_hash(HASH).unwrap();
            std::fs::rename(&path, home.path().join("unavailable")).unwrap();
            PrivateSubmission::OutcomeUnknown
        })
        .await;
    assert_eq!(result.unwrap(), PrivateAttemptStatus::Pending);
}

#[tokio::test]
async fn recovery_requires_the_original_zone_and_wallet() {
    let home = tempdir().unwrap();
    let path = home.path().join("attempts");
    PrivateAttemptJournal::new(&path, ZONE, WALLET)
        .start(INTENT, async |_| PrivateSubmission::OutcomeUnknown)
        .await
        .unwrap();
    for (zone, wallet) in [([9; 32], WALLET), (ZONE, [9; 16])] {
        let result = PrivateAttemptJournal::new(&path, zone, wallet)
            .reconcile(
                INTENT,
                async |_| panic!("must check journal binding first"),
                async |_| panic!("must check journal binding first"),
            )
            .await;
        assert!(matches!(result, Err(PrivateAttemptError::ScopeMismatch)));
    }
}
