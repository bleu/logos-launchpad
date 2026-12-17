use std::{
    env, fs,
    io::{self, Write},
    path::{Path, PathBuf},
    process::{Command, Stdio},
    sync::{
        Arc,
        atomic::{AtomicUsize, Ordering},
    },
    time::Duration,
};

use borsh::{BorshDeserialize, BorshSerialize};
use common::{HashType, transaction::LeeTransaction};
use eyre::{Result, ensure, eyre};
use launchpad_client::{
    PrivateAttemptError, PrivateAttemptJournal, PrivateAttemptStatus, PrivateSubmission,
    WriteTransport,
};
use lee::AccountId;
use sequencer_service_rpc::SequencerClient;
use wallet::{
    AccountIdentity, HOME_DIR_ENV_VAR, WalletCore, WalletSequencerClient, poller::TxPoller,
};

use super::{
    BuySnapshot, Engine, Journey, PrivateBuyPrograms, PrivateHoldings, Profile,
    check_private_returns, prepare_holdings, prepare_private_buy, private_holding, quote_debit,
    redacted_send_error, required, set_public_fee_payer, stage, sync_to_inclusion,
};
use crate::local_wallet_config;

const INTENT: [u8; 16] = *b"curve-lost-reply";
const SCRATCH_ENV: &str = "LAUNCHPAD_LOCAL_PRIVATE_RECOVERY";
const SCRATCH_PREFIX: &str = "private-recovery-";
const RECOVERY_TEST: &str =
    "journeys::sales::private_curve_buy::lost_reply::recover_private_curve_buy_after_restart";
const MARKER: &str = "recovered";

pub(super) async fn check(
    mut journey: Journey,
    profile: &Profile,
    programs: &PrivateBuyPrograms,
    change: u128,
) -> Result<()> {
    stage("lost-reply-setup")?;
    ensure!(
        env::var("RISC0_DEV_MODE").as_deref() == Ok("1"),
        "use RISC0 development mode"
    );
    let home = protected_wallet_home()?;
    let scratch = tempfile::Builder::new()
        .prefix(SCRATCH_PREFIX)
        .rand_bytes(16)
        .tempdir_in(home)?;
    let client = journey.wallet.client_owned();
    let zone = WalletSequencerClient::get_zone_id(&client).await?;
    let journal = open_journal(scratch.path(), zone)?;

    let sale = journey.create_sale(Engine::Curve, 7, None, false).await?;
    let (trader, _) = journey.wallet.create_new_account_public(None);
    let before = BuySnapshot::take(&journey, &sale, trader).await?;
    ensure!(client.get_account_balance(trader).await? == 0);
    let quoted_debit = quote_debit(&journey, &sale, profile).await?;
    let cap = quoted_debit + change;
    let holdings = prepare_holdings(&mut journey, &sale, cap, programs).await?;
    let prepared = prepare_private_buy(
        &journey,
        &sale,
        trader,
        cap,
        change,
        holdings,
        programs,
        super::Returns::Immediate,
    )
    .await?;
    let payer = journey.fixture.payer;
    let recovery = RecoveryInputs {
        launch: sale.token,
        collateral: journey.fixture.collateral,
        launch_return: holdings.launch_return,
        collateral_return: holdings.collateral_return,
        cap,
        change,
        opens_at: *sale.trade_window().start(),
    };
    journey
        .wallet
        .store_persistent_data()
        .map_err(|_| eyre!("could not save the disposable wallet before submission"))?;
    drop(journey);

    stage("lost-reply-send")?;
    let callbacks = Arc::new(AtomicUsize::new(0));
    let mut submission = Err(eyre!("private attempt did not call the wallet"));
    let status = journal
        .start(INTENT, async |attempt| {
            let count = Arc::clone(&callbacks);
            let transport =
                WriteTransport::new(client.clone()).with_private_lost_reply(move |hash| {
                    count.fetch_add(1, Ordering::Relaxed);
                    attempt.record_signed_hash(hash)
                });
            submission = async {
                let mut wallet = WalletCore::from_env_with_client(transport)
                    .map_err(|_| eyre!("could not open the disposable signing wallet"))?;
                set_public_fee_payer(&mut wallet, payer);
                match prepared.send(&wallet, programs).await {
                    Err(error)
                        if WriteTransport::<SequencerClient>::is_private_lost_reply(&error) =>
                    {
                        Ok(())
                    }
                    Err(error) => Err(redacted_send_error(error)),
                    Ok(_) => Err(eyre!("wallet received a reply to the private buy")),
                }
            }
            .await;
            PrivateSubmission::OutcomeUnknown
        })
        .await?;
    submission?;
    ensure!(
        status == PrivateAttemptStatus::Pending,
        "private attempt was not pending after the lost reply"
    );
    ensure!(
        callbacks.load(Ordering::Relaxed) == 1,
        "expected one signed private send"
    );
    drop(journal);

    stage("lost-reply-restart")?;
    run_recovery(scratch.path(), &recovery)?;
    stage("lost-reply-effects")?;
    let journey = Journey::from_env()?;
    ensure!(before.check(&journey, &sale, trader, cap).await? == quoted_debit);
    ensure!(client.get_account_balance(trader).await? == 0);
    Ok(())
}

