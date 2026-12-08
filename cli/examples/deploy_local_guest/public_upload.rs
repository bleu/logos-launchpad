use std::{
    fs::{self, File, OpenOptions},
    io::{self, Write},
    path::{Path, PathBuf},
    sync::{Arc, Mutex},
    time::Duration,
};

use common::{HashType, block::TransactionReceipt, transaction::LeeTransaction};
use eyre::{Result, WrapErr, ensure, eyre};
use launchpad_client::WriteTransport;
use lee::{Account, AccountId, Actor, ProgramId};
use lee_core::program::{PROGRAM_LOADER_ACCOUNT_ID, ProgramHeader};
use program_loader_core::{
    LoaderEntry, MAX_SEGMENT_DATA_LEN, Message, ProgramSegment, build_segments,
};
use risc0_binfmt::ProgramBinary;
use sequencer_service_rpc::{ClientError, RpcClient, SequencerClient};
use tokio::time::{Instant, sleep, timeout_at};
use wallet::{config::WalletConfig, program_facades::program_loader::ProgramLoader};

use super::{
    Args, DeploymentStatus, ExpectedHeader, open_public_wallet, preflight_header, print_deployment,
};

#[path = "public_upload/journal.rs"]
mod journal;

const CONFIRM_TIMEOUT: Duration = Duration::from_secs(300);
const POLL_INTERVAL: Duration = Duration::from_secs(2);

fn loader_actor(account: AccountId) -> Actor {
    Actor::new(account, PROGRAM_LOADER_ACCOUNT_ID)
}

fn loader_entry(account: &Account) -> Option<LoaderEntry> {
    LoaderEntry::from_bytes(account.data.actor_state(PROGRAM_LOADER_ACCOUNT_ID).as_ref())
}

fn verified_segment_call(
    hash: HashType,
    tx: &LeeTransaction,
    receipt: Option<TransactionReceipt>,
    payer: AccountId,
) -> Result<(AccountId, ProgramSegment)> {
    ensure!(tx.hash() == hash, "recovery transaction hash mismatch");
    require_success(receipt.ok_or_else(|| eyre!("missing recovery receipt for {hash}"))?)?;
    let LeeTransaction::Public(public) = tx else {
        return Err(eyre!("recovery transaction must be public"));
    };
    ensure!(
        public.message().fee.as_ref().map(|fee| fee.payer) == Some(payer),
        "recovery transaction fee payer mismatch"
    );
    let (actor, bytes) = tx.public_call().expect("public transaction");
    let target = actor.account_id;
    ensure!(
        actor == loader_actor(target),
        "invalid loader target in recovery transaction"
    );
    let Message::WriteSegment {
        bytecode,
        next_segment,
    } = borsh::from_slice(bytes).wrap_err("decode recovery loader message")?
    else {
        return Err(eyre!("recovery transaction must write a segment"));
    };
    Ok((
        target,
        ProgramSegment {
            bytecode,
            next_segment,
        },
    ))
}

fn verified_tail_target(
    hash: HashType,
    tx: &LeeTransaction,
    receipt: Option<TransactionReceipt>,
    payer: AccountId,
    header: AccountId,
    tail_bytes: &[u8],
) -> Result<AccountId> {
    let (target, segment) = verified_segment_call(hash, tx, receipt, payer)?;
    ensure!(
        target != payer && target != header && target != AccountId::new([0; 32]),
        "invalid loader target in recovery transaction"
    );
    ensure!(
        segment.bytecode == tail_bytes && segment.next_segment.is_none(),
        "recovery transaction must write the exact terminal segment"
    );
    Ok(target)
}

async fn verify_tail(
    client: &SequencerClient,
    hash: HashType,
    payer: AccountId,
    header: AccountId,
    user_elf: &[u8],
) -> Result<AccountId> {
    let tail_bytes = user_elf
        .chunks(MAX_SEGMENT_DATA_LEN)
        .last()
        .ok_or_else(|| eyre!("guest has no segments"))?;
    let (tx, _) = client
        .get_transaction(hash)
        .await
        .wrap_err("read recovery transaction")?
        .ok_or_else(|| eyre!("missing recovery transaction {hash}"))?;
    let receipt = client
        .get_transaction_receipt(hash)
        .await
        .wrap_err("read recovery receipt")?;
    let account = verified_tail_target(hash, &tx, receipt, payer, header, tail_bytes)?;
    let view = client
        .get_account_view(loader_actor(account))
        .await
        .wrap_err("read live recovery segment")?;
    verify_live_tail(account, view.as_ref(), tail_bytes)?;
    Ok(account)
}

