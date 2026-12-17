use super::fixture::{
    FACTORY, FACTORY_SEED, HOLDER, NS, PROGRAM, TOKEN0, TOKEN1, answer_reads, call, create_message,
    create_request, handle, namespace, owner, pool_id, pool_state, start,
};
use crate::{
    Message, PoolAccount, compute_config_pda,
    token_custody::{ATA_PROGRAM_ACCOUNT_ID, TOKEN_PROGRAM_ACCOUNT_ID, ata},
};
use lee_core::account::{AccountId, Actor, ActorState};
use lee_core::program::{PdaSeed, ReceiveInput};

#[test]
fn standalone_signer_cannot_prepare_a_curve_pool() {
    for receiver in [owner(), pool_id()] {
        let mut signed = call(receiver, ActorState::empty(), None, create_message());
        signed.grants.insert(signed.receiver);
        assert!(matches!(handle(&signed), Err(crate::Error::Unauthorized)));
    }
}

#[test]
fn preparation_initializes_both_holdings_without_funding() {
    for amount in [0, 800] {
        let mut message = create_message();
        if let Message::CreatePool {
            token0_amount,
            token1_amount,
            ..
        } = &mut message
        {
            *token0_amount = amount;
            *token1_amount = 0;
        }
        let response = handle(&create_request(message)).unwrap();
        let response = answer_reads(response, &pool_state(), namespace(), [0, 0]).unwrap();
        assert_eq!(response.sync_messages.len(), 2);
        for (call, definition) in response.sync_messages.iter().zip([TOKEN0, TOKEN1]) {
            assert_eq!(
                call.to,
                Actor::new(ATA_PROGRAM_ACCOUNT_ID, ATA_PROGRAM_ACCOUNT_ID)
            );
            assert!(call.grants.is_empty());
            assert_eq!(
                borsh::from_slice::<ata::Message>(&call.message).unwrap(),
                ata::Message::Create {
                    token_program_id: TOKEN_PROGRAM_ACCOUNT_ID,
                    owner: pool_id(),
                    definition,
                },
            );
        }
        let state = PoolAccount::decode(&response.post_state.unwrap()).unwrap();
        assert!(!state.funded);
        assert_eq!(
            (state.pool.real_reserve0, state.pool.real_reserve1),
            (amount, 0)
        );
        assert_eq!(state.owner, owner());
        assert_eq!(state.owner_program, (FACTORY, FACTORY_SEED));
    }
}

#[test]
fn creation_rejects_invalid_bounds_sides_tokens_and_existing_state() {
    let message = create_message();
    let mut cases = vec![];
    for field in 0..5 {
        let mut invalid = message.clone();
        if let Message::CreatePool {
            token0_amount,
            virtual_reserve0,
            allowed_input_token,
            close_on_depletion,
            token1_definition_id,
            ..
        } = &mut invalid
        {
            match field {
                0 => {
                    *token0_amount = 0;
                    *close_on_depletion = Some(0);
                }
                1 => *virtual_reserve0 = 0,
                2 => *allowed_input_token = Some(2),
                3 => *close_on_depletion = Some(2),
                _ => *token1_definition_id = TOKEN0,
            }
        }
        cases.push(invalid);
    }
    for invalid in cases {
        assert!(
            handle(&call(
                pool_id(),
                ActorState::empty(),
                Some(Actor::new(owner(), PROGRAM)),
                invalid
            ))
            .is_err()
        );
    }
    assert!(matches!(
        start(&pool_state(), message.clone()),
        Err(crate::Error::AlreadyInitialized)
    ));
    assert!(matches!(
        handle(&call(
            AccountId::new([77; 32]),
            ActorState::empty(),
            Some(Actor::new(owner(), PROGRAM)),
            message
        )),
        Err(crate::Error::WrongAccount)
    ));
}

