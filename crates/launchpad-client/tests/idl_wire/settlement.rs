use lee_core::account::AccountId;
use serde_json::json;

use super::{assert_wire, schema, variant};

#[test]
fn factory_creator_calls_keep_distinct_tags_creator_and_clock_on_wire() {
    for (message, name, tag, encoded) in [
        (
            factory_core::Message::ContinueCreation {
                creator: AccountId::new([5; 32]),
                now: 9,
            },
            "ContinueCreation",
            1,
            concat!(
                "01",
                "0505050505050505050505050505050505050505050505050505050505050505",
                "0900000000000000"
            ),
        ),
        (
            factory_core::Message::ClaimCreatorAllocation {
                creator: AccountId::new([5; 32]),
                now: 9,
            },
            "ClaimCreatorAllocation",
            2,
            concat!(
                "02",
                "0505050505050505050505050505050505050505050505050505050505050505",
                "0900000000000000"
            ),
        ),
        (
            factory_core::Message::WithdrawFactoryProceeds {
                creator: AccountId::new([5; 32]),
                now: 9,
            },
            "WithdrawFactoryProceeds",
            3,
            concat!(
                "03",
                "0505050505050505050505050505050505050505050505050505050505050505",
                "0900000000000000"
            ),
        ),
    ] {
        assert_wire(message, encoded);
        assert_eq!(
            variant("factory", "Message", name),
            json!({
                "tag":tag,"name":name,"fields":[
                    {"name":"creator","type":"AccountId"},{"name":"now","type":"u64"}
                ]
            })
        );
    }
}

#[test]
fn fee_collection_appends_ordered_factory_launches_on_wire() {
    let [namespace, namespace_program, first, second] =
        [1, 2, 3, 4].map(|byte| AccountId::new([byte; 32]));
    assert_wire(
        factory_core::Message::CollectFees {
            namespace,
            namespace_program,
            sales: vec![first, second],
        },
        &format!(
            "0d{}{}02000000{}{}",
            "01".repeat(32),
            "02".repeat(32),
            "03".repeat(32),
            "04".repeat(32)
        ),
    );
    assert_eq!(
        variant("factory", "Message", "CollectFees"),
        json!({"tag":13,"name":"CollectFees","fields":[
            {"name":"namespace","type":"AccountId"},{"name":"namespace_program","type":"AccountId"},{"name":"sales","type":"Vec<AccountId>"}
        ]})
    );
}

#[test]
fn settlement_progress_has_explicit_wire_tags_and_a_shared_schema() {
    let schema = schema();
    assert!(
        schema["imports"]["sale_policy"]
            .as_array()
            .unwrap()
            .contains(&json!("settlement"))
    );
    for (progress, tag, name) in [
        (lbp_core::SettlementProgress::Unselected, 0, "Unselected"),
        (
            lbp_core::SettlementProgress::ManualComplete,
            1,
            "ManualComplete",
        ),
    ] {
        assert_wire(progress, &format!("{tag:02x}"));
        assert_eq!(
            variant("settlement", "SettlementProgress", name),
            json!({"tag":tag,"name":name,"fields":[]})
        );
    }
    assert_eq!(
        schema["modules"]["settlement"]["SettlementProgress"]["variants"]
            .as_array()
            .unwrap()
            .len(),
        2
    );
    assert!(borsh::from_slice::<lbp_core::SettlementProgress>(&[2]).is_err());
    let fields = schema["modules"]["lbp"]["PoolAccount"]["fields"]
        .as_array()
        .unwrap();
    assert!(
        fields
            .iter()
            .all(|field| field["name"] != "proceeds_settled")
    );
    let index = fields
        .iter()
        .position(|field| field["name"] == "accrued_fees")
        .unwrap();
    assert_eq!(
        fields[index + 1],
        json!({"name":"accrued_creator_fees","type":"u128"})
    );
    assert_eq!(
        fields[index + 2],
        json!({"name":"settlement_progress","type":"SettlementProgress"})
    );
    assert_eq!(fields[index + 3]["name"], "pending");
}

#[test]
fn curve_settlement_stages_preserve_the_unsold_snapshot() {
    use factory_core::SettlementStage;
    for (stage, tag, name, payload_len) in [
        (SettlementStage::Unstarted, 0, "Unstarted", 0),
        (SettlementStage::Ready, 1, "Ready", 0),
        (
            SettlementStage::Withdrawn {
                unsold: 0,
                collateral_due: 0,
            },
            2,
            "Withdrawn",
            32,
        ),
        (SettlementStage::Complete, 3, "Complete", 0),
    ] {
        assert_wire(stage, &format!("{tag:02x}{}", "00".repeat(payload_len)));
        assert_eq!(variant("factory", "SettlementStage", name)["tag"], tag);
    }
    assert_eq!(
        schema()["modules"]["factory"]["SettlementStage"]["variants"]
            .as_array()
            .unwrap()
            .len(),
        4
    );
    assert!(borsh::from_slice::<SettlementStage>(&[4]).is_err());
}

#[test]
fn lbp_settlement_and_finalize_append_message_tags_without_clock_or_signer_fields() {
    assert_wire(
        lbp_core::Message::Settle {
            creator: AccountId::new([5; 32]),
        },
        &format!("10{}", "05".repeat(32)),
    );
    assert_wire(
        lbp_core::Message::FinalizeSettlement {
            receipt_hash: [8; 32],
        },
        &format!("11{}", "08".repeat(32)),
    );
    assert_eq!(
        variant("lbp", "Message", "Settle"),
        json!({"tag":16,"name":"Settle","fields":[
            {"name":"creator","type":"AccountId"}
        ]})
    );
    assert_eq!(
        variant("lbp", "Message", "FinalizeSettlement"),
        json!({"tag":17,"name":"FinalizeSettlement","fields":[
            {"name":"receipt_hash","type":"[u8;32]"}
        ]})
    );
}

#[test]
fn closure_observation_follows_funding_in_both_pool_state_schemas() {
    let schema = schema();
    for module in ["curve", "lbp"] {
        let fields = schema["modules"][module]["PoolAccount"]["fields"]
            .as_array()
            .unwrap();
        let index = fields
            .iter()
            .position(|field| field["name"] == "funded")
            .unwrap();
        assert_eq!(
            fields[index + 1],
            json!({"name":"closure_observed","type":"bool"})
        );
        assert_eq!(fields[index + 2]["name"], "namespace");
    }
}

#[test]
fn settlement_receipt_binds_the_creator_and_amounts_to_the_pool() {
    assert_eq!(
        schema()["modules"]["settlement"]["SettlementAmounts"]["fields"],
        json!([{"name":"launch_tokens","type":"u128"},{"name":"collateral","type":"u128"}])
    );
    assert_eq!(
        schema()["modules"]["lbp_settlement"]["SettlementReceipt"]["fields"],
        json!([
            {"name":"factory","type":"Actor"}, {"name":"pool","type":"Actor"},
            {"name":"creator","type":"AccountId"}, {"name":"eligible","type":"SettlementAmounts"}, {"name":"progress","type":"SettlementProgress"}
        ])
    );
}
