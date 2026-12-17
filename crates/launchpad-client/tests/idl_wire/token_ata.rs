use super::*;
use curve_core::token_custody::{ata, token};
use lee::AccountId;
use lee_core::program::PdaSeed;

#[test]
fn create_token_encodes_a_separate_salt_name_and_supply() {
    assert_wire(
        factory_core::Message::CreateToken {
            token_salt: [3; 32],
            name: "BLUE".into(),
            total_supply: 1_200,
        },
        &format!(
            "10{}04000000424c5545b004{}",
            "03".repeat(32),
            "00".repeat(14)
        ),
    );
    assert_eq!(
        variant("factory", "Message", "CreateToken"),
        json!({"tag":16,"name":"CreateToken","fields":[
            {"name":"token_salt","type":"[u8;32]"},
            {"name":"name","type":"String"},
            {"name":"total_supply","type":"u128"}
        ]})
    );
}

#[test]
fn initial_holding_grant_follows_the_upstream_token_messages() {
    assert_wire(token::Message::ReadState, "06");
    assert_wire(
        token::Message::LendInitialHoldingGrant {
            seed: PdaSeed::new([3; 32]),
        },
        &format!("07{}", "03".repeat(32)),
    );
    assert_wire(
        token::InitialHoldingGrant {
            holding: AccountId::new([4; 32]),
        },
        &"04".repeat(32),
    );
    assert_eq!(
        variant("token", "Message", "LendInitialHoldingGrant"),
        json!({"tag":7,"name":"LendInitialHoldingGrant","fields":[{"name":"seed","type":"PdaSeed"}]})
    );
}

#[test]
fn token_transfer_encodes_the_destination_holding_before_the_amount() {
    assert_wire(
        token::Message::Transfer {
            to: AccountId::new([0xab; 32]),
            amount: 0x100f_0e0d_0c0b_0a09_0807_0605_0403_0201,
        },
        &format!("02{}0102030405060708090a0b0c0d0e0f10", "ab".repeat(32)),
    );
    assert_eq!(
        variant("token", "Message", "Transfer"),
        json!({"tag":2,"name":"Transfer","fields":[
            {"name":"to","type":"AccountId"},
            {"name":"amount","type":"u128"}
        ]})
    );
}

#[test]
fn ata_transfer_names_the_destination_holding_and_token_program() {
    assert_wire(
        ata::Message::Transfer {
            token_program_id: AccountId::new([1; 32]),
            definition: AccountId::new([2; 32]),
            to: AccountId::new([3; 32]),
            amount: 5,
        },
        &format!(
            "01{}{}{}05{}",
            "01".repeat(32),
            "02".repeat(32),
            "03".repeat(32),
            "00".repeat(15)
        ),
    );
    assert_eq!(
        variant("ata", "Message", "Transfer"),
        json!({"tag":1,"name":"Transfer","fields":[
            {"name":"token_program_id","type":"AccountId"},
            {"name":"definition","type":"AccountId"},
            {"name":"to","type":"AccountId"},
            {"name":"amount","type":"u128"}
        ]})
    );
}