fn verify_live_tail(account: AccountId, view: Option<&Account>, tail_bytes: &[u8]) -> Result<()> {
    let expected = LoaderEntry::Segment(ProgramSegment {
        bytecode: tail_bytes.to_vec(),
        next_segment: None,
    });
    ensure!(
        view.and_then(loader_entry).as_ref() == Some(&expected),
        "live segment {account} does not match the exact terminal segment"
    );
    Ok(())
}

struct Step {
    name: String,
    account: AccountId,
    expected: LoaderEntry,
}

fn upload_steps(
    user_elf: &[u8],
    segment_accounts: &[AccountId],
    reused_tail: Option<AccountId>,
    header: AccountId,
    image_id: ProgramId,
) -> Result<Vec<Step>> {
    let segments = build_segments(user_elf, segment_accounts)?;
    let first = *segment_accounts
        .first()
        .ok_or_else(|| eyre!("guest has no segments"))?;
    ensure!(
        reused_tail.is_none() || segment_accounts.last() == reused_tail.as_ref(),
        "verified tail must be last in the upload plan"
    );
    let mut steps: Vec<_> = segments
        .into_iter()
        .enumerate()
        .rev()
        .skip(usize::from(reused_tail.is_some()))
        .map(|(index, segment)| Step {
            name: format!("segment-{index}"),
            account: segment_accounts[index],
            expected: LoaderEntry::Segment(segment),
        })
        .collect();
    steps.push(Step {
        name: "header".into(),
        account: header,
        expected: LoaderEntry::Header(ProgramHeader {
            image_id,
            program_first_segment: first,
            immutable: true,
        }),
    });
    Ok(steps)
}

fn require_success(receipt: TransactionReceipt) -> Result<()> {
    ensure!(
        receipt.success,
        "transaction reverted; a fee may have been charged"
    );
    Ok(())
}

async fn wait_for<T>(
    deadline: Instant,
    evidence: &str,
    mut read: impl AsyncFnMut() -> Result<Option<T>, ClientError>,
) -> Result<T> {
    timeout_at(deadline, async {
        loop {
            match read().await {
                Ok(Some(value)) => return Ok(value),
                Ok(None) | Err(ClientError::RequestTimeout) => sleep(POLL_INTERVAL).await,
                Err(error) => return Err(error).wrap_err_with(|| format!("read {evidence}")),
            }
        }
    })
    .await
    .wrap_err_with(|| format!("timed out waiting for {evidence}"))?
}

async fn upload(
    steps: &[Step],
    mut send: impl AsyncFnMut(&Step) -> Result<HashType>,
    mut receipt: impl AsyncFnMut(HashType) -> Result<Option<TransactionReceipt>, ClientError>,
    mut read_account: impl AsyncFnMut(Actor) -> Result<Option<Account>, ClientError>,
) -> Result<()> {
    for step in steps {
        let label = format!("{} at {}", step.name, step.account);
        let hash = send(step)
            .await
            .wrap_err_with(|| format!("submit {label}; stop without retry"))?;
        let deadline = Instant::now() + CONFIRM_TIMEOUT;
        async {
            require_success(wait_for(deadline, "receipt", async || receipt(hash).await).await?)?;
            let view = wait_for(deadline, "loader account state", async || {
                read_account(loader_actor(step.account)).await
            })
            .await?;
            ensure!(
                loader_entry(&view).as_ref() == Some(&step.expected),
                "live loader state conflicts with the upload plan"
            );
            Ok(())
        }
        .await
        .wrap_err_with(|| format!("confirm {label}, transaction {hash}; stop without retry"))?;
    }
    Ok(())
}

fn write_record(dir: &Path, name: &str, bytes: &[u8]) -> io::Result<()> {
    let mut file = OpenOptions::new()
        .write(true)
        .create_new(true)
        .open(dir.join(name))?;
    file.write_all(bytes)?;
    file.sync_all()?;
    File::open(dir)?.sync_all()
}

fn check_marker(marker: &Path, header: AccountId, zone: [u8; 32]) -> Result<()> {
    ensure!(
        marker.ends_with(Path::new(&hex::encode(zone)).join(header.to_string()))
            && fs::symlink_metadata(marker)?.is_dir()
            && fs::symlink_metadata(marker.join("bundle"))?.is_file(),
        "attempt directory must match the checked zone and header and name a prepared bundle"
    );
    Ok(())
}

