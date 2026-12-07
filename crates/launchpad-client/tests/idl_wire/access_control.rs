use lee_core::account::AccountId;
use serde_json::{Value, json};

use super::{assert_wire, schema, variant};

#[test]
fn namespace_treasury_update_keeps_the_destination_on_wire() {
    assert_wire(
        curve_core::Message::UpdateTreasury {
            namespace: AccountId::new([1; 32]),
            treasury: AccountId::new([2; 32]),
        },
        concat!(
            "0c",
            "0101010101010101010101010101010101010101010101010101010101010101",
            "0202020202020202020202020202020202020202020202020202020202020202"
        ),
    );
    assert_eq!(
        variant("curve", "Message", "UpdateTreasury"),
        json!({
            "tag":12,"name":"UpdateTreasury","fields":[
                {"name":"namespace","type":"AccountId"},{"name":"treasury","type":"AccountId"}
            ]
        })
    );
}

#[test]
fn namespace_admin_renunciation_has_no_successor_on_wire() {
    assert_wire(
        curve_core::Message::RenounceAdmin {
            namespace: AccountId::new([1; 32]),
        },
        concat!(
            "0a",
            "0101010101010101010101010101010101010101010101010101010101010101"
        ),
    );
    assert_eq!(
        variant("curve", "Message", "RenounceAdmin"),
        json!({
            "tag":10,"name":"RenounceAdmin","fields":[{"name":"namespace","type":"AccountId"}]
        })
    );
}

#[test]
fn namespace_read_selects_its_namespace_on_wire() {
    assert_wire(
        curve_core::Message::ReadNamespace {
            namespace: AccountId::new([1; 32]),
        },
        concat!(
            "0b",
            "0101010101010101010101010101010101010101010101010101010101010101"
        ),
    );
    assert_eq!(
        variant("curve", "Message", "ReadNamespace"),
        json!({
            "tag":11,"name":"ReadNamespace","fields":[{"name":"namespace","type":"AccountId"}]
        })
    );
}

#[test]
fn emergency_freeze_and_unfreeze_keep_literal_boolean_bytes() {
    for (frozen, encoded) in [
        (
            true,
            concat!(
                "09",
                "0101010101010101010101010101010101010101010101010101010101010101",
                "01"
            ),
        ),
        (
            false,
            concat!(
                "09",
                "0101010101010101010101010101010101010101010101010101010101010101",
                "00"
            ),
        ),
    ] {
        assert_wire(
            curve_core::Message::SetFrozen {
                namespace: AccountId::new([1; 32]),
                frozen,
            },
            encoded,
        );
    }
    assert_eq!(
        variant("curve", "Message", "SetFrozen"),
        json!({
            "tag":9,"name":"SetFrozen","fields":[
                {"name":"namespace","type":"AccountId"},{"name":"frozen","type":"bool"}
            ]
        })
    );
}

#[test]
fn emergency_transfer_has_a_separate_successor_on_wire() {
    assert_wire(
        curve_core::Message::TransferEmergencyAuthority {
            namespace: AccountId::new([1; 32]),
            new_authority: AccountId::new([2; 32]),
        },
        concat!(
            "08",
            "0101010101010101010101010101010101010101010101010101010101010101",
            "0202020202020202020202020202020202020202020202020202020202020202"
        ),
    );
    assert_eq!(
        variant("curve", "Message", "TransferEmergencyAuthority"),
        json!({
            "tag":8,"name":"TransferEmergencyAuthority","fields":[
                {"name":"namespace","type":"AccountId"},{"name":"new_authority","type":"AccountId"}
            ]
        })
    );
}

#[test]
fn role_forward_keeps_the_target_program_and_message_on_wire() {
    assert_wire(
        lez_compat_core::authority::Message::Forward {
            program: AccountId::new([1; 32]),
            message: vec![2, 3],
        },
        concat!(
            "0b",
            "0101010101010101010101010101010101010101010101010101010101010101",
            "02000000",
            "0203"
        ),
    );
}