#[derive(BorshSerialize, BorshDeserialize)]
struct RecoveryInputs {
    launch: AccountId,
    collateral: AccountId,
    launch_return: AccountId,
    collateral_return: AccountId,
    cap: u128,
    change: u128,
    opens_at: u64,
}

fn run_recovery(scratch: &Path, inputs: &RecoveryInputs) -> Result<()> {
    let bytes =
        borsh::to_vec(inputs).map_err(|_| eyre!("could not encode private recovery inputs"))?;
    // Only the recovery test receives private account identifiers, through its stdin pipe.
    let mut child = Command::new(env::current_exe()?)
        .args([RECOVERY_TEST, "--exact", "--ignored", "--test-threads=1"])
        .env(SCRATCH_ENV, scratch)
        .stdin(Stdio::piped())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()
        .map_err(|_| eyre!("could not start the private recovery process"))?;
    let sent = child
        .stdin
        .take()
        .ok_or_else(|| eyre!("missing private recovery input pipe"))
        .and_then(|mut stdin| {
            stdin
                .write_all(&bytes)
                .map_err(|_| eyre!("could not send private recovery inputs"))
        });
    let status = child
        .wait()
        .map_err(|_| eyre!("could not wait for the private recovery process"))?;
    sent?;
    ensure!(status.success(), "private recovery process failed");
    ensure!(
        fs::read(scratch.join(MARKER)).is_ok_and(|value| value == b"confirmed"),
        "private recovery did not report completion"
    );
    Ok(())
}

#[tokio::test]
#[ignore = "run only as the isolated recovery process for the private Curve buy test"]
async fn recover_private_curve_buy_after_restart() -> Result<()> {
    let home = protected_wallet_home()?;
    let scratch = PathBuf::from(required(SCRATCH_ENV)?);
    ensure!(
        scratch.parent() == Some(home.as_path()),
        "invalid private recovery directory"
    );
    let inputs = RecoveryInputs::try_from_reader(&mut io::stdin().lock())
        .map_err(|_| eyre!("could not read private recovery inputs"))?;
    local_wallet_config()?;
    let mut wallet =
        WalletCore::from_env().map_err(|_| eyre!("could not reopen the disposable wallet"))?;
    let holdings = PrivateHoldings {
        launch_return: inputs.launch_return,
        collateral_return: inputs.collateral_return,
    };
    ensure!(private_holding(&wallet, holdings.launch_return, inputs.launch)? == 0);
    ensure!(private_holding(&wallet, holdings.collateral_return, inputs.collateral)? == inputs.cap);

    let client = wallet.client_owned();
    let journal = open_journal(&scratch, WalletSequencerClient::get_zone_id(&client).await?)?;
    let mut called_submit = false;
    let duplicate = journal
        .start(INTENT, async |_| {
            called_submit = true;
            PrivateSubmission::OutcomeUnknown
        })
        .await;
    ensure!(
        !called_submit && matches!(duplicate, Err(PrivateAttemptError::IntentExists)),
        "pending attempt did not block a second submission"
    );

    stage("lost-reply-receipt")?;
    let poller = wallet.poller();
    let status = journal
        .reconcile(
            INTENT,
            async |hash| lookup_original_receipt(&client, &poller, hash, inputs.opens_at).await,
            async |hash| {
                stage("lost-reply-sync").is_ok()
                    && sync_to_inclusion(&mut wallet, hash).await.is_ok()
            },
        )
        .await?;
    ensure!(
        status
            == (PrivateAttemptStatus::Confirmed {
                wallet_synced: true
            }),
        "original private buy was not confirmed and synced"
    );
    stage("lost-reply-returns")?;
    check_private_returns(
        &mut wallet,
        holdings,
        inputs.launch,
        inputs.collateral,
        inputs.change,
    )
    .await?;
    check_return_commitments(&wallet, holdings).await?;
    fs::write(scratch.join(MARKER), b"confirmed")?;
    Ok(())
}