fn journal_path(
    marker: &Path,
    header: AccountId,
    zone: [u8; 32],
    recovery: bool,
) -> Result<PathBuf> {
    check_marker(marker, header, zone)?;
    let upload = marker.join("upload");
    let resume = marker.join("recovery");
    ensure!(
        !upload.try_exists()? && !resume.try_exists()?,
        "reconcile the attempt at {} before any more writes",
        marker.display()
    );
    Ok(if recovery { resume } else { upload })
}

#[derive(Default)]
struct PendingSend {
    name: String,
    account: Option<AccountId>,
    hash: Option<HashType>,
}

fn record_signed_hash(
    pending: &Mutex<PendingSend>,
    journal: Option<&Path>,
    hash: HashType,
) -> io::Result<()> {
    let mut pending = pending
        .lock()
        .map_err(|_| io::Error::other("send status lock failed"))?;
    let account = pending
        .account
        .ok_or_else(|| io::Error::other("no upload step selected"))?;
    if pending.hash.is_some() {
        return Err(io::Error::other("upload step already signed"));
    }
    let line = format!("{} at {account}: signed transaction {hash}\n", pending.name);
    if let Some(journal) = journal {
        write_record(
            journal,
            &format!("{}.hash", pending.name),
            format!("{hash}\n").as_bytes(),
        )?;
    }
    let mut output = io::stderr().lock();
    output.write_all(line.as_bytes())?;
    output.flush()?;
    pending.hash = Some(hash);
    Ok(())
}

