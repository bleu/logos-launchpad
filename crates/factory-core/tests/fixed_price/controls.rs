use super::*;
use factory_core::EarlyClosePolicy;

#[test]
fn fixed_price_controls_bind_initial_policies_through_setup() {
    for (policy, early_close_policy) in [
        (
            curve_core::PausePolicy::Disabled,
            EarlyClosePolicy::default(),
        ),
        (
            curve_core::PausePolicy::AuthorityControlled,
            EarlyClosePolicy::CreatorControlled,
        ),
    ] {
        let mut input = creation();
        let mut terms = inputs();
        terms.pause_policy = policy;
        terms.early_close_policy = early_close_policy;
        input.message = borsh::to_vec(&Message::CreateFixedPriceLbp { inputs: terms }).unwrap();
        let initial = handle(&input).unwrap();
        let setup = Creation::new(&input, &initial);
        let input = setup.namespace_reply(&initial, namespace_state());
        let checked = handle(&input).unwrap();
        let ready = handle(&reply(&input, &checked, collateral())).unwrap();
        let mint = setup.finish_deposit(&ready);
        for response in [&initial, &checked, &mint] {
            assert_eq!(
                factory_core::LbpLaunchState::decode(response.post_state.as_ref().unwrap())
                    .unwrap()
                    .pause_policy,
                policy
            );
        }
        let (_, allocated) = continue_sale(
            &setup,
            &mint,
            factory_core::LbpCreationStage::Depositing,
            1000,
            0,
            0,
        );
        assert_eq!(
            factory_core::LbpLaunchState::decode(allocated.post_state.as_ref().unwrap())
                .unwrap()
                .pause_policy,
            policy
        );
        let (_, prepared) = continue_sale(
            &setup,
            &allocated,
            factory_core::LbpCreationStage::Allocated,
            0,
            800,
            200,
        );
        let state =
            factory_core::LbpLaunchState::decode(prepared.post_state.as_ref().unwrap()).unwrap();
        assert_eq!(state.pause_policy, policy);
        let call = prepared
            .sync_messages
            .iter()
            .find(|call| call.to.account_id == state.pool_id)
            .unwrap();
        let lbp_core::Message::PrepareFixedPrice { inputs } =
            borsh::from_slice(&call.message).unwrap()
        else {
            panic!("prepare")
        };
        assert_eq!(inputs.pause_policy, policy);
        assert_eq!(inputs.early_close_policy, early_close_policy);
        let initial_close = lbp_core::EarlyCloseControl::new(early_close_policy);
        for (control, early_close) in [
            (curve_core::TradeControl::Unrestricted, initial_close),
            (curve_core::TradeControl::Running, initial_close),
            (curve_core::TradeControl::Paused, initial_close),
            (
                curve_core::TradeControl::new(policy),
                lbp_core::EarlyCloseControl::Exercised,
            ),
        ] {
            let (mut input, mut response) = continue_sale(
                &setup,
                &prepared,
                factory_core::LbpCreationStage::PoolPrepared,
                0,
                800,
                200,
            );
            let mut pool =
                lbp_core::PoolAccount::decode(&prepared_pool(&state, input.receiver)).unwrap();
            pool.trade_control = control;
            pool.early_close = early_close;
            let values = [
                borsh::to_vec(&pool).unwrap(),
                holding(state.token_definition_id, 0),
                holding(state.collateral_definition_id, 0),
            ];
            for (slot, bytes) in values.into_iter().enumerate() {
                input = reply(&input, &response, bytes);
                let result = handle(&input);
                if slot == 2 && (control.policy() != policy || early_close != initial_close) {
                    assert_eq!(result.err(), Some(Error::InvalidState));
                    break;
                }
                response = result.unwrap();
                if slot == 2 {
                    let complete =
                        factory_core::LbpLaunchState::decode(response.post_state.as_ref().unwrap())
                            .unwrap();
                    assert_eq!(
                        complete.creation_stage,
                        factory_core::LbpCreationStage::Complete
                    );
                    assert_eq!(complete.pause_policy, policy);
                    assert_eq!(complete.early_close_policy, early_close_policy);
                }
            }
        }
    }
}

#[test]
fn shared_controls_require_the_sale_creator_on_every_call_before_pool_forwarding() {
    let (input, mut state) = completed();
    state.pause_policy = curve_core::PausePolicy::AuthorityControlled;
    state.early_close_policy = EarlyClosePolicy::CreatorControlled;
    assert!(matches!(state.mode, factory_core::LbpSetupMode::FixedPrice));
    lbp_control_forwarding::assert_creator_authority_and_pool_forwarding(input, state);
}

#[test]
fn fixed_price_early_close_releases_after_end_allocation_without_waiting() {
    let (input, mut state) = completed();
    let disabled = active_pool(&state, input.receiver);
    assert_eq!(
        lbp_control_forwarding::close_early(input.receiver, &state, &disabled).err(),
        Some(lbp_core::Error::EarlyCloseDisabled)
    );

    state.early_close_policy = EarlyClosePolicy::CreatorControlled;
    assert_eq!(
        claim_allocation(&input, &state, &disabled, 100, 200).err(),
        Some(Error::InvalidState)
    );
    let pool = active_pool(&state, input.receiver);
    let awaiting_end = claim_allocation(&input, &state, &pool, 100, 200).unwrap();
    assert_eq!(awaiting_end.validity.timestamps.start(), Some(200_000));

    let closed = lbp_control_forwarding::close_early(input.receiver, &state, &pool).unwrap();
    let saved = lbp_core::PoolAccount::decode(closed.post_state.as_ref().unwrap()).unwrap();
    assert!(saved.early_close.is_exercised());
    let released = claim_allocation(&input, &state, &saved, 100, 200).unwrap();
    assert!(released.validity.timestamps.is_valid_for(100_000));
    assert_eq!(released.sync_messages.len(), 2);
    assert!(matches!(
        &launch_events(&released)[..],
        [SaleEventV1 {
            kind: SaleEventKindV1::AllocationReleased {
                amount: 200,
                release: AllocationReleaseV1::AfterEnd,
                ..
            },
            ..
        }]
    ));
    let state =
        factory_core::LbpLaunchState::decode(released.post_state.as_ref().unwrap()).unwrap();
    assert!(state.creator_allocation_released);
    let retry = claim_allocation(&input, &state, &saved, 100, 0).unwrap();
    assert!(retry.validity.timestamps.is_valid_for(100_000));
    assert!(retry.sync_messages.is_empty());
    assert!(retry.events.is_empty());
}

#[test]
fn legacy_weighted_pause_does_not_route_to_fixed_price_sales() {
    let (mut input, state) = completed();
    input.pre_state = borsh::to_vec(&state).unwrap().into();
    input.message = borsh::to_vec(&Message::SetWeightedPaused {
        creator: id(42),
        paused: true,
    })
    .unwrap();
    assert_eq!(handle(&input).err(), Some(Error::InvalidState));
}
