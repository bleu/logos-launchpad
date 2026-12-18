use super::*;

#[test]
fn settlement_uses_expiry_until_the_creator_closes_the_pool() {
    let (mut input, mut active) = active();
    let mut state = FactoryState::decode(active.post_state.as_ref().unwrap()).unwrap();
    state.early_close_policy = EarlyClosePolicy::CreatorControlled;
    active.post_state = Some(borsh::to_vec(&state).unwrap().into());
    let saved = pool_state(&state, input.receiver, true);
    let (_, scheduled) = settlement(&input, &active, saved.clone(), 100, 0);
    assert_eq!(scheduled.validity.timestamps.start(), Some(400_000));

    input.pre_state = active.post_state.clone().unwrap();
    input.from = None;
    input.message = borsh::to_vec(&Message::CloseSale { creator: id(42) }).unwrap();
    let check = handle(&input).unwrap();
    let forward = handle(&proof(&input, &check, id(42))).unwrap();
    let call = &forward.sync_messages[0];
    let mut close = ReceiveInput {
        receiver: call.to,
        from: Some(input.receiver),
        grants: Default::default(),
        pre_state: borsh::to_vec(&saved).unwrap().into(),
        message: call.message.clone(),
    };
    let closed = curve_core::handle(&close, input.receiver.program_account_id).unwrap();
    assert!(closed.validity.timestamps.is_valid_for(399_999));
    assert!(!closed.validity.timestamps.is_valid_for(400_000));
    assert_eq!(closed.events.len(), 1);
    assert!(closed.sync_messages.is_empty());
    close.pre_state = closed.post_state.unwrap();
    assert_eq!(
        curve_core::handle(&close, input.receiver.program_account_id).err(),
        Some(curve_core::Error::Closed)
    );

    let saved = curve_core::PoolAccount::decode(&close.pre_state).unwrap();
    assert!(saved.early_close.is_exercised());
    let (_, response) = settlement(&input, &active, saved, 100, 0);
    assert_eq!(response.validity.timestamps.start(), None);
    assert_eq!(response.validity.timestamps.end(), None);
}

#[test]
fn expiry_starts_manual_settlement_with_canonical_collateral_custody() {
    let (input, active) = active();
    let state = FactoryState::decode(active.post_state.as_ref().unwrap()).unwrap();
    let (input, response) = settlement(
        &input,
        &active,
        pool_state(&state, input.receiver, true),
        100,
        0,
    );
    let state = FactoryState::decode(response.post_state.as_ref().unwrap()).unwrap();
    assert_eq!(state.settlement_stage, SettlementStage::Ready);
    assert!(
        matches!(&launch_events(&response)[..], [SaleEventV1 { kind: SaleEventKindV1::Settlement { step: SettlementStepV1::Prepared, route: None, effects }, .. }] if effects.is_empty())
    );
    assert_eq!(response.validity.timestamps.start(), Some(400_000));
    assert_eq!(response.validity.timestamps.end(), None);
    assert_eq!(state.pool_id, compute_pool_address(&state, input.receiver));
}

fn compute_pool_address(state: &FactoryState, actor: Actor) -> AccountId {
    curve_core::compute_pool_pda(
        state.namespace,
        state.curve_program_id,
        state.token_definition_id,
        state.collateral_definition_id,
        actor.account_id,
    )
}

fn withdrawn() -> (ReceiveInput, Response, curve_core::PoolAccount) {
    withdrawn_with_collateral(0)
}

fn payout_ready(collateral: u128) -> (ReceiveInput, Response, curve_core::PoolAccount) {
    let (input, response, mut saved) = withdrawn_with_collateral(collateral);
    saved.pool.real_reserve0 = 0;
    saved.pool.real_reserve1 = 0;
    (input, response, saved)
}