pub(super) async fn run(
    args: &Args,
    config: WalletConfig,
    client: SequencerClient,
    selected_header: Option<AccountId>,
    bytecode: &[u8],
    count: usize,
    image_id: ProgramId,
) -> Result<()> {
    let binary =
        ProgramBinary::decode(bytecode).map_err(|err| eyre!(err.into_boxed_dyn_error()))?;
    ensure!(
        binary.kernel_elf == risc0_zkos_v1compat::V1COMPAT_ELF,
        "guest must use the default LEZ kernel"
    );
    let read_account = async |actor| Ok(client.get_account_view(actor).await?);
    let mut tail = None;
    let mut recovery = None;
    if let Some(account) = selected_header {
        let status = if let Some(marker) = &args.resume_upload {
            recovery = journal::check(
                &client,
                marker,
                args.expected_zone
                    .ok_or_else(|| eyre!("missing checked zone"))?,
                account,
                args.payer,
                image_id,
                binary.user_elf,
            )
            .await?;
            if let Some(recovery) = &recovery {
                println!("reusable_segments={}", recovery.reused.len());
                let steps: Vec<_> = recovery
                    .remaining
                    .iter()
                    .map(|step| step.name.as_str())
                    .collect();
                println!("remaining_writes={}", steps.join(","));
                DeploymentStatus::Missing
            } else {
                DeploymentStatus::Installed
            }
        } else {
            ExpectedHeader {
                name: "Selected program",
                account,
                image_id,
            }
            .read_status(read_account)
            .await?
        };
        if status == DeploymentStatus::Missing
            && let Some(hash) = args.resume_from
        {
            let reused = verify_tail(&client, hash, args.payer, account, binary.user_elf).await?;
            tail = Some(reused);
            println!("reusable_segment={reused}");
        }
        if args.check_only {
            let balance = client
                .get_account_balance(args.payer)
                .await
                .wrap_err("read payer balance")?;
            println!("{}", status.report(balance, account, image_id)?);
            return Ok(());
        }
        if status == DeploymentStatus::Installed {
            return print_deployment(account, image_id);
        }
    }
    let journal = if let Some(marker) = &args.resume_upload {
        let path = marker.join("recovery");
        match fs::symlink_metadata(&path) {
            Err(error) if error.kind() == io::ErrorKind::NotFound => Some(path),
            Err(error) => return Err(error.into()),
            Ok(_) => return Err(eyre!("recovery already attempted at {}", path.display())),
        }
    } else {
        args.attempt_dir
            .as_deref()
            .map(|marker| {
                journal_path(
                    marker,
                    selected_header
                        .ok_or_else(|| eyre!("attempt directory requires a selected header"))?,
                    args.expected_zone
                        .ok_or_else(|| eyre!("missing checked zone"))?,
                    tail.is_some(),
                )
            })
            .transpose()?
    };

    let pending = Arc::new(Mutex::new(PendingSend::default()));
    let transport = WriteTransport::new(client.clone()).with_before_send({
        let pending = Arc::clone(&pending);
        let journal = journal.clone();
        move |hash| record_signed_hash(&pending, journal.as_deref(), hash)
    });
    let mut wallet = open_public_wallet(args, config, transport).await?;
    let header = if let Some(header) = selected_header {
        preflight_header(
            header,
            |account| wallet.get_account_initial_key(account).is_some(),
            async |account| Ok(read_account(loader_actor(account)).await?.is_some()),
        )
        .await?;
        header
    } else {
        wallet.create_new_account_public(None).0
    };
    if let Some(tail) = tail {
        ensure!(
            wallet.get_account_initial_key(tail).is_some(),
            "verified segment must belong to the dedicated test wallet"
        );
    }
    let (segment_accounts, steps, reused) = if let Some(recovery) = recovery {
        for step in &recovery.remaining {
            preflight_header(
                step.account,
                |account| wallet.get_account_initial_key(account).is_some(),
                async |account| Ok(client.get_account(account).await?.is_some()),
            )
            .await
            .wrap_err_with(|| format!("check remaining {}", step.name))?;
        }
        (recovery.segments, recovery.remaining, recovery.reused)
    } else {
        let mut segment_accounts: Vec<_> = (0..count - usize::from(tail.is_some()))
            .map(|_| wallet.create_new_account_public(None).0)
            .collect();
        segment_accounts.extend(tail);
        let steps = upload_steps(binary.user_elf, &segment_accounts, tail, header, image_id)?;
        wallet
            .store_persistent_data()
            .map_err(|err| eyre!(err.into_boxed_dyn_error()))?;
        (segment_accounts, steps, Vec::new())
    };
    if let Some(journal) = &journal {
        // This claim survives even if the process stops before it records a hash.
        fs::create_dir(journal).wrap_err_with(|| format!("claim {}", journal.display()))?;
        if let Some(parent) = journal.parent() {
            File::open(parent)?.sync_all()?;
        }
        let mut plan = serde_json::json!({
            "header": header.to_string(),
            "payer": args.payer.to_string(),
            "image_id": image_id,
            "segments": segment_accounts.iter().map(ToString::to_string).collect::<Vec<_>>(),
            "resume_from": args.resume_from.map(|hash| hash.to_string()),
        });
        if !reused.is_empty() {
            plan["reused_segments"] = serde_json::to_value(reused)?;
        }
        write_record(journal, "plan.json", &serde_json::to_vec_pretty(&plan)?)?;
    }
    let loader = ProgramLoader(&wallet);
    upload(
        &steps,
        async |step| {
            *pending
                .lock()
                .map_err(|_| eyre!("send status lock failed"))? = PendingSend {
                name: step.name.clone(),
                account: Some(step.account),
                hash: None,
            };
            let payer = Some(args.payer);
            let hash = match &step.expected {
                LoaderEntry::Segment(segment) => {
                    loader
                        .write_segment(
                            step.account,
                            segment.bytecode.clone(),
                            segment.next_segment,
                            payer,
                        )
                        .await
                }
                LoaderEntry::Header(header) => {
                    loader
                        .create_header(
                            step.account,
                            header.program_first_segment,
                            header.immutable,
                            payer,
                        )
                        .await
                }
            }
            .map_err(|err| eyre!(err))?;
            ensure!(
                pending
                    .lock()
                    .map_err(|_| eyre!("send status lock failed"))?
                    .hash
                    == Some(hash),
                "sequencer response did not match the signed transaction hash"
            );
            Ok(hash)
        },
        async |hash| client.get_transaction_receipt(hash).await,
        async |actor| client.get_account_view(actor).await,
    )
    .await?;
    print_deployment(header, image_id)
}

#[cfg(test)]
mod tests {
    use std::{cell::Cell, future::pending};

    use lee::{PublicTransaction, fees::FeeDeclaration, public_transaction};

    use super::*;

    const HEADER: AccountId = AccountId::new([1; 32]);
    const PAYER: AccountId = AccountId::new([2; 32]);
    const SEGMENTS: [AccountId; 3] = [
        AccountId::new([3; 32]),
        AccountId::new([4; 32]),
        AccountId::new([5; 32]),
    ];
    const TAIL: AccountId = SEGMENTS[2];
    const HASH: HashType = HashType([6; 32]);
    const IMAGE: ProgramId = [7; 8];

