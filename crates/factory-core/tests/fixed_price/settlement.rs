use super::*;

fn settlement_callback<T: borsh::BorshSerialize>(
    input: &ReceiveInput,
    response: &lee_core::program::Response,
    message: &T,
) -> ReceiveInput {
    ReceiveInput {
        receiver: input.receiver,
        from: Some(response.sync_messages.last().unwrap().to),
        grants: Default::default(),
        pre_state: response.post_state.clone().unwrap(),
        message: borsh::to_vec(message).unwrap(),
    }
}

#[test]
fn fixed_price_proceeds_require_creator_role_before_forwarding_to_the_bound_pool() {
    let (mut input, state) = completed();
    let current_creator = id(55);
    input.pre_state = borsh::to_vec(&state).unwrap().into();
    input.from = None;
    input.message = borsh::to_vec(&Message::WithdrawFactoryProceeds {
        creator: current_creator,
        now: 100,
    })
    .unwrap();
    let response = handle(&input).unwrap();
    assert_eq!(response.sync_messages.len(), 1);
    assert_eq!(
        response.sync_messages[0].to,
        Actor::new(current_creator, factory_core::AUTHORITY_PROGRAM_ACCOUNT_ID)
    );
    assert_eq!(
        borsh::from_slice::<lez_compat_core::authority::Message>(
            &response.sync_messages[0].message
        )
        .unwrap(),
        lez_compat_core::authority::Message::Check {
            role: state.creator_role_id,
            callback: input.receiver,
        }
    );
    assert_eq!(
        handle(&authorized(&input, &response, id(42))).err(),
        Some(Error::Unauthorized)
    );
    input = authorized(&input, &response, current_creator);
    let response = handle(&input).unwrap();
    assert_eq!(response.sync_messages.len(), 1);
    assert_eq!(
        borsh::from_slice::<lbp_core::Message>(&response.sync_messages[0].message).unwrap(),
        lbp_core::Message::ReadState
    );
    let pool = active_pool(&state, input.receiver);
    input = reply(&input, &response, borsh::to_vec(&pool).unwrap());
    let response = handle(&input).unwrap();
    let call = response.sync_messages.last().unwrap();
    assert_eq!(call.to, Actor::new(state.pool_id, state.lbp_program_id));
    assert_eq!(
        borsh::from_slice::<lbp_core::Message>(&call.message).unwrap(),
        lbp_core::Message::Settle {
            creator: current_creator
        }
    );
    assert_eq!(
        factory_core::FixedPriceLaunchState::decode(response.post_state.as_ref().unwrap())
            .unwrap()
            .settlement_progress,
        state.settlement_progress
    );
}

fn manual_pending(
    pool_proceeds: u128,
    remaining_inventory: u128,
) -> (
    ReceiveInput,
    lee_core::program::Response,
    factory_core::SettlementReceipt,
) {
    use factory_core::{SettlementProgress, SettlementReceipt};
    let (mut input, state) = completed();
    let mut pool = active_pool(&state, input.receiver);
    pool.remaining_inventory = remaining_inventory;
    pool.recorded_collateral = pool_proceeds;
    input.pre_state = borsh::to_vec(&state).unwrap().into();
    input.from = None;
    input.message = borsh::to_vec(&Message::WithdrawFactoryProceeds {
        creator: id(42),
        now: 0,
    })
    .unwrap();
    let response = handle(&input).unwrap();
    input = authorized(&input, &response, id(42));
    let response = handle(&input).unwrap();
    input = reply(&input, &response, borsh::to_vec(&pool).unwrap());
    let response = handle(&input).unwrap();
    let receipt = SettlementReceipt {
        factory: input.receiver,
        pool: Actor::new(state.pool_id, state.lbp_program_id),
        creator: id(42),
        eligible: factory_core::SettlementAmounts {
            launch_tokens: pool.remaining_inventory,
            collateral: pool.recorded_collateral,
        },
        progress: SettlementProgress::ManualComplete,
    };
    (input, response, receipt)
}