#[test]
fn reserve_withdrawal_records_unsold_inventory_and_recorded_collateral() {
    let (input, response, _) = withdrawn();
    let state = FactoryState::decode(response.post_state.as_ref().unwrap()).unwrap();
    assert_eq!(
        state.settlement_stage,
        SettlementStage::Withdrawn {
            unsold: 800,
            collateral_due: 0
        }
    );
    let call = response
        .sync_messages
        .iter()
        .find(|m| m.to == Actor::new(state.pool_id, state.curve_program_id))
        .unwrap();
    assert_eq!(
        borsh::from_slice::<curve_core::Message>(&call.message).unwrap(),
        curve_core::Message::WithdrawReserves { now: 400 }
    );
    assert_eq!(state.creator_allocation, 100);
    assert_eq!(
        input.receiver.account_id,
        compute_factory_pda(id(40), id(7), [3; 32])
    );
}

#[test]
fn manual_settlement_pays_both_assets_without_burning_or_paying_surplus() {
    let (input, withdrawn, saved) = payout_ready(50);
    let (mut input, complete) = settlement(&input, &withdrawn, saved, 817, 67);
    let state = FactoryState::decode(complete.post_state.as_ref().unwrap()).unwrap();
    assert_eq!(state.settlement_stage, SettlementStage::Complete);
    assert!(!state.creator_allocation_claimed);
    assert_eq!(
        ata_transfers(&complete),
        vec![
            ata::Message::Transfer {
                token_program_id: TOKEN_PROGRAM_ACCOUNT_ID,
                definition: state.token_definition_id,
                to: holding_address(id(42), state.token_definition_id),
                amount: 800
            },
            ata::Message::Transfer {
                token_program_id: TOKEN_PROGRAM_ACCOUNT_ID,
                definition: state.collateral_definition_id,
                to: holding_address(id(42), state.collateral_definition_id),
                amount: 50
            },
        ]
    );
    input.pre_state = complete.post_state.unwrap();
    input.from = None;
    input.message = borsh::to_vec(&Message::WithdrawFactoryProceeds {
        creator: id(42),
        now: 400,
    })
    .unwrap();
    assert_eq!(handle(&input).err(), Some(Error::AlreadySettled));
}

#[test]
fn traded_pool_settlement_checks_immutable_k_instead_of_initial_virtual_reserves() {
    let (input, active) = active();
    let state = FactoryState::decode(active.post_state.as_ref().unwrap()).unwrap();
    let mut saved = pool_state(&state, input.receiver, true);
    saved
        .pool
        .swap_exact_input(pool::ExactInputSwap {
            token_in: pool::TokenSide::Token1,
            amount_in: 10,
            min_amount_out: 1,
            pool_fee_bps: 0,
            protocol_fee_bps: 0,
            now: 100,
        })
        .unwrap();
    assert_ne!(saved.pool.virtual_reserve0, 1000);
    let (_, ready) = settlement(&input, &active, saved.clone(), 100, 0);
    assert_eq!(
        FactoryState::decode(ready.post_state.as_ref().unwrap())
            .unwrap()
            .settlement_stage,
        SettlementStage::Ready
    );
    let mut input = input.clone();
    input.pre_state = active.post_state.unwrap();
    input.message = borsh::to_vec(&Message::ClaimCreatorAllocation {
        creator: id(42),
        now: 400,
    })
    .unwrap();
    let response = handle(&input).unwrap();
    input = proof(&input, &response, id(42));
    let mut response = handle(&input).unwrap();
    for bytes in [
        borsh::to_vec(&saved).unwrap(),
        holding(state.token_definition_id, 100),
    ] {
        input = reply(&input, &response, bytes);
        response = handle(&input).unwrap()
    }
    assert!(
        FactoryState::decode(response.post_state.as_ref().unwrap())
            .unwrap()
            .creator_allocation_claimed
    );
}

#[test]
fn expiry_is_proved_separately_from_the_supplied_zero_lower_bound() {
    let (mut input, active) = active();
    let state = FactoryState::decode(active.post_state.as_ref().unwrap()).unwrap();
    let saved = pool_state(&state, input.receiver, true);
    input.pre_state = active.post_state.unwrap();
    input.message = borsh::to_vec(&Message::WithdrawFactoryProceeds {
        creator: id(42),
        now: 0,
    })
    .unwrap();
    let response = handle(&input).unwrap();
    input = proof(&input, &response, id(42));
    let mut response = handle(&input).unwrap();
    for bytes in [
        borsh::to_vec(&saved).unwrap(),
        holding(state.token_definition_id, 100),
        holding(state.collateral_definition_id, 0),
    ] {
        input = reply(&input, &response, bytes);
        response = handle(&input).unwrap()
    }
    assert_eq!(response.validity.timestamps.start(), Some(400_000));
    assert_eq!(response.validity.timestamps.end(), None);
}

