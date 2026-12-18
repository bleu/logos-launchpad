use super::*;

#[test]
fn fixed_price_payout_commands_cannot_release_weighted_sale_funds() {
    let (mut input, response, _) = deposited(CreatorAllocationRelease::AfterEnd);
    let mut state = LbpLaunchState::decode(response.post_state.as_ref().unwrap()).unwrap();
    state.creation_stage = LbpCreationStage::Complete;
    input.pre_state = borsh::to_vec(&state).unwrap().into();
    for message in [
        Message::WithdrawFactoryProceeds {
            creator: id(42),
            now: 300,
        },
        Message::ClaimCreatorAllocation {
            creator: id(42),
            now: 300,
        },
    ] {
        input.message = borsh::to_vec(&message).unwrap();
        assert_eq!(handle(&input).err(), Some(Error::InvalidState));
    }
}

fn weighted_callback<T: borsh::BorshSerialize>(
    input: &ReceiveInput,
    response: &Response,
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
fn weighted_no_buyer_manual_completion_pays_inventory_and_seed_once() {
    weighted_manual_completion(false);
}

#[test]
fn weighted_early_close_allows_separate_payout_before_start_and_safe_retry() {
    weighted_manual_completion(true);
}

fn weighted_manual_completion(early_close: bool) {
    use factory_core::{EarlyClosePolicy, SettlementProgress, SettlementReceipt, SettlementReply};
    let mut terms = inputs();
    if early_close {
        terms.early_close_policy = EarlyClosePolicy::CreatorControlled;
    }
    let (mut input, prepared, bytes, _) = prepared_with_terms(terms);
    let mut state = LbpLaunchState::decode(prepared.post_state.as_ref().unwrap()).unwrap();
    state.creation_stage = LbpCreationStage::Complete;
    let mut pool = lbp_core::PoolAccount::decode(&bytes).unwrap();
    pool.funded = true;
    pool.recorded_collateral = 100;
    if early_close {
        let closed = lbp_control_forwarding::close_early(input.receiver, &state, &pool).unwrap();
        assert!(closed.validity.timestamps.is_valid_for(100_000));
        assert!(!closed.validity.timestamps.is_valid_for(300_000));
        assert!(closed.sync_messages.is_empty());
        let saved = lbp_core::PoolAccount::decode(closed.post_state.as_ref().unwrap()).unwrap();
        assert_eq!(saved.remaining_inventory, 800);
        assert_eq!(saved.recorded_collateral, 100);
        pool = saved;
    }
    let expected_start = if early_close { None } else { Some(300_000) };
    input.pre_state = borsh::to_vec(&state).unwrap().into();
    input.from = None;
    input.message = borsh::to_vec(&Message::WithdrawWeightedProceeds { creator: id(42) }).unwrap();
    let response = handle(&input).unwrap();
    input = weighted_authorized(&input, &response);
    let response = handle(&input).unwrap();
    input = reply(&input, &response, borsh::to_vec(&pool).unwrap());
    let pending = handle(&input).unwrap();
    assert_eq!(pending.validity.timestamps.start(), expected_start);
    assert_eq!(
        pending.validity.timestamps.is_valid_for(100_000),
        early_close
    );
    let receipt = SettlementReceipt {
        factory: input.receiver,
        pool: Actor::new(state.pool_id, state.lbp_program_id),
        creator: id(42),
        eligible: factory_core::SettlementAmounts {
            launch_tokens: 800,
            collateral: 100,
        },
        progress: SettlementProgress::ManualComplete,
    };
    input = weighted_callback(
        &input,
        &pending,
        &SettlementReply::Applied {
            receipt: receipt.clone(),
        },
    );
    let finalize = handle(&input).unwrap();
    assert!(finalize.events.is_empty());
    assert_eq!(
        LbpLaunchState::decode(finalize.post_state.as_ref().unwrap())
            .unwrap()
            .settlement_progress,
        SettlementProgress::Unselected
    );
    input = weighted_callback(
        &input,
        &finalize,
        &SettlementReply::Completed {
            receipt_hash: receipt.hash(),
            progress: receipt.progress,
        },
    );
    let completed = handle(&input).unwrap();
    assert!(completed.events.is_empty());
    let state = LbpLaunchState::decode(completed.post_state.as_ref().unwrap()).unwrap();
    assert_eq!(
        state.settlement_progress,
        SettlementProgress::ManualComplete
    );
    pool.settlement_progress = state.settlement_progress;
    pool.recorded_collateral = 0;
    input.pre_state = completed.post_state.unwrap();
    input.from = None;
    input.message = borsh::to_vec(&Message::WithdrawWeightedProceeds { creator: id(42) }).unwrap();
    let response = handle(&input).unwrap();
    input = weighted_authorized(&input, &response);
    let response = handle(&input).unwrap();
    input = reply(&input, &response, borsh::to_vec(&pool).unwrap());
    let noop = handle(&input).unwrap();
    assert!(noop.events.is_empty());
    assert!(noop.sync_messages.is_empty());
    assert_eq!(noop.validity.timestamps.start(), expected_start);
}

#[test]
fn weighted_payouts_reject_a_substituted_trade_mode() {
    let (input, prepared, bytes, _) = prepared_with_terms(inputs());
    let mut state = LbpLaunchState::decode(prepared.post_state.as_ref().unwrap()).unwrap();
    state.creation_stage = LbpCreationStage::Complete;
    let mut pool = lbp_core::PoolAccount::decode(&bytes).unwrap();
    pool.funded = true;
    pool.trade_mode = factory_core::TradeMode::BuyAndSell;
    for command in [
        Message::ClaimWeightedAllocation { creator: id(42) },
        Message::WithdrawWeightedProceeds { creator: id(42) },
    ] {
        let allocation = matches!(command, Message::ClaimWeightedAllocation { .. });
        let mut request = input.clone();
        request.from = None;
        request.pre_state = borsh::to_vec(&state).unwrap().into();
        request.message = borsh::to_vec(&command).unwrap();
        let mut response = handle(&request).unwrap();
        request = weighted_authorized(&request, &response);
        response = handle(&request).unwrap();
        request = reply(&request, &response, borsh::to_vec(&pool).unwrap());
        if allocation {
            response = handle(&request).unwrap();
            request = reply(&request, &response, holding(state.token_definition_id, 200));
        }
        assert_eq!(handle(&request).err(), Some(Error::InvalidCustody));
    }
}

#[test]
fn weighted_payouts_reject_a_substituted_creator_fee() {
    let mut terms = inputs();
    terms.creator_fee_recipient = id(73);
    let (input, prepared, bytes, _) = prepared_with_terms(terms);
    let mut state = LbpLaunchState::decode(prepared.post_state.as_ref().unwrap()).unwrap();
    state.creation_stage = LbpCreationStage::Complete;
    let mut pool = lbp_core::PoolAccount::decode(&bytes).unwrap();
    pool.funded = true;
    pool.creator_fee_bps = 1;
    for command in [
        Message::ClaimWeightedAllocation { creator: id(42) },
        Message::WithdrawWeightedProceeds { creator: id(42) },
    ] {
        let allocation = matches!(command, Message::ClaimWeightedAllocation { .. });
        let mut request = input.clone();
        request.from = None;
        request.pre_state = borsh::to_vec(&state).unwrap().into();
        request.message = borsh::to_vec(&command).unwrap();
        let mut response = handle(&request).unwrap();
        request = weighted_authorized(&request, &response);
        response = handle(&request).unwrap();
        request = reply(&request, &response, borsh::to_vec(&pool).unwrap());
        if allocation {
            response = handle(&request).unwrap();
            request = reply(&request, &response, holding(state.token_definition_id, 200));
        }
        assert_eq!(handle(&request).err(), Some(Error::InvalidCustody));
    }
}
