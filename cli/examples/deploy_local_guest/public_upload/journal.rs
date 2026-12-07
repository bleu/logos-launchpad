use std::{fs, path::Path};

use common::{HashType, block::TransactionReceipt, transaction::LeeTransaction};
use eyre::{Result, WrapErr, ensure, eyre};
use lee::{Account, AccountId, ProgramId};
use program_loader_core::LoaderEntry;
use sequencer_service_rpc::{RpcClient, SequencerClient};
use serde::Deserialize;

use super::{Step, check_marker, loader_entry, upload_steps, verified_segment_call};

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Plan {
    header: AccountId,
    payer: AccountId,
    image_id: ProgramId,
    segments: Vec<AccountId>,
    resume_from: serde_json::Value,
}

impl Plan {
    fn steps(
        &self,
        header: AccountId,
        payer: AccountId,
        image_id: ProgramId,
        user_elf: &[u8],
    ) -> Result<Vec<Step>> {
        ensure!(
            self.header == header
                && self.payer == payer
                && self.image_id == image_id
                && self.resume_from.is_null(),
            "upload plan does not match the selected guest, header and payer"
        );
        let mut reserved = vec![header, payer, AccountId::new([0; 32])];
        for &address in &self.segments {
            ensure!(
                !reserved.contains(&address),
                "duplicate or reserved segment address {address}"
            );
            reserved.push(address);
        }
        upload_steps(user_elf, &self.segments, None, header, image_id)
    }
}

fn recorded_hashes(upload: &Path, steps: &[Step]) -> Result<Vec<Option<HashType>>> {
    let mut hashes = vec![None; steps.len()];
    for record in fs::read_dir(upload)? {
        let record = record?;
        ensure!(
            record.file_type()?.is_file(),
            "invalid upload record: {}",
            record.path().display()
        );
        let name = record.file_name();
        if name == "plan.json" {
            continue;
        }
        let name = name.to_str().and_then(|name| name.strip_suffix(".hash"));
        let index = steps
            .iter()
            .position(|step| name == Some(&step.name))
            .ok_or_else(|| eyre!("unknown upload record: {}", record.path().display()))?;
        let value = fs::read_to_string(record.path())?;
        let hash = value.strip_suffix('\n').unwrap_or(&value);
        let mut bytes = [0; 32];
        hex::decode_to_slice(hash, &mut bytes).wrap_err("invalid recorded transaction hash")?;
        hashes[index] = Some(HashType(bytes));
    }
    Ok(hashes)
}

async fn reconcile(
    steps: &[Step],
    hashes: &[Option<HashType>],
    payer: AccountId,
    mut account: impl AsyncFnMut(AccountId) -> Result<Option<Account>>,
    mut signed: impl AsyncFnMut(HashType) -> Result<(LeeTransaction, Option<TransactionReceipt>)>,
) -> Result<Option<usize>> {
    let header = steps.last().expect("upload includes a header");
    if let Some(view) = account(header.account).await? {
        ensure!(
            loader_entry(&view).as_ref() == Some(&header.expected),
            "installed header does not match the original upload plan"
        );
        return Ok(None);
    }
    ensure!(
        hashes.last() == Some(&None),
        "header is absent after it was signed; reconcile with the operator"
    );
    let completed = hashes.iter().take_while(|hash| hash.is_some()).count();
    ensure!(
        completed > 0 && hashes[completed..].iter().all(Option::is_none),
        "upload records must name a contiguous signed suffix"
    );
    for (step, &hash) in steps.iter().zip(hashes).take(steps.len() - 1) {
        if let Some(hash) = hash {
            let (tx, receipt) = signed(hash).await?;
            let (target, segment) = verified_segment_call(hash, &tx, receipt, payer)
                .wrap_err_with(|| format!("check signed {} ({hash})", step.name))?;
            ensure!(
                target == step.account && LoaderEntry::Segment(segment) == step.expected,
                "signed {} differs from the original upload plan",
                step.name
            );
            ensure!(
                account(step.account)
                    .await?
                    .as_ref()
                    .and_then(loader_entry)
                    .as_ref()
                    == Some(&step.expected),
                "live {} differs from the original upload plan",
                step.name
            );
        } else {
            ensure!(
                account(step.account).await?.is_none(),
                "unsigned {} target is already in use",
                step.name
            );
        }
    }
    Ok(Some(completed))
}