#[test]
fn selected_ending_controls_allocation_and_proceeds() {
    for ending in [
        EndingPolicy::Scheduled,
        EndingPolicy::Depletion,
        EndingPolicy::Either,
    ] {
        for remaining in [0, 800] {
            for command in [
                Message::ClaimCreatorAllocation {
                    creator: id(42),
                    now: 999,
                },
                Message::WithdrawFactoryProceeds {
                    creator: id(42),
                    now: 999,
                },
            ] {
                let (mut input, active) = active();
                let mut state = FactoryState::decode(active.post_state.as_ref().unwrap()).unwrap();
                state.ending_policy = ending;
                state.end_timestamp = if ending == EndingPolicy::Depletion {
                    None
                } else {
                    Some(400)
                };
                let mut saved = pool_state(&state, input.receiver, true);
                saved.pool.real_reserve0 = remaining;
                input.pre_state = borsh::to_vec(&state).unwrap().into();
                input.from = None;
                input.message = borsh::to_vec(&command).unwrap();
                let mut response = handle(&input).unwrap();
                input = proof(&input, &response, id(42));
                response = handle(&input).unwrap();
                let mut values = vec![borsh::to_vec(&saved).unwrap()];
                if matches!(command, Message::ClaimCreatorAllocation { .. }) {
                    values.push(holding(state.token_definition_id, 100));
                } else {
                    values.extend([
                        holding(state.token_definition_id, 100),
                        holding(state.collateral_definition_id, 0),
                    ]);
                }
                let mut result = Ok(response);
                for value in values {
                    input = reply(&input, result.as_ref().unwrap(), value);
                    result = handle(&input);
                }
                if ending == EndingPolicy::Depletion && remaining != 0 {
                    assert_eq!(result.err(), Some(Error::NotClosed));
                    continue;
                }
                let response = result.unwrap();
                let early = remaining == 0 && ending != EndingPolicy::Scheduled;
                assert_eq!(
                    response.validity.timestamps.start(),
                    if early { None } else { Some(400_000) }
                );
                assert_eq!(response.validity.timestamps.end(), None);
                assert_eq!(response.validity.timestamps.is_valid_for(399_999), early);
                assert!(response.validity.timestamps.is_valid_for(400_000));
                let after = FactoryState::decode(response.post_state.as_ref().unwrap()).unwrap();
                assert_eq!(after.creator_allocation, 100);
                assert_eq!(after.sale_reserve, 800);
            }
        }
    }
}

#[test]
fn curve_settlement_progress_and_wire_tags_match_the_payout_stages() {
    for (stage, progress, tag, payload) in [
        (
            SettlementStage::Unstarted,
            SettlementProgress::Unselected,
            0,
            vec![],
        ),
        (
            SettlementStage::Ready,
            SettlementProgress::Unselected,
            1,
            vec![],
        ),
        (
            SettlementStage::Withdrawn {
                unsold: 17,
                collateral_due: 29,
            },
            SettlementProgress::Unselected,
            2,
            vec![17_u128, 29],
        ),
        (
            SettlementStage::Complete,
            SettlementProgress::ManualComplete,
            3,
            vec![],
        ),
    ] {
        assert_eq!(stage.progress(), progress);
        assert_eq!(
            stage.is_manual_settlement_complete(),
            progress.is_complete()
        );
        let mut expected = vec![tag];
        for amount in payload {
            expected.extend_from_slice(&amount.to_le_bytes());
        }
        assert_eq!(borsh::to_vec(&stage).unwrap(), expected);
        assert_eq!(
            borsh::from_slice::<SettlementStage>(&expected).unwrap(),
            stage
        );
    }
}

