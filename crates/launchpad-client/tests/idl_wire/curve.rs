use lee_core::account::AccountId;
use serde_json::json;

use super::{assert_wire, schema, variant};

#[test]
fn curve_exact_input_keeps_token_direction_and_minimum_output_on_wire() {
    assert_wire(
        curve_core::Message::SwapExactInput {
            amount_in: 100,
            min_amount_out: 25,
            token_in: AccountId::new([4; 32]),
            membership: None,
            now: 9,
        },
        concat!(
            "04",
            "64000000000000000000000000000000",
            "19000000000000000000000000000000",
            "0404040404040404040404040404040404040404040404040404040404040404",
            "00",
            "0900000000000000"
        ),
    );
    assert_eq!(
        variant("curve", "Message", "SwapExactInput"),
        json!({
            "tag":4,"name":"SwapExactInput","fields":[
                {"name":"amount_in","type":"u128"},{"name":"min_amount_out","type":"u128"},
                {"name":"token_in","type":"AccountId"},{"name":"membership","type":"Option<MembershipPath>"},{"name":"now","type":"u64"}
            ]
        })
    );
}

#[test]
fn curve_exact_output_sell_keeps_net_collateral_and_maximum_tokens_on_wire() {
    assert_wire(
        curve_core::Message::Execute {
            pool: AccountId::new([3; 32]),
            instruction: Box::new(curve_core::Message::SellExactOutput {
                amount_out: 40,
                max_amount_in: 100,
                now: 9,
            }),
        },
        concat!(
            "06",
            "0303030303030303030303030303030303030303030303030303030303030303",
            "10",
            "28000000000000000000000000000000",
            "64000000000000000000000000000000",
            "0900000000000000"
        ),
    );
    assert_eq!(
        variant("curve", "Message", "SellExactOutput"),
        json!({"tag":16,"name":"SellExactOutput","fields":[
            {"name":"amount_out","type":"u128"},
            {"name":"max_amount_in","type":"u128"},
            {"name":"now","type":"u64"}
        ]})
    );
}

#[test]
fn curve_fee_collection_has_no_caller_selected_treasury_on_wire() {
    assert_wire(curve_core::Message::CollectFees, "02");
    assert_eq!(
        variant("curve", "Message", "CollectFees"),
        json!({
            "tag":2,"name":"CollectFees","fields":[]
        })
    );
}

#[test]
fn curve_lifecycle_calls_keep_separate_tags_and_clock_bounds_on_wire() {
    for (message, name, tag, encoded) in [
        (
            curve_core::Message::WithdrawReserves { now: 9 },
            "WithdrawReserves",
            1,
            "010900000000000000",
        ),
        (
            curve_core::Message::ActivatePool { now: 9 },
            "ActivatePool",
            5,
            "050900000000000000",
        ),
    ] {
        assert_wire(message, encoded);
        assert_eq!(
            variant("curve", "Message", name),
            json!({
                "tag":tag,"name":name,"fields":[{"name":"now","type":"u64"}]
            })
        );
    }
}

#[test]
fn curve_pool_creation_keeps_required_factory_seed_and_sale_terms_on_wire() {
    assert_wire(
        curve_core::Message::CreatePool {
            buy_policy: curve_core::BuyPolicy::Open,
            early_close_policy: curve_core::EarlyClosePolicy::CreatorControlled,
            ending_policy: curve_core::EndingPolicy::Either,
            creator_fee_bps: 0x0102,
            creator_fee_recipient: AccountId::new([17; 32]),
            per_block_token_limit: Some(1000),
            namespace: AccountId::new([1; 32]),
            token0_definition_id: AccountId::new([2; 32]),
            token1_definition_id: AccountId::new([3; 32]),
            allowed_input_token: Some(1),
            token0_amount: 4,
            token1_amount: 5,
            virtual_reserve0: 6,
            virtual_reserve1: 7,
            close_timestamp: Some(8),
            close_on_depletion: Some(0),
            factory_seed: [9; 32],
        },
        concat!(
            "070001030201",
            "1111111111111111111111111111111111111111111111111111111111111111",
            "01e8030000000000000000000000000000",
            "0101010101010101010101010101010101010101010101010101010101010101",
            "0202020202020202020202020202020202020202020202020202020202020202",
            "0303030303030303030303030303030303030303030303030303030303030303",
            "0101",
            "04000000000000000000000000000000",
            "05000000000000000000000000000000",
            "06000000000000000000000000000000",
            "07000000000000000000000000000000",
            "010800000000000000",
            "0100",
            "0909090909090909090909090909090909090909090909090909090909090909"
        ),
    );
    assert_eq!(
        variant("curve", "Message", "CreatePool"),
        json!({
            "tag":7,"name":"CreatePool","fields":[
                {"name":"buy_policy","type":"BuyPolicy"},
                {"name":"early_close_policy","type":"EarlyClosePolicy"},
                {"name":"ending_policy","type":"EndingPolicy"},
                {"name":"creator_fee_bps","type":"u16"},
                {"name":"creator_fee_recipient","type":"AccountId"},
                {"name":"per_block_token_limit","type":"Option<u128>"},
                {"name":"namespace","type":"AccountId"},
                {"name":"token0_definition_id","type":"AccountId"},
                {"name":"token1_definition_id","type":"AccountId"},
                {"name":"allowed_input_token","type":"Option<u8>"},
                {"name":"token0_amount","type":"u128"},{"name":"token1_amount","type":"u128"},
                {"name":"virtual_reserve0","type":"u128"},{"name":"virtual_reserve1","type":"u128"},
                {"name":"close_timestamp","type":"Option<u64>"},{"name":"close_on_depletion","type":"Option<u8>"},
                {"name":"factory_seed","type":"[u8;32]"}
            ]
        })
    );
}