async fn lookup_original_receipt(
    client: &SequencerClient,
    poller: &TxPoller<SequencerClient>,
    hash: HashType,
    opens_at: u64,
) -> Option<bool> {
    let (tx, block_id) = tokio::time::timeout(Duration::from_secs(60), poller.poll_tx(hash))
        .await
        .ok()?
        .ok()?;
    if tx.hash() != hash || !matches!(tx, LeeTransaction::PrivacyPreserving(_)) {
        return None;
    }
    let receipt = client.get_transaction_receipt(hash).await.ok()??;
    let block = client.get_block(block_id).await.ok()??;
    let position = block
        .body
        .transactions
        .iter()
        .position(|tx| tx.hash() == hash)?;
    (block.header.timestamp / 1_000 >= opens_at
        && block.body.receipts.get(position) == Some(&receipt))
    .then_some(receipt.success)
}

async fn check_return_commitments(
    wallet: &WalletCore<SequencerClient>,
    holdings: PrivateHoldings,
) -> Result<()> {
    let mut commitments = Vec::new();
    for account in [holdings.launch_return, holdings.collateral_return] {
        ensure!(
            matches!(
                wallet.resolve_private_account(account),
                Some(AccountIdentity::PrivateOwned(_))
            ),
            "wallet does not own the recovered return"
        );
        commitments.push(
            wallet
                .get_private_account_commitment(account)
                .ok_or_else(|| eyre!("missing private return commitment"))?,
        );
    }
    let (proofs, _, _) = wallet
        .get_proofs_and_root(&commitments, Vec::new())
        .await
        .map_err(|_| eyre!("could not check private return commitments"))?;
    ensure!(
        proofs.len() == commitments.len() && proofs.iter().all(Option::is_some),
        "private returns do not have membership proofs"
    );
    Ok(())
}

fn open_journal(scratch: &Path, zone: [u8; 32]) -> Result<PrivateAttemptJournal> {
    let scope = scratch
        .file_name()
        .and_then(|name| name.to_str())
        .and_then(|name| name.strip_prefix(SCRATCH_PREFIX))
        .and_then(|tag| tag.as_bytes().try_into().ok())
        .ok_or_else(|| eyre!("missing test-local wallet scope"))?;
    Ok(PrivateAttemptJournal::new(
        scratch.join("attempts"),
        zone,
        scope,
    ))
}

#[cfg(unix)]
fn protected_wallet_home() -> Result<PathBuf> {
    use std::os::unix::fs::PermissionsExt;

    let home = PathBuf::from(required(HOME_DIR_ENV_VAR)?);
    let metadata = fs::symlink_metadata(&home)?;
    ensure!(
        metadata.is_dir() && metadata.permissions().mode() & 0o077 == 0,
        "disposable wallet home is not private"
    );
    let storage = fs::symlink_metadata(home.join("storage.json"))?;
    ensure!(
        storage.is_file() && storage.permissions().mode() & 0o077 == 0,
        "disposable wallet storage is not private"
    );
    Ok(home)
}

#[cfg(not(unix))]
fn protected_wallet_home() -> Result<PathBuf> {
    Err(eyre!("private recovery requires Unix wallet permissions"))
}