    pub(super) fn transaction(actor: Actor, bytes: Vec<u8>, payer: AccountId) -> LeeTransaction {
        let message = public_transaction::Message::new_preserialized(
            actor,
            bytes.into(),
            [],
            Default::default(),
            Some(FeeDeclaration::new(payer, 1, 0, 1)),
        );
        LeeTransaction::Public(PublicTransaction::new(
            message,
            public_transaction::WitnessSet::from_raw_parts(Vec::new()),
        ))
    }

    fn tail_message(next_segment: Option<AccountId>) -> Vec<u8> {
        borsh::to_vec(&Message::WriteSegment {
            bytecode: vec![42],
            next_segment,
        })
        .unwrap()
    }

    pub(super) fn loader_view(entry: &LoaderEntry) -> Account {
        Account::default().with_actor_state(PROGRAM_LOADER_ACCOUNT_ID, entry.to_bytes().into())
    }

    fn recovery_steps() -> Vec<Step> {
        let elf = vec![42; MAX_SEGMENT_DATA_LEN * 2 + 1];
        upload_steps(&elf, &SEGMENTS, Some(TAIL), HEADER, IMAGE).unwrap()
    }

    #[test]
    fn legacy_transaction_must_prove_the_paid_terminal_write() {
        let tx = transaction(loader_actor(TAIL), tail_message(None), PAYER);
        let check = |tx: &LeeTransaction, receipt, bytes: &[u8]| {
            verified_tail_target(tx.hash(), tx, receipt, PAYER, HEADER, bytes)
        };
        let success = Some(TransactionReceipt::EXEMPT);
        assert_eq!(check(&tx, success, &[42]).unwrap(), TAIL);
        assert!(verified_tail_target(HASH, &tx, success, PAYER, HEADER, &[42]).is_err());
        assert!(check(&tx, None, &[42]).is_err());
        let failure = Some(TransactionReceipt {
            success: false,
            ..TransactionReceipt::EXEMPT
        });
        assert!(check(&tx, failure, &[42]).is_err());
        assert!(check(&tx, success, &[41]).is_err());
        let wrong_calls = [
            transaction(loader_actor(TAIL), tail_message(Some(SEGMENTS[1])), PAYER),
            transaction(loader_actor(TAIL), tail_message(None), HEADER),
            transaction(Actor::new(TAIL, HEADER), tail_message(None), PAYER),
            transaction(loader_actor(HEADER), tail_message(None), PAYER),
            transaction(
                loader_actor(TAIL),
                [tail_message(None), vec![0]].concat(),
                PAYER,
            ),
            transaction(
                loader_actor(TAIL),
                borsh::to_vec(&Message::AssertMutable).unwrap(),
                PAYER,
            ),
        ];
        for tx in wrong_calls {
            assert!(check(&tx, success, &[42]).is_err());
        }
    }

    #[test]
    fn live_tail_must_match_both_bytes_and_link() {
        for (bytecode, next_segment, matches) in [
            (vec![42], None, true),
            (vec![41], None, false),
            (vec![42], Some(SEGMENTS[1]), false),
        ] {
            let view = loader_view(&LoaderEntry::Segment(ProgramSegment {
                bytecode,
                next_segment,
            }));
            assert_eq!(verify_live_tail(TAIL, Some(&view), &[42]).is_ok(), matches);
        }
        assert!(verify_live_tail(TAIL, None, &[42]).is_err());
        assert!(verify_live_tail(TAIL, Some(&Account::default()), &[42]).is_err());
    }