#[test]
fn curve_wire_does_not_restore_the_legacy_close_instruction() {
    let schema = schema();
    let variants = schema["modules"]["curve"]["Message"]["variants"]
        .as_array()
        .unwrap();
    assert!(variants.iter().all(|entry| entry["name"] != "ClosePool"));
    let old_close = hex::decode("020900000000000000").unwrap();
    assert!(borsh::from_slice::<curve_core::Message>(&old_close).is_err());
}

#[test]
fn saved_curve_pool_requires_the_factory_program_and_seed() {
    let schema = schema();
    let fields = schema["modules"]["curve"]["PoolAccount"]["fields"]
        .as_array()
        .unwrap();
    let index = fields
        .iter()
        .position(|field| field["name"] == "owner")
        .unwrap();
    assert_eq!(
        fields[index..=index + 1],
        [
            json!({"name":"owner","type":"AccountId"}),
            json!({"name":"owner_program","type":"(AccountId,[u8;32])"})
        ]
    );
}

#[test]
fn factory_creation_keeps_creator_namespace_and_allocation_on_wire() {
    assert_wire(
        factory_core::Message::CreateFactoryPool {
            buy_policy: curve_core::BuyPolicy::Open,
            early_close_policy: curve_core::EarlyClosePolicy::CreatorControlled,
            ending_policy: curve_core::EndingPolicy::Either,
            trade_mode: 1,
            creator_fee_bps: 0x0102,
            creator_fee_recipient: AccountId::new([17; 32]),
            per_block_token_limit: None,
            namespace: AccountId::new([4; 32]),
            launch_salt: [5; 32],
            token_definition_id: AccountId::new([16; 32]),
            uri: "U".into(),
            sale_reserve: 6,
            creator_allocation: 8,
            virtual_token_reserve: 9,
            virtual_collateral_reserve: 10,
            end_timestamp: Some(11),
            curve_program_id: AccountId::new([12; 32]),
            collateral_definition_id: AccountId::new([13; 32]),
            creator: AccountId::new([14; 32]),
            now: 15,
        },
        concat!(
            "00000103010201",
            "1111111111111111111111111111111111111111111111111111111111111111",
            "00",
            "0404040404040404040404040404040404040404040404040404040404040404",
            "0505050505050505050505050505050505050505050505050505050505050505",
            "1010101010101010101010101010101010101010101010101010101010101010",
            "0100000055",
            "06000000000000000000000000000000",
            "08000000000000000000000000000000",
            "09000000000000000000000000000000",
            "0a000000000000000000000000000000",
            "010b00000000000000",
            "0c0c0c0c0c0c0c0c0c0c0c0c0c0c0c0c0c0c0c0c0c0c0c0c0c0c0c0c0c0c0c0c",
            "0d0d0d0d0d0d0d0d0d0d0d0d0d0d0d0d0d0d0d0d0d0d0d0d0d0d0d0d0d0d0d0d",
            "0e0e0e0e0e0e0e0e0e0e0e0e0e0e0e0e0e0e0e0e0e0e0e0e0e0e0e0e0e0e0e0e",
            "0f00000000000000"
        ),
    );
    assert_eq!(
        variant("factory", "Message", "CreateFactoryPool"),
        json!({
            "tag":0,"name":"CreateFactoryPool","fields":[
                {"name":"buy_policy","type":"BuyPolicy"},
                {"name":"early_close_policy","type":"EarlyClosePolicy"},
                {"name":"ending_policy","type":"EndingPolicy"},
                {"name":"trade_mode","type":"u8"},
                {"name":"creator_fee_bps","type":"u16"},
                {"name":"creator_fee_recipient","type":"AccountId"},
                {"name":"per_block_token_limit","type":"Option<u128>"},
                {"name":"namespace","type":"AccountId"},{"name":"launch_salt","type":"[u8;32]"},
                {"name":"token_definition_id","type":"AccountId"},{"name":"uri","type":"String"},
                {"name":"sale_reserve","type":"u128"},
                {"name":"creator_allocation","type":"u128"},{"name":"virtual_token_reserve","type":"u128"},
                {"name":"virtual_collateral_reserve","type":"u128"},{"name":"end_timestamp","type":"Option<u64>"},
                {"name":"curve_program_id","type":"AccountId"},{"name":"collateral_definition_id","type":"AccountId"},
                {"name":"creator","type":"AccountId"},{"name":"now","type":"u64"}
            ]
        })
    );
}