#[test]
fn curve_manual_self_recipient_reports_discharged_claim_without_token_movement() {
    let (mut input, withdrawn, pool) = payout_ready(0);
    let state = FactoryState::decode(withdrawn.post_state.as_ref().unwrap()).unwrap();
    input.pre_state = withdrawn.post_state.unwrap();
    input.from = None;
    input.message = borsh::to_vec(&Message::WithdrawFactoryProceeds {
        creator: input.receiver.account_id,
        now: 0,
    })
    .unwrap();
    let response = handle(&input).unwrap();
    input = proof(&input, &response, input.receiver.account_id);
    let mut response = handle(&input).unwrap();
    for bytes in [
        borsh::to_vec(&pool).unwrap(),
        holding(state.token_definition_id, 800),
        holding(state.collateral_definition_id, 0),
    ] {
        input = reply(&input, &response, bytes);
        response = handle(&input).unwrap();
    }
    let events = launch_events(&response);
    assert!(
        matches!(&events[..], [SaleEventV1 { kind: SaleEventKindV1::Settlement { effects, .. }, .. }, SaleEventV1 { kind: SaleEventKindV1::Settlement { step: SettlementStepV1::Completed, .. }, .. }] if matches!(&effects[..], [SettlementEffectV1::Payout { liability_discharged: 800, tokens_transferred: 0, .. }]))
    );
}

#[test]
fn curve_settlement_binds_the_initial_product_and_creator_fee_terms() {
    let (input, mut active) = active();
    let mut state = FactoryState::decode(active.post_state.as_ref().unwrap()).unwrap();
    state.creator_fee_bps = 125;
    state.creator_fee_recipient = id(73);
    state.trade_mode = TradeMode::BuyAndSell;
    active.post_state = Some(borsh::to_vec(&state).unwrap().into());
    let mut saved = pool_state(&state, input.receiver, true);
    for (side, amount) in [
        (pool::TokenSide::Token1, 100),
        (pool::TokenSide::Token0, 100),
    ] {
        saved
            .pool
            .swap_exact_input(pool::ExactInputSwap {
                token_in: side,
                amount_in: amount,
                min_amount_out: 1,
                pool_fee_bps: 0,
                protocol_fee_bps: 0,
                now: 100,
            })
            .unwrap();
    }
    assert_eq!(saved.pool.k, 100_000);
    assert_eq!(saved.pool.creator_fees_accrued, 3);
    assert_eq!(saved.pool.real_reserve1, 66);
    let (_, ready) = settlement(&input, &active, saved.clone(), 100, 0);
    assert_eq!(
        FactoryState::decode(ready.post_state.as_ref().unwrap())
            .unwrap()
            .settlement_stage,
        SettlementStage::Ready
    );
    for case in 0..7 {
        let mut forged = saved.clone();
        match case {
            0 => forged.pool.creator_fee_bps += 1,
            1 => forged.pool.initial_k -= 1,
            2 => forged.pool.k = forged.pool.initial_k - 1,
            3 => forged.pool.virtual_reserve1 = 1,
            4 => forged.creator_fee_recipient = id(74),
            5 => forged.pool.k += 1,
            _ => {
                forged.pool.creator_fee_bps = 0;
            }
        }
        for command in [
            Message::ClaimCreatorAllocation {
                creator: id(42),
                now: 400,
            },
            Message::WithdrawFactoryProceeds {
                creator: id(42),
                now: 400,
            },
        ] {
            let allocation = matches!(command, Message::ClaimCreatorAllocation { .. });
            let mut request = input.clone();
            request.from = None;
            request.pre_state = active.post_state.clone().unwrap();
            request.message = borsh::to_vec(&command).unwrap();
            let response = handle(&request).unwrap();
            request = proof(&request, &response, id(42));
            let mut response = handle(&request).unwrap();
            request = reply(&request, &response, borsh::to_vec(&forged).unwrap());
            if allocation {
                response = handle(&request).unwrap();
                request = reply(&request, &response, holding(state.token_definition_id, 100));
            }
            if !allocation {
                response = handle(&request).unwrap();
                request = reply(&request, &response, holding(state.token_definition_id, 100));
                response = handle(&request).unwrap();
                request = reply(
                    &request,
                    &response,
                    holding(state.collateral_definition_id, 0),
                );
            }
            assert!(handle(&request).is_err(), "case {case}");
        }
    }
}