    #[tokio::test(start_paused = true)]
    async fn upload_reuses_tail_and_waits_for_receipt_and_state_before_sending_next() {
        let steps = recovery_steps();
        let started = Instant::now();
        let sent = Cell::new(0);
        let receipt_reads = Cell::new(0);
        let state_reads = Cell::new(0);
        let order = [SEGMENTS[1], SEGMENTS[0], HEADER];
        let links = [Some(TAIL), Some(SEGMENTS[1])];
        assert_eq!(steps.len(), order.len());
        upload(
            &steps,
            async |step| {
                let i = sent.get();
                assert_eq!((receipt_reads.get(), state_reads.get()), (i * 2, i * 2));
                assert_eq!(step.account, order[i]);
                match &step.expected {
                    LoaderEntry::Segment(segment) => assert_eq!(segment.next_segment, links[i]),
                    LoaderEntry::Header(header) => {
                        assert!(header.immutable);
                        assert_eq!(header.image_id, IMAGE);
                        assert_eq!(header.program_first_segment, SEGMENTS[0]);
                    }
                }
                sent.set(i + 1);
                Ok(HASH)
            },
            async |hash| {
                assert_eq!(hash, HASH);
                receipt_reads.set(receipt_reads.get() + 1);
                if receipt_reads.get() % 2 == 0 {
                    Ok(Some(TransactionReceipt::EXEMPT))
                } else {
                    Err(ClientError::RequestTimeout)
                }
            },
            async |actor| {
                let step = &steps[sent.get() - 1];
                assert_eq!(actor, loader_actor(step.account));
                assert_eq!(receipt_reads.get(), sent.get() * 2);
                state_reads.set(state_reads.get() + 1);
                if state_reads.get() % 2 == 0 {
                    Ok(Some(loader_view(&step.expected)))
                } else {
                    Err(ClientError::RequestTimeout)
                }
            },
        )
        .await
        .unwrap();
        assert_eq!(sent.get(), 3);
        assert_eq!(started.elapsed(), POLL_INTERVAL * 6);
    }

    #[tokio::test(start_paused = true)]
    async fn upload_stops_on_a_lost_reply_revert_conflict_or_timeout() {
        let steps = recovery_steps();
        for (fault, message) in [
            ("send", "lost reply"),
            ("send-timeout", "Request timeout"),
            ("read-error", "read receipt"),
            ("revert", "transaction reverted"),
            ("conflict", "live loader state conflicts"),
            ("no-receipt", "timed out waiting for receipt"),
            ("no-state", "timed out waiting for loader account state"),
            ("no-time", "timed out waiting for receipt"),
        ] {
            let sent = Cell::new(0);
            let started = Instant::now();
            let error = upload(
                &steps,
                async |_| {
                    sent.set(sent.get() + 1);
                    ensure!(fault != "send", "lost reply");
                    if fault == "send-timeout" {
                        return Err(ClientError::RequestTimeout.into());
                    }
                    Ok(HASH)
                },
                async |_| {
                    assert!(!fault.starts_with("send"));
                    if fault == "no-time" {
                        return Err(ClientError::RequestTimeout);
                    }
                    if fault == "read-error" {
                        return Err(ClientError::Custom("read failed".into()));
                    }
                    if fault == "no-receipt" {
                        return pending().await;
                    }
                    if fault == "no-state" {
                        sleep(CONFIRM_TIMEOUT - POLL_INTERVAL).await;
                    }
                    Ok(Some(TransactionReceipt {
                        success: fault != "revert",
                        ..TransactionReceipt::EXEMPT
                    }))
                },
                async |_| {
                    assert!(matches!(fault, "conflict" | "no-state"));
                    if fault == "no-state" {
                        return pending().await;
                    }
                    Ok(Some(Account::default()))
                },
            )
            .await
            .unwrap_err();
            assert!(format!("{error:#}").contains(message));
            assert_eq!(sent.get(), 1);
            if fault.starts_with("no-") {
                assert_eq!(started.elapsed(), CONFIRM_TIMEOUT);
                assert!(error.to_string().contains(&HASH.to_string()));
            }
        }
    }

    #[test]
    fn claim_and_hash_records_cannot_be_replaced() {
        let scratch = tempfile::tempdir().unwrap();
        let zone = [8; 32];
        let marker = scratch
            .path()
            .join(hex::encode(zone))
            .join(HEADER.to_string());
        fs::create_dir_all(&marker).unwrap();
        write_record(&marker, "bundle", b"original bundle").unwrap();
        let journal = journal_path(&marker, HEADER, zone, true).unwrap();
        fs::create_dir(&journal).unwrap();
        assert!(journal_path(&marker, HEADER, zone, true).is_err());
        assert!(journal_path(&marker, HEADER, zone, false).is_err());
        assert!(fs::create_dir(&journal).is_err());
        let make_pending = || {
            Mutex::new(PendingSend {
                name: "segment-1".into(),
                account: Some(SEGMENTS[1]),
                hash: None,
            })
        };
        record_signed_hash(&make_pending(), Some(&journal), HASH).unwrap();
        assert!(record_signed_hash(&make_pending(), Some(&journal), HashType([9; 32])).is_err());
        assert_eq!(
            fs::read_to_string(journal.join("segment-1.hash")).unwrap(),
            format!("{HASH}\n")
        );
        assert_eq!(fs::read(marker.join("bundle")).unwrap(), b"original bundle");
    }
}