pub(super) struct Recovery {
    pub(super) segments: Vec<AccountId>,
    pub(super) reused: Vec<AccountId>,
    pub(super) remaining: Vec<Step>,
}

pub(super) async fn check(
    client: &SequencerClient,
    marker: &Path,
    zone: [u8; 32],
    header: AccountId,
    payer: AccountId,
    image_id: ProgramId,
    user_elf: &[u8],
) -> Result<Option<Recovery>> {
    check_marker(marker, header, zone)?;
    let upload = marker.join("upload");
    let plan_path = upload.join("plan.json");
    ensure!(
        fs::symlink_metadata(&upload)?.is_dir() && fs::symlink_metadata(&plan_path)?.is_file(),
        "expected the original upload journal"
    );
    let plan: Plan = serde_json::from_reader(fs::File::open(plan_path)?)
        .wrap_err("read original upload plan")?;
    let mut steps = plan.steps(header, payer, image_id, user_elf)?;
    let hashes = recorded_hashes(&upload, &steps)?;
    let Some(completed) = reconcile(
        &steps,
        &hashes,
        payer,
        async |address| {
            client
                .get_account(address)
                .await
                .wrap_err_with(|| format!("read account {address}"))
        },
        async |hash| {
            let (tx, _) = client
                .get_transaction(hash)
                .await
                .wrap_err("read recovery transaction")?
                .ok_or_else(|| eyre!("missing recovery transaction {hash}"))?;
            let receipt = client
                .get_transaction_receipt(hash)
                .await
                .wrap_err("read recovery receipt")?;
            Ok((tx, receipt))
        },
    )
    .await?
    else {
        return Ok(None);
    };
    let remaining = steps.split_off(completed);
    Ok(Some(Recovery {
        segments: plan.segments,
        reused: steps.into_iter().map(|step| step.account).collect(),
        remaining,
    }))
}

#[cfg(test)]
mod tests {
    use lee_core::program::ProgramHeader;
    use program_loader_core::{MAX_SEGMENT_DATA_LEN, Message};

    use super::super::{
        loader_actor,
        tests::{loader_view, transaction},
    };
    use super::*;

    const HEADER: AccountId = AccountId::new([1; 32]);
    const PAYER: AccountId = AccountId::new([2; 32]);
    const IMAGE: ProgramId = [7; 8];

    fn plan() -> Plan {
        Plan {
            header: HEADER,
            payer: PAYER,
            image_id: IMAGE,
            segments: (10..18).map(|n| AccountId::new([n; 32])).collect(),
            resume_from: serde_json::Value::Null,
        }
    }

    fn elf() -> Vec<u8> {
        vec![42; MAX_SEGMENT_DATA_LEN * 7 + 1]
    }

    fn signed_segment(step: &Step, fault: &str) -> LeeTransaction {
        let LoaderEntry::Segment(segment) = &step.expected else {
            panic!("expected a segment");
        };
        let mut bytecode = segment.bytecode.clone();
        if fault == "bytes" {
            bytecode[0] ^= 1;
        }
        let message = Message::WriteSegment {
            bytecode,
            next_segment: if fault == "link" {
                Some(PAYER)
            } else {
                segment.next_segment
            },
        };
        transaction(
            loader_actor(if fault == "target" {
                HEADER
            } else {
                step.account
            }),
            borsh::to_vec(&message).unwrap(),
            if fault == "payer" { HEADER } else { PAYER },
        )
    }

    #[test]
    fn records_must_match_the_plan() {
        let mut plan = plan();
        let elf = elf();
        let steps = plan.steps(HEADER, PAYER, IMAGE, &elf).unwrap();
        assert!(plan.steps(PAYER, PAYER, IMAGE, &elf).is_err());
        assert!(plan.steps(HEADER, HEADER, IMAGE, &elf).is_err());
        assert!(plan.steps(HEADER, PAYER, [0; 8], &elf).is_err());
        assert!(plan.steps(HEADER, PAYER, IMAGE, &[42]).is_err());
        plan.segments[0] = plan.segments[1];
        assert!(plan.steps(HEADER, PAYER, IMAGE, &elf).is_err());
        for address in [HEADER, PAYER, AccountId::new([0; 32])] {
            plan.segments[0] = address;
            assert!(plan.steps(HEADER, PAYER, IMAGE, &elf).is_err());
        }

        let dir = tempfile::tempdir().unwrap();
        let hash = HashType([3; 32]);
        let path = dir.path().join("segment-7.hash");
        fs::write(&path, format!("{hash}\n")).unwrap();
        let hashes = recorded_hashes(dir.path(), &steps).unwrap();
        assert_eq!(hashes[0], Some(hash));
        assert!(hashes[1..].iter().all(Option::is_none));
        fs::write(&path, b"bad hash").unwrap();
        assert!(recorded_hashes(dir.path(), &steps).is_err());
        fs::rename(path, dir.path().join("segment-8.hash")).unwrap();
        assert!(
            recorded_hashes(dir.path(), &steps)
                .unwrap_err()
                .to_string()
                .contains("unknown upload record")
        );
    }

