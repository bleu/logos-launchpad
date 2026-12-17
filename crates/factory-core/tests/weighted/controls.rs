use super::*;
use factory_core::EarlyClosePolicy;

#[test]
fn weighted_controls_bind_initial_policies_through_setup() {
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
        let mut terms = inputs();
        terms.pause_policy = policy;
        terms.early_close_policy = early_close_policy;
        let (_, prepared, bytes, setup) = prepared_with_terms(terms);
        let state = LbpLaunchState::decode(prepared.post_state.as_ref().unwrap()).unwrap();
        assert_eq!(state.pause_policy, policy);
        assert_eq!(state.early_close_policy, early_close_policy);
        let pool = lbp_core::PoolAccount::decode(&bytes).unwrap();
        let initial_close = lbp_core::EarlyCloseControl::new(early_close_policy);
        assert_eq!(pool.trade_control.policy(), policy);
        assert_eq!(pool.early_close, initial_close);
        for (control, early_close) in [
            (curve_core::TradeControl::Unrestricted, initial_close),
            (curve_core::TradeControl::Running, initial_close),
            (curve_core::TradeControl::Paused, initial_close),
            (
                curve_core::TradeControl::new(policy),
                lbp_core::EarlyCloseControl::Exercised,
            ),
        ] {
            let mut pool = pool.clone();
            pool.trade_control = control;
            pool.early_close = early_close;
            let result = advance(
                &setup,
                &prepared,
                vec![
                    borsh::to_vec(&pool).unwrap(),
                    holding(state.token_definition_id, 0),
                    holding(state.collateral_definition_id, 0),
                    holding(state.collateral_definition_id, 100),
                ],
            );
            if control.policy() != policy || early_close != initial_close {
                assert_eq!(result.err(), Some(Error::InvalidState));
            } else {
                let complete =
                    LbpLaunchState::decode(result.unwrap().post_state.as_ref().unwrap()).unwrap();
                assert_eq!(complete.pause_policy, policy);
                assert_eq!(complete.early_close_policy, early_close_policy);
                assert_eq!(complete.creation_stage, LbpCreationStage::Complete);
            }
        }
    }
}

#[test]
fn shared_controls_require_the_sale_creator_on_every_call_before_pool_forwarding() {
    let (input, response, _) = deposited(CreatorAllocationRelease::AfterEnd);
    let mut state = LbpLaunchState::decode(response.post_state.as_ref().unwrap()).unwrap();
    state.creation_stage = LbpCreationStage::Complete;
    state.pause_policy = curve_core::PausePolicy::AuthorityControlled;
    state.early_close_policy = EarlyClosePolicy::CreatorControlled;
    assert!(matches!(
        state.mode,
        factory_core::LbpSetupMode::Weighted { .. }
    ));
    lbp_control_forwarding::assert_creator_authority_and_pool_forwarding(input, state);
}

#[test]
fn legacy_weighted_pause_keeps_its_weighted_pool_alias() {
    let (mut input, response, _) = deposited(CreatorAllocationRelease::AfterEnd);
    let mut state = LbpLaunchState::decode(response.post_state.as_ref().unwrap()).unwrap();
    state.creation_stage = LbpCreationStage::Complete;
    input.pre_state = borsh::to_vec(&state).unwrap().into();
    input.message = borsh::to_vec(&Message::SetWeightedPaused {
        creator: id(42),
        paused: true,
    })
    .unwrap();
    let response = handle(&input).unwrap();
    assert_eq!(response.sync_messages.len(), 1);
    input.pre_state = response.post_state.unwrap();
    input.from = Some(Actor::new(
        state.creator_role_id,
        factory_core::AUTHORITY_PROGRAM_ACCOUNT_ID,
    ));
    input.message = borsh::to_vec(&lez_compat_core::authority::Authorized {
        role: state.creator_role_id,
        authority: id(42),
    })
    .unwrap();
    let response = handle(&input).unwrap();
    assert_eq!(response.sync_messages.len(), 1);
    assert_eq!(
        response.sync_messages[0].to,
        Actor::new(state.pool_id, state.lbp_program_id)
    );
    assert_eq!(
        borsh::from_slice::<lbp_core::Message>(&response.sync_messages[0].message).unwrap(),
        lbp_core::Message::SetWeightedPaused { paused: true }
    );
}
