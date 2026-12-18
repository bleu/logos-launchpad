use super::*;

#[test]
fn curve_early_close_binds_the_exact_initial_control() {
    use curve_core::EarlyCloseControl::{Available, Disabled, Exercised};

    for policy in [
        EarlyClosePolicy::default(),
        EarlyClosePolicy::CreatorControlled,
    ] {
        let mut request = creation();
        let mut message = borsh::from_slice(&request.message).unwrap();
        let Message::CreateFactoryPool {
            early_close_policy, ..
        } = &mut message
        else {
            unreachable!()
        };
        *early_close_policy = policy;
        request.message = borsh::to_vec(&message).unwrap();
        let (_, mint, setup) = mint_from(&request);
        let (_, allocated) = continued(&setup, &mint, 900, 0, 0);
        let (_, prepared) = continued(&setup, &allocated, 0, 800, 100);
        let state = FactoryState::decode(prepared.post_state.as_ref().unwrap()).unwrap();
        assert_eq!(state.early_close_policy, policy);
        assert!(prepared.sync_messages.iter().any(|call| matches!(
            borsh::from_slice(&call.message),
            Ok(curve_core::Message::CreatePool { early_close_policy, .. }) if early_close_policy == policy
        )));
        for control in [Disabled, Available, Exercised] {
            let (input, response) = continued(&setup, &prepared, 0, 800, 100);
            let mut saved = pool_state(&state, input.receiver, false);
            saved.early_close = control;
            let input = reply(&input, &response, borsh::to_vec(&saved).unwrap());
            let response = handle(&input).unwrap();
            let input = reply(&input, &response, holding(state.token_definition_id, 0));
            let result = handle(&input);
            if control == curve_core::EarlyCloseControl::new(policy) {
                let active =
                    FactoryState::decode(result.unwrap().post_state.as_ref().unwrap()).unwrap();
                assert_eq!(active.creation_stage, CreationStage::Active);
                assert_eq!(active.early_close_policy, policy);
            } else {
                assert_eq!(result.err(), Some(Error::InvalidState));
            }
        }
    }
}

#[test]
fn curve_early_close_checks_current_creator_on_every_call_and_forward_only_to_bound_pool() {
    let (mut input, active) = active();
    let mut state = FactoryState::decode(active.post_state.as_ref().unwrap()).unwrap();
    state.early_close_policy = EarlyClosePolicy::CreatorControlled;
    let creator = id(99);
    let command = Message::CloseSale { creator };
    let expected = curve_core::Message::CloseEarly;
    {
        input.pre_state = borsh::to_vec(&state).unwrap().into();
        input.from = None;
        input.grants = [Actor::new(creator, AUTHORITY_PROGRAM_ACCOUNT_ID)].into();
        input.message = borsh::to_vec(&command).unwrap();
        let response = handle(&input).unwrap();
        assert_eq!(response.sync_messages.len(), 1);
        let check = &response.sync_messages[0];
        assert_eq!(check.to, Actor::new(id(99), AUTHORITY_PROGRAM_ACCOUNT_ID));
        assert_eq!(
            borsh::from_slice::<authority::Message>(&check.message).unwrap(),
            authority::Message::Check {
                role: state.creator_role_id,
                callback: input.receiver
            }
        );
        assert!(check.pda_seeds.is_empty());
        assert_eq!(check.grants, [check.to].into());
        assert_eq!(
            handle(&proof(&input, &response, id(42))).err(),
            Some(Error::Unauthorized)
        );
        let response = handle(&proof(&input, &response, id(99))).unwrap();
        assert!(response.events.is_empty());
        assert_eq!(response.sync_messages.len(), 1);
        let call = &response.sync_messages[0];
        assert_eq!(call.to, Actor::new(state.pool_id, state.curve_program_id));
        assert_eq!(
            borsh::from_slice::<curve_core::Message>(&call.message).unwrap(),
            expected
        );
        assert_eq!(
            call.pda_seeds,
            [compute_factory_seed(state.namespace, state.launch_salt)].into()
        );
        assert_eq!(
            FactoryState::decode(response.post_state.as_ref().unwrap()).unwrap(),
            state
        );
    }
    state.creation_stage = CreationStage::PoolPrepared;
    input.pre_state = borsh::to_vec(&state).unwrap().into();
    assert_eq!(handle(&input).err(), Some(Error::CreationPending));
    input.message = borsh::to_vec(&Message::SetWeightedPaused {
        emergency_authority: id(42),
        paused: true,
    })
    .unwrap();
    assert_eq!(handle(&input).err(), Some(Error::InvalidState));
}

#[test]
fn curve_pause_requires_the_current_emergency_authority() {
    let (mut input, active) = active();
    input.pre_state = active.post_state.unwrap();
    let state = FactoryState::decode(&input.pre_state).unwrap();
    pause::check(
        input,
        config(),
        state.curve_program_id,
        Actor::new(state.pool_id, state.curve_program_id),
        state.launch_salt,
        false,
        |paused| curve_core::Message::SetPaused { paused },
    );
}