#[test]
fn manual_progress_changes_only_after_exact_pool_completion() {
    use factory_core::{SettlementProgress, SettlementReply};
    let (input, pending, receipt) = manual_pending(4, 797);
    let applied = settlement_callback(
        &input,
        &pending,
        &SettlementReply::Applied {
            receipt: receipt.clone(),
        },
    );
    let finalize = handle(&applied).unwrap();
    assert!(pending.events.is_empty());
    assert!(finalize.events.is_empty());
    assert_eq!(finalize.sync_messages.len(), 1);
    assert_eq!(
        factory_core::LbpLaunchState::decode(finalize.post_state.as_ref().unwrap())
            .unwrap()
            .settlement_progress,
        SettlementProgress::Unselected
    );
    assert_eq!(
        borsh::from_slice::<lbp_core::Message>(&finalize.sync_messages[0].message).unwrap(),
        lbp_core::Message::FinalizeSettlement {
            receipt_hash: receipt.hash()
        }
    );
    for (hash, progress) in [
        ([0; 32], receipt.progress),
        (receipt.hash(), SettlementProgress::Unselected),
    ] {
        let bad = settlement_callback(
            &input,
            &finalize,
            &SettlementReply::Completed {
                receipt_hash: hash,
                progress,
            },
        );
        assert_eq!(handle(&bad).err(), Some(Error::InvalidState));
    }
    let mut complete = settlement_callback(
        &input,
        &finalize,
        &SettlementReply::Completed {
            receipt_hash: receipt.hash(),
            progress: receipt.progress,
        },
    );
    complete.from = Some(Actor::new(receipt.pool.account_id, id(99)));
    assert_eq!(handle(&complete).err(), Some(Error::Unauthorized));
    complete.from = Some(receipt.pool);
    let response = handle(&complete).unwrap();
    assert!(response.sync_messages.is_empty());
    assert!(response.events.is_empty());
    let state =
        factory_core::LbpLaunchState::decode(response.post_state.as_ref().unwrap()).unwrap();
    assert_eq!(
        state.settlement_progress,
        SettlementProgress::ManualComplete
    );
    let mut retry = complete.clone();
    retry.pre_state = response.post_state.unwrap();
    retry.from = None;
    retry.message = borsh::to_vec(&Message::WithdrawFactoryProceeds {
        creator: id(42),
        now: 0,
    })
    .unwrap();
    let auth = handle(&retry).unwrap();
    assert_eq!(
        auth.sync_messages[0].to,
        Actor::new(id(42), factory_core::AUTHORITY_PROGRAM_ACCOUNT_ID)
    );
    retry = authorized(&retry, &auth, id(42));
    let read = handle(&retry).unwrap();
    let mut pool = active_pool(&state, retry.receiver);
    pool.recorded_collateral = 0;
    pool.accrued_fees = 0;
    pool.settlement_progress = state.settlement_progress;
    retry = reply(&retry, &read, borsh::to_vec(&pool).unwrap());
    let noop = handle(&retry).unwrap();
    assert!(noop.events.is_empty());
    assert!(noop.sync_messages.is_empty());
    assert_eq!(noop.validity.timestamps.start(), Some(200_000));
}

#[test]
fn manual_applied_rejects_every_changed_receipt_binding_and_reentry() {
    use factory_core::{SettlementProgress, SettlementReply};
    let (input, response, receipt) = manual_pending(4, 797);
    for case in 0..8 {
        let mut changed = receipt.clone();
        match case {
            0 => changed.factory.program_account_id = id(99),
            1 => changed.pool.account_id = id(99),
            2 => changed.factory.account_id = id(99),
            3 => changed.creator = id(99),
            4 => changed.eligible.launch_tokens = 1,
            5 => changed.eligible.collateral += 1,
            6 => changed.progress = SettlementProgress::Unselected,
            _ => changed.pool.program_account_id = id(99),
        }
        let next = settlement_callback(
            &input,
            &response,
            &SettlementReply::Applied { receipt: changed },
        );
        assert_eq!(
            handle(&next).err(),
            Some(Error::InvalidState),
            "case {case}"
        );
    }
    let mut next = settlement_callback(&input, &response, &SettlementReply::Applied { receipt });
    next.from = Some(Actor::new(next.from.unwrap().account_id, id(99)));
    assert_eq!(handle(&next).err(), Some(Error::Unauthorized));
    next.from = Some(response.sync_messages.last().unwrap().to);
    next.message = borsh::to_vec(&Message::ReadState).unwrap();
    assert_eq!(handle(&next).err(), Some(Error::InvalidMessage));
}