#[test]
fn prepared_pool_cannot_trade_or_settle_until_funding_and_activates_only_once() {
    let message = create_message();
    let created = handle(&create_request(message)).unwrap();
    let response = answer_reads(created, &pool_state(), namespace(), [0, 0]).unwrap();
    let state = PoolAccount::decode(&response.post_state.unwrap()).unwrap();
    assert!(!state.funded);
    assert_eq!(response.sync_messages.len(), 2);
    for message in [
        Message::SetPaused { paused: true },
        Message::WithdrawReserves { now: 42 },
        Message::CollectFees,
    ] {
        assert!(matches!(
            start(&state, message),
            Err(crate::Error::PendingFunding)
        ));
    }
    assert!(matches!(
        answer_reads(
            start(
                &state,
                Message::SwapExactInput {
                    amount_in: 1,
                    min_amount_out: 0,
                    token_in: TOKEN1,
                    membership: None,
                    now: 1
                }
            )
            .unwrap(),
            &state,
            namespace(),
            [800, 25]
        ),
        Err(crate::Error::PendingFunding)
    ));
    for balances in [[799, 25], [800, 24]] {
        assert!(matches!(
            answer_reads(
                start(&state, Message::ActivatePool { now: 1 }).unwrap(),
                &state,
                namespace(),
                balances
            ),
            Err(crate::Error::Underfunded)
        ));
    }
    let activated = answer_reads(
        start(&state, Message::ActivatePool { now: 1 }).unwrap(),
        &state,
        namespace(),
        [800, 25],
    )
    .unwrap();
    assert!(activated.sync_messages.is_empty());
    let funded = PoolAccount::decode(&activated.post_state.unwrap()).unwrap();
    assert!(funded.funded);
    assert_eq!(funded.pool.close_timestamp, Some(42));
    assert!(matches!(
        start(&funded, Message::ActivatePool { now: 2 }),
        Err(crate::Error::AlreadyInitialized)
    ));
}

#[test]
fn factory_creation_rejects_policy_for_another_namespace() {
    let mut message = create_message();
    if let Message::CreatePool { buy_policy, .. } = &mut message {
        *buy_policy = crate::BuyPolicy::Allowlist(crate::AllowlistPolicy {
            version: 1,
            namespace: [99; 32],
            sale_policy_id: *pool_id().value(),
            root: [8; 32],
        });
    }
    assert!(matches!(
        handle(&create_request(message)),
        Err(crate::Error::InvalidPool)
    ));
}

#[test]
fn creation_relay_requires_the_pinned_factory_and_exact_grant() {
    let message = create_message();
    let mut request = call(
        owner(),
        ActorState::empty(),
        Some(Actor::new(owner(), FACTORY)),
        message.clone(),
    );
    let alternate = AccountId::new([61; 32]);
    let alternate_owner = AccountId::for_public_pda(&alternate, &PdaSeed::new(FACTORY_SEED));
    for sender in [Actor::new(owner(), PROGRAM), Actor::new(HOLDER, FACTORY)] {
        let mut wrong = request.clone();
        wrong.from = Some(sender);
        wrong.grants.insert(request.receiver);
        assert!(matches!(handle(&wrong), Err(crate::Error::Unauthorized)));
    }
    let mut other_factory = call(
        alternate_owner,
        ActorState::empty(),
        Some(Actor::new(alternate_owner, alternate)),
        message.clone(),
    );
    other_factory.grants.insert(other_factory.receiver);
    assert!(matches!(
        handle(&other_factory),
        Err(crate::Error::Unauthorized)
    ));

    request.grants.insert(request.from.unwrap());
    assert!(matches!(handle(&request), Err(crate::Error::Unauthorized)));
    request.grants.insert(request.receiver);
    let forwarded = handle(&request).unwrap();
    assert!(forwarded.post_state.is_none());
    assert_eq!(forwarded.sync_messages.len(), 1);
    let forwarded = &forwarded.sync_messages[0];
    assert_eq!(forwarded.to, Actor::new(pool_id(), PROGRAM));
    assert_eq!(
        borsh::from_slice::<Message>(&forwarded.message).unwrap(),
        message
    );
    assert_eq!(
        forwarded.pda_seeds,
        [crate::compute_pool_pda_seed(NS, TOKEN0, TOKEN1, owner())].into()
    );
    assert!(forwarded.grants.is_empty());
    let mut next = ReceiveInput {
        receiver: forwarded.to,
        pre_state: ActorState::empty(),
        from: request.from,
        grants: [forwarded.to].into(),
        message: forwarded.message.clone(),
    };
    assert!(matches!(handle(&next), Err(crate::Error::Unauthorized)));
    next.from = Some(request.receiver);
    let pending = handle(&next).unwrap();
    assert_eq!(
        pending.sync_messages[0].to,
        Actor::new(compute_config_pda(NS, PROGRAM), PROGRAM)
    );
}

#[test]
fn pool_preparation_does_not_set_an_inclusion_deadline() {
    let pending = handle(&create_request(create_message())).unwrap();
    let response = answer_reads(pending, &pool_state(), namespace(), [0, 0]).unwrap();
    assert_eq!(response.validity.timestamps.start(), None);
    assert_eq!(response.validity.timestamps.end(), None);
}