#[test]
fn curve_payouts_use_the_withdrawal_snapshot_for_no_buyers_partial_sale_and_depletion() {
    for scenario in 0..3 {
        let (input, mut active) = active();
        let mut state = FactoryState::decode(active.post_state.as_ref().unwrap()).unwrap();
        state.creator_fee_bps = 125;
        state.creator_fee_recipient = id(73);
        active.post_state = Some(borsh::to_vec(&state).unwrap().into());
        let mut saved = pool_state(&state, input.receiver, true);
        if scenario != 0 {
            saved
                .pool
                .swap_exact_input(pool::ExactInputSwap {
                    token_in: pool::TokenSide::Token1,
                    amount_in: 100,
                    min_amount_out: 1,
                    pool_fee_bps: 0,
                    protocol_fee_bps: 100,
                    now: 100,
                })
                .unwrap();
            assert_eq!(saved.pool.fees_accrued, 1);
            assert_eq!(saved.pool.creator_fees_accrued, 2);
            assert_eq!(saved.pool.real_reserve1, 97);
        }
        if scenario == 2 {
            saved.pool.real_reserve0 = 0;
        }
        let unsold = saved.pool.real_reserve0;
        let collateral = saved.pool.real_reserve1;
        let fees = saved.pool.fees_accrued + saved.pool.creator_fees_accrued;
        let (input, ready) = settlement(&input, &active, saved.clone(), 17, 19);
        let (input, withdrawn) = settlement(&input, &ready, saved.clone(), 17, 19);
        assert_eq!(
            FactoryState::decode(withdrawn.post_state.as_ref().unwrap())
                .unwrap()
                .settlement_stage,
            SettlementStage::Withdrawn {
                unsold,
                collateral_due: collateral
            }
        );
        saved.pool.real_reserve0 = 0;
        saved.pool.real_reserve1 = 0;
        saved.pool.collect_fees().unwrap();
        let (_, response) = settlement(
            &input,
            &withdrawn,
            saved,
            unsold + 17,
            collateral + fees + 19,
        );
        let calls = ata_transfers(&response);
        for (definition, eligible) in [
            (state.token_definition_id, unsold),
            (state.collateral_definition_id, collateral),
        ] {
            let paid: u128 = calls
                .iter()
                .filter_map(|call| match call {
                    ata::Message::Transfer {
                        definition: actual,
                        amount,
                        ..
                    } if *actual == definition => Some(*amount),
                    _ => None,
                })
                .sum();
            assert_eq!(paid, eligible, "scenario {scenario}");
        }
        assert!(
            calls
                .iter()
                .all(|call| matches!(call, ata::Message::Transfer { .. }))
        );
        assert!(
            !FactoryState::decode(response.post_state.as_ref().unwrap())
                .unwrap()
                .creator_allocation_claimed
        );
    }
}

#[test]
fn curve_zero_balances_finalize_once() {
    let (input, active) = active();
    let mut state = FactoryState::decode(active.post_state.as_ref().unwrap()).unwrap();
    state.settlement_stage = SettlementStage::Withdrawn {
        unsold: 0,
        collateral_due: 0,
    };
    let mut previous = active;
    previous.post_state = Some(borsh::to_vec(&state).unwrap().into());
    let mut saved = pool_state(&state, input.receiver, true);
    saved.pool.real_reserve0 = 0;
    saved.pool.real_reserve1 = 0;
    let (mut input, response) = settlement(&input, &previous, saved, 17, 19);
    assert!(ata_transfers(&response).is_empty());
    let stage = FactoryState::decode(response.post_state.as_ref().unwrap())
        .unwrap()
        .settlement_stage;
    assert_eq!(stage, SettlementStage::Complete);
    input.pre_state = response.post_state.unwrap();
    input.from = None;
    input.message = borsh::to_vec(&Message::WithdrawFactoryProceeds {
        creator: id(42),
        now: 400,
    })
    .unwrap();
    assert_eq!(handle(&input).err(), Some(Error::AlreadySettled));
}
