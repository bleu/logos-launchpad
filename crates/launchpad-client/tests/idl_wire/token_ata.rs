use super::*;
use curve_core::token_custody::{ata, token};
use lee::AccountId;
use lee_core::program::PdaSeed;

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