#[test]
fn activation_binds_open_and_expired_branches_to_inclusion_time() {
    let mut state = pool_state();
    state.funded = false;
    for now in [0, 42] {
        let response = answer_reads(
            start(&state, Message::ActivatePool { now }).unwrap(),
            &state,
            namespace(),
            [state.pool.real_reserve0, state.pool.real_reserve1],
        )
        .unwrap();
        let window = response.validity.timestamps;
        if now < 42 {
            assert_eq!((window.start(), window.end()), (None, Some(42_000)));
            assert!(window.is_valid_for(41_999));
            assert!(!window.is_valid_for(42_000));
        } else {
            assert_eq!((window.start(), window.end()), (Some(42_000), None));
            assert!(!window.is_valid_for(41_999));
            assert!(window.is_valid_for(42_000));
        }
        let funded = PoolAccount::decode(&response.post_state.unwrap()).unwrap();
        assert_eq!(funded.pool.close_timestamp, Some(42));
        assert_eq!(
            funded.pool.effective_lifecycle(42),
            pool::PoolLifecycle::Closed
        );
        assert!(
            answer_reads(
                start(
                    &funded,
                    Message::SwapExactInput {
                        amount_in: 28,
                        min_amount_out: 0,
                        token_in: TOKEN1,
                        membership: None,
                        now: 42
                    }
                )
                .unwrap(),
                &funded,
                namespace(),
                [800, 100]
            )
            .is_err()
        );
        if now == 0 {
            let swap = answer_reads(
                start(
                    &funded,
                    Message::SwapExactInput {
                        amount_in: 28,
                        min_amount_out: 0,
                        token_in: TOKEN1,
                        membership: None,
                        now: 1,
                    },
                )
                .unwrap(),
                &funded,
                namespace(),
                [800, 100],
            )
            .unwrap();
            assert_eq!(swap.validity.timestamps.start(), None);
            assert_eq!(swap.validity.timestamps.end(), Some(42_000));
        }
        let withdrawn = answer_reads(
            start(&funded, Message::WithdrawReserves { now: 42 }).unwrap(),
            &funded,
            namespace(),
            [800, 100],
        )
        .unwrap();
        assert_eq!(
            PoolAccount::decode(&withdrawn.post_state.unwrap())
                .unwrap()
                .pool
                .lifecycle,
            pool::PoolLifecycle::Withdrawn
        );
    }
}

#[test]
fn controls_survive_deferred_creation_and_activation() {
    for (pause, early_close) in [
        (
            crate::PausePolicy::Disabled,
            crate::EarlyClosePolicy::default(),
        ),
        (
            crate::PausePolicy::AuthorityControlled,
            crate::EarlyClosePolicy::CreatorControlled,
        ),
    ] {
        let mut message = create_message();
        if let Message::CreatePool {
            pause_policy,
            early_close_policy,
            ..
        } = &mut message
        {
            *pause_policy = pause;
            *early_close_policy = early_close;
        }
        let created = handle(&create_request(message)).unwrap();
        let created = answer_reads(created, &pool_state(), namespace(), [0, 0]).unwrap();
        let state = PoolAccount::decode(&created.post_state.unwrap()).unwrap();
        assert_eq!(state.trade_control, crate::TradeControl::new(pause));
        assert_eq!(
            state.early_close,
            crate::EarlyCloseControl::new(early_close)
        );
        let activated = answer_reads(
            start(&state, Message::ActivatePool { now: 1 }).unwrap(),
            &state,
            namespace(),
            [state.pool.real_reserve0, state.pool.real_reserve1],
        )
        .unwrap();
        let activated = PoolAccount::decode(&activated.post_state.unwrap()).unwrap();
        assert_eq!(activated.trade_control, state.trade_control);
        assert_eq!(activated.early_close, state.early_close);
    }
}

#[test]
fn factory_creation_checks_ending_combinations_before_reads() {
    for ending in [
        crate::EndingPolicy::Manual,
        crate::EndingPolicy::Scheduled,
        crate::EndingPolicy::Depletion,
        crate::EndingPolicy::Either,
    ] {
        for end in [None, Some(42)] {
            for side in [None, Some(0), Some(1)] {
                let valid = match ending {
                    crate::EndingPolicy::Manual => false,
                    crate::EndingPolicy::Scheduled => end.is_some() && side.is_none(),
                    crate::EndingPolicy::Depletion => end.is_none() && side.is_some(),
                    crate::EndingPolicy::Either => end.is_some() && side.is_some(),
                };
                let mut message = create_message();
                if let Message::CreatePool {
                    ending_policy,
                    close_timestamp,
                    close_on_depletion,
                    ..
                } = &mut message
                {
                    *ending_policy = ending;
                    *close_timestamp = end;
                    *close_on_depletion = side;
                }
                let result = handle(&create_request(message));
                if valid {
                    let created =
                        answer_reads(result.unwrap(), &pool_state(), namespace(), [0, 0]).unwrap();
                    let state = PoolAccount::decode(&created.post_state.unwrap()).unwrap();
                    let activated = answer_reads(
                        start(&state, Message::ActivatePool { now: 1 }).unwrap(),
                        &state,
                        namespace(),
                        [state.pool.real_reserve0, state.pool.real_reserve1],
                    )
                    .unwrap();
                    let state = PoolAccount::decode(&activated.post_state.unwrap()).unwrap();
                    assert_eq!(state.pool.ending_policy, ending);
                    assert_eq!(state.pool.close_timestamp, end);
                    assert_eq!(
                        state.pool.close_on_depletion,
                        crate::pool_create::side(side).unwrap()
                    );
                } else {
                    assert!(matches!(result, Err(crate::Error::InvalidPool)));
                }
            }
        }
    }
}

