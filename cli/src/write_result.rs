use std::io::{self, Write};

use common::HashType;
use launchpad_client::{
    AdminHandover, FeeCollectionReceipt, GraduationReceipt, GraduationStage, LifecycleReceipt,
    NamespaceReceipt, TokenCreationReceipt,
};
use lee::AccountId;
use serde_json::json;

#[derive(Debug)]
pub(super) struct WriteSuccess {
    hashes: Vec<HashType>,
    token_definition: Option<AccountId>,
    launch_salt: Option<[u8; 32]>,
    authority_holders: Vec<AccountId>,
    admin_handover: Option<AdminHandover>,
    creation: Option<Creation>,
    graduation: Option<Option<GraduationStage>>,
    sales: Option<Vec<AccountId>>,
}

#[derive(Debug)]
struct Creation {
    stage: &'static str,
    pool: AccountId,
}

impl WriteSuccess {
    fn new(hashes: Vec<HashType>) -> Self {
        Self {
            hashes,
            launch_salt: None,
            token_definition: None,
            authority_holders: Vec::new(),
            admin_handover: None,
            creation: None,
            graduation: None,
            sales: None,
        }
    }

    pub(super) fn single(hash: HashType, launch_salt: Option<[u8; 32]>) -> Self {
        Self {
            launch_salt,
            ..Self::new(vec![hash])
        }
    }

    pub(super) fn token(receipt: TokenCreationReceipt) -> Self {
        Self {
            token_definition: Some(receipt.token_definition_id),
            ..Self::single(receipt.transaction_hash, None)
        }
    }

    pub(super) fn namespace(receipt: NamespaceReceipt) -> Self {
        let authority_holders = match receipt.admin_handover {
            Some(AdminHandover::Accepted { admin }) => vec![admin],
            _ => Vec::new(),
        };
        Self {
            authority_holders,
            admin_handover: receipt.admin_handover,
            ..Self::single(receipt.transaction_hash, None)
        }
    }

    pub(super) fn fee_collection(receipt: FeeCollectionReceipt) -> Self {
        Self {
            sales: Some(receipt.sales),
            ..Self::single(receipt.transaction_hash, None)
        }
    }

    pub(super) fn lifecycle(receipt: LifecycleReceipt, launch_salt: [u8; 32]) -> Self {
        Self {
            launch_salt: Some(launch_salt),
            authority_holders: receipt.authority_holders,
            ..Self::new(receipt.transaction_hashes)
        }
    }

    pub(super) fn graduation(receipt: GraduationReceipt, launch_salt: [u8; 32]) -> Self {
        Self {
            graduation: Some(receipt.observed_stage.ok()),
            ..Self::single(receipt.transaction_hash, Some(launch_salt))
        }
    }

    pub(super) fn creation(
        receipt: LifecycleReceipt,
        launch_salt: [u8; 32],
        stage: &'static str,
        pool: AccountId,
    ) -> Self {
        Self {
            creation: Some(Creation { stage, pool }),
            ..Self::lifecycle(receipt, launch_salt)
        }
    }

