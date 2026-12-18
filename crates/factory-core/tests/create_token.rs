use curve_core::token_custody::{create_holding, holding_address, token, token_actor};
use factory_core::{Message, compute_definition_pda, handle};
use lee_core::{
    account::{AccountId, Actor},
    program::ReceiveInput,
};

fn creation() -> ReceiveInput {
    let receiver = Actor::new(AccountId::new([42; 32]), AccountId::new([7; 32]));
    ReceiveInput {
        receiver,
        from: None,
        grants: [receiver].into(),
        pre_state: vec![].into(),
        message: borsh::to_vec(&Message::CreateToken {
            token_salt: [3; 32],
            name: "BLUE".into(),
            total_supply: 12_000,
        })
        .unwrap(),
    }
}

#[test]
fn create_token_delivers_a_fixed_supply_to_the_creator_without_a_sale() {
    let mut input = creation();
    let creator = input.receiver.account_id;
    let program = input.receiver.program_account_id;
    let definition = compute_definition_pda(creator, program, [3; 32]);
    let response = handle(&input).unwrap();
    let [grant] = &response.sync_messages[..] else {
        panic!("expected initial holding request")
    };
    let holding = grant.to.account_id;
    assert_eq!(grant.to, token_actor(holding));
    let token::Message::LendInitialHoldingGrant { seed } =
        borsh::from_slice(&grant.message).unwrap()
    else {
        panic!("expected initial holding grant")
    };
    assert_eq!(holding, AccountId::for_public_pda(&program, &seed));
    assert!(grant.pda_seeds.contains(&seed));

    input.from = Some(grant.to);
    input.grants = [grant.to].into();
    input.message = borsh::to_vec(&token::InitialHoldingGrant { holding }).unwrap();
    input.pre_state = response.post_state.unwrap();
    let response = handle(&input).unwrap();
    assert!(response.post_state.unwrap().is_empty());
    let [issue, create, transfer] = &response.sync_messages[..] else {
        panic!("expected token creation and delivery")
    };
    assert_eq!(issue.to, token_actor(definition));
    assert!(issue.grants.contains(&grant.to));
    assert_eq!(
        issue.message,
        borsh::to_vec(&token::Message::NewDefinition {
            name: "BLUE".into(),
            total_supply: 12_000,
            mint_authority: None,
            holding,
        })
        .unwrap()
    );
    assert_eq!(*create, create_holding(creator, definition));
    assert_eq!(transfer.to, grant.to);
    assert!(transfer.pda_seeds.contains(&seed));
    assert_eq!(
        transfer.message,
        borsh::to_vec(&token::Message::Transfer {
            to: holding_address(creator, definition),
            amount: 12_000,
        })
        .unwrap()
    );
}