#[test]
fn pending_creation_rejects_policy_terms_that_differ_from_saved_state() {
    let mut message = create_message();
    if let Message::CreatePool { ending_policy, .. } = &mut message {
        *ending_policy = crate::EndingPolicy::Either;
    }
    let pending = crate::dispatch::Pending::new(pool_state(), message, HOLDER, vec![]);
    assert!(matches!(
        pending.advance(Actor::new(pool_id(), PROGRAM)),
        Err(crate::Error::InvalidPool)
    ));
}

#[test]
fn creation_rejects_timestamp_conversion_overflow_even_before_deferred_funding() {
    let mut message = create_message();
    if let Message::CreatePool {
        close_timestamp, ..
    } = &mut message
    {
        *close_timestamp = Some(u64::MAX / 1000 + 1);
    }
    assert!(matches!(
        handle(&call(
            pool_id(),
            ActorState::empty(),
            Some(Actor::new(owner(), PROGRAM)),
            message
        )),
        Err(crate::Error::Arithmetic)
    ));
    let mut state = pool_state();
    state.funded = false;
    state.pool.close_timestamp = Some(u64::MAX / 1000 + 1);
    assert!(matches!(
        answer_reads(
            start(&state, Message::ActivatePool { now: 1 }).unwrap(),
            &state,
            namespace(),
            [800, 100]
        ),
        Err(crate::Error::Arithmetic)
    ));
}

#[test]
fn creator_fee_is_immutable_through_factory_creation_and_activation() {
    for rate in [0, 125, 9999] {
        let mut message = create_message();
        if let Message::CreatePool {
            creator_fee_bps,
            creator_fee_recipient,
            ..
        } = &mut message
        {
            *creator_fee_recipient = HOLDER;
            *creator_fee_bps = rate;
        }
        let created = handle(&create_request(message.clone())).unwrap();
        let created = answer_reads(created, &pool_state(), namespace(), [0, 0]).unwrap();
        let state = PoolAccount::decode(created.post_state.as_ref().unwrap()).unwrap();
        assert_eq!(state.pool.creator_fee_bps, rate);
        assert_eq!(state.creator_fee_recipient, HOLDER);
        assert_eq!(state.pool.initial_k, 100_000);
        let activated = answer_reads(
            start(&state, Message::ActivatePool { now: 1 }).unwrap(),
            &state,
            namespace(),
            [state.pool.real_reserve0, state.pool.real_reserve1],
        )
        .unwrap();
        assert_eq!(
            PoolAccount::decode(activated.post_state.as_ref().unwrap())
                .unwrap()
                .pool
                .creator_fee_bps,
            rate
        );
        let mut forged = state;
        forged.pool.creator_fee_bps = if rate == 0 { 1 } else { 0 };
        let pending = crate::dispatch::Pending::new(forged, message, owner(), vec![]);
        assert!(matches!(
            pending.advance(Actor::new(pool_id(), PROGRAM)),
            Err(crate::Error::InvalidPool)
        ));
    }
    let mut message = create_message();
    if let Message::CreatePool {
        creator_fee_bps, ..
    } = &mut message
    {
        *creator_fee_bps = 10_000;
    }
    assert!(matches!(
        handle(&call(
            pool_id(),
            ActorState::empty(),
            Some(Actor::new(owner(), PROGRAM)),
            message
        )),
        Err(crate::Error::InvalidPool)
    ));
}

#[test]
fn creation_rejects_missing_or_pool_creator_fee_recipient() {
    for recipient in [AccountId::default(), pool_id()] {
        let mut message = create_message();
        if let Message::CreatePool {
            creator_fee_bps,
            creator_fee_recipient,
            ..
        } = &mut message
        {
            *creator_fee_bps = 100;
            *creator_fee_recipient = recipient;
        }
        assert!(matches!(
            handle(&create_request(message)),
            Err(crate::Error::InvalidPool)
        ));
    }
}