    pub(super) fn write(self, json_output: bool, output: &mut impl Write) -> io::Result<()> {
        let hashes: Vec<_> = self.hashes.into_iter().map(hex::encode).collect();
        let salt = self.launch_salt.map(hex::encode);
        let sales = self.sales.as_deref().map(sale_addresses);
        let holders: Vec<_> = self
            .authority_holders
            .iter()
            .map(ToString::to_string)
            .collect();
        let (status, submission) = if hashes.is_empty() {
            ("no_change", "not_sent")
        } else {
            ("executed", "acknowledged")
        };
        let handover = self.admin_handover.map(|handover| match handover {
            AdminHandover::Nominated { nominee } => ("nominated", Some(nominee)),
            AdminHandover::Cancelled => ("cancelled", None),
            AdminHandover::Accepted { .. } => ("accepted", None),
        });
        if json_output {
            let mut view = json!({
                "status": status,
                "submission": submission,
                "transaction_hash": hashes.last(),
                "executed_transaction_hashes": hashes,
                "launch_salt": salt,
                "authority_holders": holders,
            });
            if let Some(id) = self.token_definition {
                view["token_definition"] = json!(id.to_string());
            }
            if let Some(Creation { stage, pool }) = self.creation {
                view["setup_stage"] = json!(stage);
                view["funded"] = json!(true);
                view["pool"] = json!(pool.to_string());
            }
            if let Some(observed) = self.graduation {
                view["observed_settlement_stage"] = json!(observed.map(<&'static str>::from));
                view["graduation_progress_verified"] = json!(observed.is_some());
                view["needs_another_call"] =
                    json!(observed.map(GraduationStage::needs_another_call));
            }
            if let Some(sales) = sales {
                view["sales"] = json!(sales);
            }
            if let Some((step, nominee)) = handover {
                view["admin_handover"] = json!(step);
                if let Some(nominee) = nominee {
                    view["admin_nominee"] = json!(nominee.to_string());
                }
            }
            return writeln!(output, "{view}");
        }
        write!(output, "{status}: submission={submission}")?;
        if let Some(id) = self.token_definition {
            write!(output, " token_definition={id}")?;
        }
        if let Some(salt) = salt {
            write!(output, " launch_salt={salt}")?;
        }
        if let Some(Creation { stage, pool }) = self.creation {
            write!(output, " setup_stage={stage} funded=true pool={pool}")?;
        }
        if let Some(sales) = sales {
            write!(output, " sales={}", sales.join(","))?;
        }
        if let Some((step, nominee)) = handover {
            write!(output, " admin_handover={step}")?;
            if let Some(nominee) = nominee {
                write!(output, " admin_nominee=Public/{nominee}")?;
            }
        }
        match self.graduation {
            Some(Some(stage)) => write!(
                output,
                " observed_settlement_stage={} needs_another_call={}",
                <&'static str>::from(stage),
                stage.needs_another_call()
            )?,
            Some(None) => write!(output, " graduation progress unverified")?,
            None => {}
        }
        writeln!(output)?;
        for (index, hash) in hashes.iter().enumerate() {
            write!(output, "tx_hash={hash}")?;
            if let Some(holder) = holders.get(index) {
                write!(output, " authority_holder=Public/{holder}")?;
            }
            writeln!(output)?;
        }
        Ok(())
    }
}

pub(super) fn sale_addresses(sales: &[AccountId]) -> Vec<String> {
    sales.iter().map(ToString::to_string).collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn render(result: WriteSuccess, json_output: bool) -> String {
        let mut output = Vec::new();
        result.write(json_output, &mut output).unwrap();
        String::from_utf8(output).unwrap()
    }

    #[test]
    fn creation_output_identifies_the_pool_even_on_a_matching_repeat() {
        let pool = AccountId::new([7; 32]);
        let creation =
            || WriteSuccess::creation(LifecycleReceipt::default(), [3; 32], "active", pool);
        let json: serde_json::Value = serde_json::from_str(&render(creation(), true)).unwrap();
        assert_eq!(json["status"], "no_change");
        assert_eq!(json["pool"], pool.to_string());
        assert!(render(creation(), false).contains(&format!(" pool={pool}")));
    }

    #[test]
    fn text_distinguishes_the_nominee_from_an_installed_administrator() {
        let admin = AccountId::new([7; 32]);
        let write = |handover| {
            render(
                WriteSuccess::namespace(NamespaceReceipt {
                    transaction_hash: HashType([1; 32]),
                    admin_handover: Some(handover),
                }),
                false,
            )
        };
        let nomination = write(AdminHandover::Nominated { nominee: admin });
        assert!(nomination.contains(&format!(
            "admin_handover=nominated admin_nominee=Public/{admin}"
        )));
        assert!(!nomination.contains("authority_holder="));

        let acceptance = write(AdminHandover::Accepted { admin });
        assert!(acceptance.contains("admin_handover=accepted"));
        assert!(acceptance.contains(&format!("authority_holder=Public/{admin}")));
        assert!(!acceptance.contains("admin_nominee="));
    }

    #[test]
    fn other_lifecycle_output_omits_the_pool() {
        let withdrawal = || WriteSuccess::lifecycle(LifecycleReceipt::default(), [3; 32]);
        let json: serde_json::Value = serde_json::from_str(&render(withdrawal(), true)).unwrap();
        assert!(json.get("pool").is_none());
        assert!(!render(withdrawal(), false).contains("pool="));
    }
}