#[test]
fn fixed_zero_manual_completion_is_final() {
    use factory_core::{SettlementProgress, SettlementReply};
    let (input, pending, receipt) = manual_pending(0, 0);
    assert_eq!(receipt.progress, SettlementProgress::ManualComplete);
    let applied = settlement_callback(
        &input,
        &pending,
        &SettlementReply::Applied {
            receipt: receipt.clone(),
        },
    );
    let finalize = handle(&applied).unwrap();
    assert!(pending.events.is_empty());
    assert!(finalize.events.is_empty());
    let completed = settlement_callback(
        &input,
        &finalize,
        &SettlementReply::Completed {
            receipt_hash: receipt.hash(),
            progress: receipt.progress,
        },
    );
    let response = handle(&completed).unwrap();
    assert!(response.events.is_empty());
    assert_eq!(
        factory_core::LbpLaunchState::decode(response.post_state.as_ref().unwrap())
            .unwrap()
            .settlement_progress,
        SettlementProgress::ManualComplete
    );
}

#[test]
fn fixed_settlement_rejects_stale_progress_and_immutable_pool_terms() {
    let (mut input, state) = completed();
    let original = active_pool(&state, input.receiver);
    for case in 0..7 {
        let mut pool = original.clone();
        match case {
            0 => pool.settlement_progress = factory_core::SettlementProgress::ManualComplete,
            1 => pool.creator_fee_bps += 1,
            2 => pool.factory_program_id = id(99),
            3 => pool.start_timestamp += 1,
            4 => pool.namespace_program_id = id(99),
            5 => pool.sale_inventory += 1,
            _ => pool.trade_mode = factory_core::TradeMode::BuyAndSell,
        }
        input.pre_state = borsh::to_vec(&state).unwrap().into();
        input.from = None;
        input.message = borsh::to_vec(&Message::WithdrawFactoryProceeds {
            creator: id(42),
            now: 0,
        })
        .unwrap();
        let response = handle(&input).unwrap();
        input = authorized(&input, &response, id(42));
        let response = handle(&input).unwrap();
        input = reply(&input, &response, borsh::to_vec(&pool).unwrap());
        assert_eq!(
            handle(&input).err(),
            Some(if case == 1 || case == 6 {
                Error::InvalidCustody
            } else {
                Error::InvalidState
            })
        );
    }
}

#[test]
fn anyone_can_collect_fees_only_for_the_saved_creator_fee_recipient() {
    let (mut input, mut state) = completed();
    state.creator_fee_bps = 125;
    state.creator_fee_recipient = id(73);
    let mut pool = active_pool(&state, input.receiver);
    pool.accrued_creator_fees = 2;
    input.pre_state = borsh::to_vec(&state).unwrap().into();
    input.from = None;
    input.grants = Default::default();
    input.message = borsh::to_vec(&Message::CollectFees {
        namespace: state.namespace,
        namespace_program: state.namespace_program_id,
        sales: vec![input.receiver.account_id],
    })
    .unwrap();
    let read = handle(&input).unwrap();
    let collect = handle(&reply(&input, &read, borsh::to_vec(&pool).unwrap())).unwrap();
    let [call] = collect.sync_messages.as_slice() else {
        panic!("expected one pool collection")
    };
    assert_eq!(call.to, Actor::new(state.pool_id, state.lbp_program_id));
    assert_eq!(
        borsh::from_slice::<lbp_core::Message>(&call.message).unwrap(),
        lbp_core::Message::CollectFees
    );
    pool.creator_fee_recipient = id(74);
    assert_eq!(
        handle(&reply(&input, &read, borsh::to_vec(&pool).unwrap())).err(),
        Some(Error::InvalidCustody)
    );
}
