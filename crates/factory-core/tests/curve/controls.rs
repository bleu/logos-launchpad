use super::*;

#[test]
fn curve_pause_policy_survives_setup_and_checks_policy_instead_of_pause_value() {
    for policy in [PausePolicy::Disabled, PausePolicy::AuthorityControlled] {
        let mut input = creation();
        let mut message: Message = borsh::from_slice(&input.message).unwrap();
        if let Message::CreateFactoryPool { pause_policy, .. } = &mut message {
            *pause_policy = policy;
        }
        input.message = borsh::to_vec(&message).unwrap();
        let initial = handle(&input).unwrap();
        let setup = Creation::new(&input, &initial);
        let input = setup.namespace_reply(&initial, config());
        let checked = handle(&input).unwrap();
        let ready = handle(&reply(&input, &checked, definition())).unwrap();
        let mint = setup.finish_deposit(&ready);
        for response in [&initial, &checked, &mint] {
            assert_eq!(
                FactoryState::decode(response.post_state.as_ref().unwrap())
                    .unwrap()
                    .pause_policy,
                policy
            );
        }
        let (_, allocated) = continued(&setup, &mint, 900, 0, 0);
        assert_eq!(
            FactoryState::decode(allocated.post_state.as_ref().unwrap())
                .unwrap()
                .pause_policy,
            policy
        );
        let (_, prepared) = continued(&setup, &allocated, 0, 800, 100);
        assert_eq!(
            FactoryState::decode(prepared.post_state.as_ref().unwrap())
                .unwrap()
                .pause_policy,
            policy
        );
        let create = prepared
            .sync_messages
            .iter()
            .find_map(|call| borsh::from_slice::<curve_core::Message>(&call.message).ok())
            .unwrap();
        assert!(
            matches!(create, curve_core::Message::CreatePool { pause_policy, .. } if pause_policy == policy)
        );
        for control in [
            curve_core::TradeControl::Unrestricted,
            curve_core::TradeControl::Running,
            curve_core::TradeControl::Paused,
        ] {
            let (mut input, mut response) = continued(&setup, &prepared, 0, 800, 100);
            let state = FactoryState::decode(response.post_state.as_ref().unwrap()).unwrap();
            let mut saved = pool_state(&state, input.receiver, false);
            saved.trade_control = control;
            input = reply(&input, &response, borsh::to_vec(&saved).unwrap());
            response = handle(&input).unwrap();
            input = reply(&input, &response, holding(state.token_definition_id, 0));
            let result = handle(&input);
            if control.policy() != policy {
                assert_eq!(result.err(), Some(Error::InvalidState));
            } else {
                let active =
                    FactoryState::decode(result.unwrap().post_state.as_ref().unwrap()).unwrap();
                assert_eq!(active.creation_stage, CreationStage::Active);
                assert_eq!(active.pause_policy, policy);
            }
        }
    }
}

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
fn curve_controls_check_current_creator_on_every_call_and_forward_only_to_bound_pool() {
    let (mut input, active) = active();
    let mut state = FactoryState::decode(active.post_state.as_ref().unwrap()).unwrap();
    state.pause_policy = PausePolicy::AuthorityControlled;
    state.early_close_policy = EarlyClosePolicy::CreatorControlled;
    let creator = id(99);
    for (command, expected) in [
        (
            Message::SetPaused {
                creator,
                paused: true,
            },
            curve_core::Message::SetPaused { paused: true },
        ),
        (
            Message::SetPaused {
                creator,
                paused: false,
            },
            curve_core::Message::SetPaused { paused: false },
        ),
        (
            Message::CloseSale { creator },
            curve_core::Message::CloseEarly,
        ),
    ] {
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
        creator: id(42),
        paused: true,
    })
    .unwrap();
    assert_eq!(handle(&input).err(), Some(Error::InvalidState));
}
