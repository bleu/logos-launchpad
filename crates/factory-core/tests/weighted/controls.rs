use super::*;
use factory_core::EarlyClosePolicy;

#[test]
fn weighted_controls_bind_initial_policies_through_setup() {
    for early_close_policy in [
        EarlyClosePolicy::default(),
        EarlyClosePolicy::CreatorControlled,
    ] {
        let mut terms = inputs();
        terms.early_close_policy = early_close_policy;
        let (_, prepared, bytes, setup) = prepared_with_terms(terms);
        let state = LbpLaunchState::decode(prepared.post_state.as_ref().unwrap()).unwrap();
        assert_eq!(state.early_close_policy, early_close_policy);
        let pool = lbp_core::PoolAccount::decode(&bytes).unwrap();
        let initial_close = lbp_core::EarlyCloseControl::new(early_close_policy);
        assert_eq!(pool.trade_control, curve_core::TradeControl::Running);
        assert_eq!(pool.early_close, initial_close);
        for (control, early_close) in [
            (curve_core::TradeControl::Running, initial_close),
            (curve_core::TradeControl::Paused, initial_close),
            (
                curve_core::TradeControl::Running,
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
            if early_close != initial_close {
                assert_eq!(result.err(), Some(Error::InvalidState));
            } else {
                let complete =
                    LbpLaunchState::decode(result.unwrap().post_state.as_ref().unwrap()).unwrap();
                assert_eq!(complete.early_close_policy, early_close_policy);
                assert_eq!(complete.creation_stage, LbpCreationStage::Complete);
            }
        }
    }
}

#[test]
fn early_close_checks_the_sale_creator_before_pool_forwarding() {
    let (input, response, _) = deposited(CreatorAllocationRelease::AfterEnd);
    let mut state = LbpLaunchState::decode(response.post_state.as_ref().unwrap()).unwrap();
    state.creation_stage = LbpCreationStage::Complete;
    state.early_close_policy = EarlyClosePolicy::CreatorControlled;
    assert!(matches!(
        state.mode,
        factory_core::LbpSetupMode::Weighted { .. }
    ));
    lbp_control_forwarding::assert_creator_authority_and_pool_forwarding(input, state);
}

#[test]
fn both_weighted_pause_commands_require_the_current_emergency_authority() {
    let (mut input, response, _) = deposited(CreatorAllocationRelease::AfterEnd);
    let mut state = LbpLaunchState::decode(response.post_state.as_ref().unwrap()).unwrap();
    state.creation_stage = LbpCreationStage::Complete;
    input.pre_state = borsh::to_vec(&state).unwrap().into();
    for legacy in [false, true] {
        pause::check(
            input.clone(),
            config(),
            state.namespace_program_id,
            Actor::new(state.pool_id, state.lbp_program_id),
            state.launch_salt,
            legacy,
            |paused| {
                if legacy {
                    lbp_core::Message::SetWeightedPaused { paused }
                } else {
                    lbp_core::Message::SetPaused { paused }
                }
            },
        );
    }
}