    #[tokio::test]
    async fn reconcile_reuses_only_the_proven_suffix() {
        let steps = plan().steps(HEADER, PAYER, IMAGE, &elf()).unwrap();
        for (fault, paid, expected) in [
            ("ok", 2, None),
            ("ok", 8, None),
            ("ok", 0, Some("contiguous signed suffix")),
            ("gap", 2, Some("contiguous signed suffix")),
            (
                "signed header",
                2,
                Some("header is absent after it was signed"),
            ),
            ("wrong header", 2, Some("installed header does not match")),
            ("occupied", 2, Some("target is already in use")),
            ("read", 2, Some("read failed")),
            ("missing receipt", 2, Some("missing recovery receipt")),
            ("revert", 2, Some("transaction reverted")),
            ("bytes", 2, Some("signed segment-6 differs")),
            ("link", 2, Some("signed segment-6 differs")),
            ("target", 2, Some("signed segment-6 differs")),
            ("payer", 2, Some("transaction fee payer mismatch")),
            ("live", 2, Some("live segment-6 differs")),
            ("installed", 2, None),
        ] {
            let txs: Vec<_> = steps[..paid]
                .iter()
                .enumerate()
                .map(|(i, step)| signed_segment(step, if i == 1 { fault } else { "ok" }))
                .collect();
            let mut hashes: Vec<_> = txs.iter().map(|tx| Some(tx.hash())).collect();
            hashes.resize(steps.len(), None);
            if fault == "gap" {
                hashes[0] = None;
            }
            if fault == "signed header" {
                *hashes.last_mut().unwrap() = Some(HashType([9; 32]));
            }
            let result = reconcile(
                &steps,
                &hashes,
                PAYER,
                async |account| {
                    let i = steps
                        .iter()
                        .position(|step| step.account == account)
                        .unwrap();
                    let entry = &steps[i].expected;
                    if let LoaderEntry::Header(header) = entry {
                        return Ok(match fault {
                            "installed" => Some(loader_view(entry)),
                            "wrong header" => {
                                Some(loader_view(&LoaderEntry::Header(ProgramHeader {
                                    program_first_segment: PAYER,
                                    ..*header
                                })))
                            }
                            _ => None,
                        });
                    }
                    match (fault, i) {
                        ("occupied", 2) => Ok(Some(Account::default())),
                        ("read", 2) => Err(eyre!("read failed")),
                        ("live", 1) => Ok(Some(Account::default())),
                        _ => Ok((i < paid).then(|| loader_view(entry))),
                    }
                },
                async |hash| {
                    let i = txs.iter().position(|tx| tx.hash() == hash).unwrap();
                    let receipt =
                        (fault != "missing receipt" || i != 1).then_some(TransactionReceipt {
                            success: fault != "revert" || i != 1,
                            ..TransactionReceipt::EXEMPT
                        });
                    Ok((txs[i].clone(), receipt))
                },
            )
            .await;
            if let Some(expected) = expected {
                let error = result.unwrap_err();
                assert!(
                    format!("{error:#}").contains(expected),
                    "{fault}: {error:#}"
                );
            } else if fault == "installed" {
                assert_eq!(result.unwrap(), None);
            } else {
                let completed = result.unwrap().unwrap();
                assert_eq!(completed, paid);
                let writes: Vec<_> = steps[completed..]
                    .iter()
                    .map(|step| step.name.as_str())
                    .collect();
                let expected = [
                    "segment-5",
                    "segment-4",
                    "segment-3",
                    "segment-2",
                    "segment-1",
                    "segment-0",
                    "header",
                ];
                assert_eq!(
                    writes,
                    if paid == 2 {
                        &expected[..]
                    } else {
                        &expected[6..]
                    }
                );
            }
        }
    }
}