#[test]
fn participant_purchase_envelope_keeps_deployment_pool_and_explicit_limits_on_wire() {
    let message = curve_core::Message::Execute {
        pool: AccountId::new([3; 32]),
        instruction: Box::new(curve_core::Message::SwapExactOutput {
            amount_out: 25,
            max_amount_in: 100,
            token_in: AccountId::new([4; 32]),
            membership: None,
            now: 9,
        }),
    };
    let expected = hex::decode(concat!(
        "06",
        "0303030303030303030303030303030303030303030303030303030303030303",
        "03",
        "19000000000000000000000000000000",
        "64000000000000000000000000000000",
        "0404040404040404040404040404040404040404040404040404040404040404",
        "00",
        "0900000000000000"
    ))
    .unwrap();
    assert_eq!(borsh::to_vec(&message).unwrap(), expected);
    assert_eq!(
        borsh::from_slice::<curve_core::Message>(&expected).unwrap(),
        message
    );
    assert_eq!(variant("curve", "Message", "Execute")["tag"], 6);
    assert_eq!(variant("curve", "Message", "SwapExactOutput")["tag"], 3);
    assert_eq!(
        variant("curve", "Message", "SwapExactOutput")["fields"],
        json!([
            {"name":"amount_out","type":"u128"}, {"name":"max_amount_in","type":"u128"},
            {"name":"token_in","type":"AccountId"}, {"name":"membership","type":"Option<MembershipPath>"}, {"name":"now","type":"u64"}
        ])
    );
}

#[test]
fn factory_resume_keeps_creator_stage_and_clock_lower_bound_on_wire() {
    let message = factory_core::Message::ContinueFixedPriceCreation {
        expected_stage: factory_core::FixedPriceCreationStage::PoolPrepared,
        creator: AccountId::new([5; 32]),
        now: 0,
    };
    let expected = hex::decode(concat!(
        "0502",
        "0505050505050505050505050505050505050505050505050505050505050505",
        "0000000000000000"
    ))
    .unwrap();
    assert_eq!(borsh::to_vec(&message).unwrap(), expected);
    assert_eq!(
        borsh::from_slice::<factory_core::Message>(&expected).unwrap(),
        message
    );
    assert_eq!(
        variant("factory", "Message", "ContinueFixedPriceCreation"),
        json!({
            "tag":5,"name":"ContinueFixedPriceCreation","fields":[
                {"name":"expected_stage","type":"LbpCreationStage"},
                {"name":"creator","type":"AccountId"},{"name":"now","type":"u64"}
            ]
        })
    );
    assert_eq!(
        variant("lbp_setup", "LbpCreationStage", "PoolPrepared")["tag"],
        2
    );
}

#[test]
fn private_trade_binds_the_fixed_payment_and_return_addresses() {
    assert_wire(
        curve_core::Message::PrivateTrade {
            token_in: AccountId::new([1; 32]),
            payment: 10,
            min_output: 95,
            exact_output: None,
            output: AccountId::new([2; 32]),
            change: AccountId::new([3; 32]),
            now: 42,
        },
        &format!(
            "12{}0a{}5f{}00{}{}2a00000000000000",
            "01".repeat(32),
            "00".repeat(15),
            "00".repeat(15),
            "02".repeat(32),
            "03".repeat(32)
        ),
    );
    assert_eq!(variant("curve", "Message", "PrivateTrade")["tag"], 18);
}