#[test]
fn role_forward_with_consent_keeps_the_co_signer_on_wire() {
    assert_wire(
        lez_compat_core::authority::Message::ForwardWithConsent {
            program: AccountId::new([1; 32]),
            co_signer: AccountId::new([2; 32]),
            message: vec![3, 4],
        },
        concat!(
            "0c",
            "0101010101010101010101010101010101010101010101010101010101010101",
            "0202020202020202020202020202020202020202020202020202020202020202",
            "02000000",
            "0304"
        ),
    );
    let schema: Value = serde_json::from_str(include_str!(
        "../../../../packages/lez-compat/idl/compat.json"
    ))
    .unwrap();
    let variants = schema["modules"]["authority"]["Message"]["variants"]
        .as_array()
        .unwrap();
    assert_eq!(
        variants
            .iter()
            .find(|entry| entry["name"] == "ForwardWithConsent"),
        Some(&json!({
            "tag":12,"name":"ForwardWithConsent","fields":[
                {"name":"program","type":"AccountId"},{"name":"co_signer","type":"AccountId"},
                {"name":"message","type":"Vec<u8>"}
            ]
        }))
    );
}

#[test]
fn role_handover_uses_the_role_address_and_a_seed_only_for_pda_acceptance() {
    use lee_core::program::PdaSeed;
    use lez_compat_core::authority::Message;

    let role = AccountId::new([1; 32]);
    let role_hex = "0101010101010101010101010101010101010101010101010101010101010101";
    let next_hex = "0202020202020202020202020202020202020202020202020202020202020202";
    assert_wire(
        Message::Nominate {
            role,
            next: AccountId::new([2; 32]),
        },
        &format!("01{role_hex}{next_hex}"),
    );
    assert_wire(
        Message::Accept {
            role,
            pda_seed: None,
        },
        &format!("02{role_hex}00"),
    );
    assert_wire(
        Message::Accept {
            role,
            pda_seed: Some(PdaSeed::new([2; 32])),
        },
        &format!("02{role_hex}01{next_hex}"),
    );
    let compat: Value = serde_json::from_str(include_str!(
        "../../../../packages/lez-compat/idl/compat.json"
    ))
    .unwrap();
    let variants = compat["modules"]["authority"]["Message"]["variants"]
        .as_array()
        .unwrap();
    assert_eq!(
        variants[1],
        json!({
            "tag":1,"name":"Nominate","fields":[
                {"name":"role","type":"AccountId"},{"name":"next","type":"AccountId"}
            ]
        })
    );
    assert_eq!(
        variants[2],
        json!({
            "tag":2,"name":"Accept","fields":[
                {"name":"role","type":"AccountId"},{"name":"pda_seed","type":"Option<PdaSeed>"}
            ]
        })
    );
    assert!(schema()["modules"]["curve"].get("AdminCandidate").is_none());
}

#[test]
fn namespace_fee_update_keeps_the_namespace_and_u32_rate_on_wire() {
    assert_wire(
        curve_core::Message::UpdateFee {
            namespace: AccountId::new([1; 32]),
            protocol_fee_bps: 0x01020304,
        },
        concat!(
            "0d",
            "0101010101010101010101010101010101010101010101010101010101010101",
            "04030201"
        ),
    );
    assert_eq!(
        variant("curve", "Message", "UpdateFee"),
        json!({"tag":13,"name":"UpdateFee","fields":[
            {"name":"namespace","type":"AccountId"},
            {"name":"protocol_fee_bps","type":"u32"}
        ]})
    );
}

#[test]
fn namespace_initialization_has_independent_borsh_bytes_and_schema() {
    let message = curve_core::Message::InitializeNamespace {
        namespace: AccountId::new([1; 32]),
        protocol_fee_bps: 75,
        treasury: AccountId::new([2; 32]),
    };
    let expected = hex::decode(concat!(
        "0e",
        "0101010101010101010101010101010101010101010101010101010101010101",
        "4b000000",
        "0202020202020202020202020202020202020202020202020202020202020202"
    ))
    .unwrap();
    assert_eq!(borsh::to_vec(&message).unwrap(), expected);
    assert_eq!(
        borsh::from_slice::<curve_core::Message>(&expected).unwrap(),
        message
    );
    assert_eq!(schema()["encoding"], "borsh");
    assert_eq!(schema()["version"], 1);
    assert_eq!(schema()["upstream_types"]["AccountId"], "[u8;32]");
    assert_eq!(
        variant("curve", "Message", "InitializeNamespace"),
        json!({
            "tag": 14, "name": "InitializeNamespace", "fields": [
                {"name": "namespace", "type": "AccountId"},
                {"name": "protocol_fee_bps", "type": "u32"},
                {"name": "treasury", "type": "AccountId"}
            ]
        })
    );
}
