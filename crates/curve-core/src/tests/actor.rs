use super::fixture::{
    HOLDER, NS, PROGRAM, TOKEN0, TOKEN1, call, create_message, handle, namespace, pool_id,
    pool_state, reply_to, start, token_reply,
};
use crate::{
    AUTHORITY_PROGRAM_ACCOUNT_ID, Config, Message, TOKEN_PROGRAM_ACCOUNT_ID,
    token_custody::{
        holding_address,
        token::{TokenHolding, TokenState},
        token_actor,
    },
};
use lee_core::account::{AccountId, Actor, ActorState};
use lee_core::program::{ReceiveInput, StateReply};

#[test]
fn pool_read_replies_with_canonical_state_to_the_requesting_actor() {
    let state = pool_state();
    let response = start(&state, Message::ReadState).unwrap();
    assert!(response.post_state.is_none());
    assert_eq!(response.sync_messages.len(), 1);
    let reply = &response.sync_messages[0];
    assert_eq!(reply.to, Actor::new(HOLDER, PROGRAM));
    assert_eq!(
        borsh::from_slice::<StateReply>(&reply.message)
            .unwrap()
            .state,
        borsh::to_vec(&state).unwrap().into()
    );
    let foreign = call(
        AccountId::new([71; 32]),
        borsh::to_vec(&state).unwrap().into(),
        Some(Actor::new(HOLDER, PROGRAM)),
        Message::ReadState,
    );
    assert!(matches!(handle(&foreign), Err(crate::Error::WrongAccount)));
}

#[test]
fn namespace_and_vault_replies_require_the_exact_account_and_program() {
    let state = pool_state();
    let response = start(
        &state,
        Message::SwapExactInput {
            amount_in: 250,
            min_amount_out: 0,
            token_in: TOKEN0,
            membership: None,
            now: 1,
        },
    )
    .unwrap();
    let query = &response.sync_messages[0];
    let pending = response.post_state.unwrap();
    let bytes = borsh::to_vec(&StateReply { state: namespace() }).unwrap();
    for origin in [
        Actor::new(query.to.account_id, AccountId::new([77; 32])),
        Actor::new(AccountId::new([78; 32]), query.to.program_account_id),
    ] {
        assert!(matches!(
            handle(&ReceiveInput {
                receiver: Actor::new(pool_id(), PROGRAM),
                from: Some(origin),
                grants: Default::default(),
                pre_state: pending.clone(),
                message: bytes.clone()
            }),
            Err(crate::Error::Unauthorized)
        ));
    }
    let mut foreign = Config::decode(&namespace()).unwrap();
    foreign.namespace = AccountId::new([79; 32]);
    assert!(matches!(
        reply_to(
            pending.clone(),
            query,
            borsh::to_vec(&StateReply {
                state: borsh::to_vec(&foreign).unwrap().into()
            })
            .unwrap()
        ),
        Err(crate::Error::WrongAccount)
    ));
    let response = reply_to(pending, query, bytes).unwrap();
    let vault_query = &response.sync_messages[0];
    assert_eq!(
        vault_query.to,
        token_actor(holding_address(pool_id(), TOKEN0))
    );
    let pending = response.post_state.unwrap();
    let wrong_definition = TokenState::Holding(TokenHolding {
        definition_id: TOKEN1,
        balance: 10000,
    });
    let malformed = borsh::to_vec(&StateReply {
        state: vec![0xff].into(),
    })
    .unwrap();
    assert!(matches!(
        handle(&ReceiveInput {
            receiver: Actor::new(pool_id(), PROGRAM),
            from: Some(Actor::new(
                vault_query.to.account_id,
                TOKEN_PROGRAM_ACCOUNT_ID
            )),
            grants: Default::default(),
            pre_state: pending.clone(),
            message: malformed.clone(),
        }),
        Err(crate::Error::Unauthorized)
    ));
    for bytes in [malformed, token_reply(wrong_definition)] {
        assert!(matches!(
            reply_to(pending.clone(), vault_query, bytes),
            Err(crate::Error::InvalidToken)
        ));
    }
}

#[test]
fn execute_only_forwards_authorized_trades_and_the_trader_ata_grant() {
    let token_owner = crate::token_custody::ata_actor(HOLDER);
    for instruction in [
        Message::SwapExactInput {
            amount_in: 1,
            min_amount_out: 0,
            token_in: TOKEN1,
            membership: None,
            now: 1,
        },
        Message::SwapExactOutput {
            amount_out: 1,
            max_amount_in: 1,
            token_in: TOKEN1,
            membership: None,
            now: 1,
        },
        Message::SellExactOutput {
            amount_out: 1,
            max_amount_in: 1,
            now: 1,
        },
    ] {
        let mut request = call(
            HOLDER,
            ActorState::empty(),
            None,
            Message::Execute {
                pool: pool_id(),
                instruction: Box::new(instruction.clone()),
            },
        );
        request.grants = [
            token_owner,
            Actor::new(HOLDER, AUTHORITY_PROGRAM_ACCOUNT_ID),
            Actor::new(NS, TOKEN_PROGRAM_ACCOUNT_ID),
        ]
        .into();
        assert!(matches!(handle(&request), Err(crate::Error::Unauthorized)));
        request.grants.insert(request.receiver);
        let forward = handle(&request).unwrap().sync_messages.remove(0);
        assert_eq!(forward.to, Actor::new(pool_id(), PROGRAM));
        assert_eq!(forward.grants, [token_owner].into());
        assert!(forward.pda_seeds.is_empty());
        assert_eq!(
            borsh::from_slice::<Message>(&forward.message).unwrap(),
            instruction
        );
    }
}

#[test]
fn execute_rejects_setup_and_controls_even_with_a_signer() {
    for instruction in [
        create_message(),
        Message::ActivatePool { now: 1 },
        Message::SetPaused { paused: true },
        Message::WithdrawReserves { now: 42 },
        Message::SetFrozen {
            namespace: NS,
            frozen: true,
        },
        Message::CollectFees,
    ] {
        let mut request = call(
            HOLDER,
            ActorState::empty(),
            None,
            Message::Execute {
                pool: pool_id(),
                instruction: Box::new(instruction),
            },
        );
        request.grants.insert(request.receiver);
        assert!(matches!(handle(&request), Err(crate::Error::Unauthorized)));
    }
}
