use super::*;

#[test]
fn curve_creation_requires_more_than_one_collateral_unit_for_the_sale_allocation() {
    for (sale, error) in [(90, Some(Error::InvalidTerms)), (91, None)] {
        let mut input = creation();
        let mut message: Message = borsh::from_slice(&input.message).unwrap();
        let Message::CreateFactoryPool {
            sale_reserve,
            virtual_collateral_reserve,
            ..
        } = &mut message
        else {
            unreachable!()
        };
        *sale_reserve = sale;
        *virtual_collateral_reserve = 10;
        input.message = borsh::to_vec(&message).unwrap();
        assert_eq!(handle(&input).err(), error);
    }
}

#[test]
fn curve_creation_rounds_the_minimum_block_limit_up() {
    for (limit, error) in [
        (Some(100), Some(Error::InvalidTerms)),
        (Some(101), None),
        (None, None),
    ] {
        let mut input = creation();
        let mut message: Message = borsh::from_slice(&input.message).unwrap();
        let Message::CreateFactoryPool {
            virtual_token_reserve,
            virtual_collateral_reserve,
            per_block_token_limit,
            ..
        } = &mut message
        else {
            unreachable!()
        };
        *virtual_token_reserve = 1001;
        *virtual_collateral_reserve = 10;
        *per_block_token_limit = limit;
        input.message = borsh::to_vec(&message).unwrap();
        assert_eq!(handle(&input).err(), error);
    }
}

#[test]
fn curve_creation_rejects_policy_for_another_pool() {
    let mut input = creation();
    let mut message: Message = borsh::from_slice(&input.message).unwrap();
    if let Message::CreateFactoryPool { buy_policy, .. } = &mut message {
        *buy_policy = curve_core::BuyPolicy::Allowlist(curve_core::AllowlistPolicy {
            version: 1,
            namespace: *id(40).value(),
            sale_policy_id: [99; 32],
            root: [8; 32],
        });
    }
    input.message = borsh::to_vec(&message).unwrap();
    assert!(matches!(handle(&input), Err(Error::InvalidTerms)));
}

#[test]
fn curve_creation_rejects_missing_launch_tokens_and_collateral_as_inventory() {
    for invalid in [AccountId::default(), id(41)] {
        let mut input = creation();
        let mut message: Message = borsh::from_slice(&input.message).unwrap();
        let Message::CreateFactoryPool {
            token_definition_id,
            ..
        } = &mut message
        else {
            unreachable!()
        };
        *token_definition_id = invalid;
        input.message = borsh::to_vec(&message).unwrap();
        assert_eq!(handle(&input).err(), Some(Error::InvalidTerms));
    }
}

#[test]
fn curve_setup_takes_the_full_deposit_from_the_creator_ata() {
    let mut create = creation();
    create.grants.insert(ata_actor(id(42)));
    let initial = handle(&create).unwrap();
    let setup = Creation::new(&create, &initial);
    let input = setup.namespace_reply(&initial, config());
    let checked = handle(&input).unwrap();
    let ready = handle(&reply(&input, &checked, definition())).unwrap();
    let deposit =
        Creation::finish_call(create.receiver, &initial.sync_messages[1], &ready).unwrap();
    let state = FactoryState::decode(deposit.post_state.as_ref().unwrap()).unwrap();
    let transfer = deposit
        .sync_messages
        .iter()
        .find(|call| call.to == ata_actor(id(42)))
        .expect("creator deposit");
    assert!(transfer.grants.contains(&ata_actor(id(42))));
    assert_eq!(
        borsh::from_slice::<ata::Message>(&transfer.message).unwrap(),
        ata::Message::Transfer {
            token_program_id: TOKEN_PROGRAM_ACCOUNT_ID,
            definition: state.token_definition_id,
            to: holding_address(
                compute_mint_pda(id(40), id(7), [3; 32]),
                state.token_definition_id
            ),
            amount: 900,
        }
    );
}

#[test]
fn curve_records_the_existing_supply_and_authority_without_depositing_the_whole_supply() {
    let (_, deposit, setup) = deposited();
    let mut input = setup.continuation(&deposit, LbpCreationStage::Depositing);
    let mut response = handle(&input).unwrap();
    input = proof(&input, &response, id(42));
    response = handle(&input).unwrap();
    let definition = TokenState::Definition(TokenDefinition {
        name: "BLUE".into(),
        total_supply: 12_000,
        authority: Some(id(52)),
    });
    for bytes in [
        definition.encode(),
        holding(id(51), 900),
        holding(id(51), 0),
        holding(id(51), 0),
    ] {
        input = reply(&input, &response, bytes);
        response = handle(&input).unwrap();
    }
    let state = FactoryState::decode(response.post_state.as_ref().unwrap()).unwrap();
    assert_eq!(state.token_definition_id, id(51));
    assert_eq!(state.total_supply, 12_000);
    assert_eq!(state.name, "BLUE");
    assert_eq!(state.mint_authority, Some(id(52)));
    assert_eq!(state.creation_stage, CreationStage::Allocated);
}

#[test]
fn curve_allocation_funds_only_sale_inventory_and_locks_creator_tokens() {
    let (_, mint, setup) = deposited();
    let (input, response) = continued(&setup, &mint, 900, 0, 0);
    let state = FactoryState::decode(response.post_state.as_ref().unwrap()).unwrap();
    assert_eq!(state.creation_stage, CreationStage::Allocated);
    let transfers = ata_transfers(&response);
    assert_eq!(
        transfers,
        vec![
            ata::Message::Transfer {
                token_program_id: TOKEN_PROGRAM_ACCOUNT_ID,
                definition: state.token_definition_id,
                to: holding_address(input.receiver.account_id, state.token_definition_id),
                amount: 800
            },
            ata::Message::Transfer {
                token_program_id: TOKEN_PROGRAM_ACCOUNT_ID,
                definition: state.token_definition_id,
                to: holding_address(state.creator_escrow_id, state.token_definition_id),
                amount: 100
            }
        ]
    );
}

#[test]
fn curve_preparation_carries_factory_seed_and_leaves_funding_for_activation() {
    let (_, mint, setup) = deposited();
    let (_, allocated) = continued(&setup, &mint, 900, 0, 0);
    let (input, response) = continued(&setup, &allocated, 0, 800, 100);
    let state = FactoryState::decode(response.post_state.as_ref().unwrap()).unwrap();
    assert_eq!(state.creation_stage, CreationStage::PoolPrepared);
    let call = response
        .sync_messages
        .iter()
        .find(|m| m.to == Actor::new(input.receiver.account_id, id(6)))
        .unwrap();
    let seed = compute_factory_seed(state.namespace, state.launch_salt);
    assert_eq!(response.sync_messages.len(), 1);
    assert_eq!(call.pda_seeds, [seed].into());
    let curve_core::Message::CreatePool {
        allowed_input_token,
        token0_amount,
        token1_amount,
        factory_seed,
        close_on_depletion,
        ending_policy,
        ..
    } = borsh::from_slice(&call.message).unwrap()
    else {
        panic!("prepare")
    };
    assert_eq!(allowed_input_token, Some(1));
    assert_eq!((token0_amount, token1_amount), (800, 0));
    assert_eq!(factory_seed, *seed.as_bytes());
    assert_eq!(close_on_depletion, Some(0));
    assert_eq!(ending_policy, EndingPolicy::Either);
}

fn allowlist_policy() -> curve_core::BuyPolicy {
    let factory = compute_factory_pda(id(40), id(7), [3; 32]);
    let pool = curve_core::compute_pool_pda(id(40), id(6), id(51), id(41), factory);
    curve_core::BuyPolicy::Allowlist(curve_core::AllowlistPolicy {
        version: 1,
        namespace: *id(40).value(),
        sale_policy_id: *pool.value(),
        root: [8; 32],
    })
}

#[test]
fn curve_activation_rejects_a_replaced_or_downgraded_pool_policy() {
    let policy = allowlist_policy();
    let (_, mint, setup) = deposited_with_policy(policy.clone());
    let (_, allocated) = continued(&setup, &mint, 900, 0, 0);
    let (_, prepared) = continued(&setup, &allocated, 0, 800, 100);
    let (input, response) = continued(&setup, &prepared, 0, 800, 100);
    let state = FactoryState::decode(response.post_state.as_ref().unwrap()).unwrap();
    let curve_core::BuyPolicy::Allowlist(mut replacement) = policy else {
        unreachable!()
    };
    replacement.root = [9; 32];
    for policy in [
        curve_core::BuyPolicy::Open,
        curve_core::BuyPolicy::Allowlist(replacement),
    ] {
        let mut saved = pool_state(&state, input.receiver, false);
        saved.buy_policy = policy;
        let next = reply(&input, &response, borsh::to_vec(&saved).unwrap());
        let next_response = handle(&next).unwrap();
        let next = reply(&next, &next_response, holding(state.token_definition_id, 0));
        assert!(matches!(handle(&next), Err(Error::InvalidState)));
    }
}

#[test]
fn curve_allowlist_policy_is_unchanged_through_all_creation_stages() {
    let policy = allowlist_policy();
    let (_, mint, setup) = deposited_with_policy(policy.clone());
    assert_eq!(
        FactoryState::decode(mint.post_state.as_ref().unwrap())
            .unwrap()
            .buy_policy,
        policy
    );
    let (_, allocated) = continued(&setup, &mint, 900, 0, 0);
    assert_eq!(
        FactoryState::decode(allocated.post_state.as_ref().unwrap())
            .unwrap()
            .buy_policy,
        policy
    );
    let (_, prepared) = continued(&setup, &allocated, 0, 800, 100);
    assert_eq!(
        FactoryState::decode(prepared.post_state.as_ref().unwrap())
            .unwrap()
            .buy_policy,
        policy
    );
    let create = prepared
        .sync_messages
        .iter()
        .find_map(|call| borsh::from_slice::<curve_core::Message>(&call.message).ok())
        .unwrap();
    assert!(
        matches!(create, curve_core::Message::CreatePool { buy_policy, .. } if buy_policy == policy)
    );
    let (mut input, mut response) = continued(&setup, &prepared, 0, 800, 100);
    let state = FactoryState::decode(response.post_state.as_ref().unwrap()).unwrap();
    for bytes in [
        borsh::to_vec(&pool_state(&state, input.receiver, false)).unwrap(),
        holding(state.token_definition_id, 0),
    ] {
        input = reply(&input, &response, bytes);
        response = handle(&input).unwrap();
    }
    let active = FactoryState::decode(response.post_state.as_ref().unwrap()).unwrap();
    assert_eq!(active.creation_stage, CreationStage::Active);
    assert_eq!(active.buy_policy, policy);
    assert_eq!(active.ending_policy, EndingPolicy::Either);
}

#[test]
fn curve_activation_grants_funding_only_to_the_factory_token_call() {
    let (input, response) = active();
    let state = FactoryState::decode(response.post_state.as_ref().unwrap()).unwrap();
    assert_eq!(state.creation_stage, CreationStage::Active);
    assert_eq!(
        response.sync_messages[0].to,
        ata_actor(input.receiver.account_id)
    );
    assert_eq!(
        borsh::from_slice::<ata::Message>(&response.sync_messages[0].message).unwrap(),
        ata::Message::Transfer {
            token_program_id: TOKEN_PROGRAM_ACCOUNT_ID,
            definition: state.token_definition_id,
            to: holding_address(state.pool_id, state.token_definition_id),
            amount: 800
        }
    );
    assert_eq!(
        response.sync_messages[1].to,
        Actor::new(state.pool_id, id(6))
    );
    assert_eq!(
        borsh::from_slice::<curve_core::Message>(&response.sync_messages[1].message).unwrap(),
        curve_core::Message::ActivatePool { now: 100 }
    );
}

#[test]
fn public_deposit_and_address_rules_preserve_the_original_factory_contract() {
    assert_eq!(required_deposit(800, 100), Ok(900));
    assert_eq!(required_deposit(0, 100), Err(CreateError::SaleReserveZero));
    assert_eq!(
        required_deposit(u128::MAX, 1),
        Err(CreateError::SupplyOverflow)
    );
    assert_eq!(
        validate_curve_parameters(800, 800, 100),
        Err(CreateError::VirtualTokenReserveNotAboveSaleReserve)
    );
    assert_eq!(
        validate_curve_parameters(800, 1000, 0),
        Err(CreateError::VirtualReserveZero)
    );
    assert_eq!(
        validate_curve_parameters(800, pool::VIRTUAL_RESERVE_BOUND, 100),
        Err(CreateError::VirtualReserveAboveBound)
    );
    assert!(TradeMode::try_from(2).is_err());
    let mut invalid_mode = creation();
    let mut message: Message = borsh::from_slice(&invalid_mode.message).unwrap();
    let Message::CreateFactoryPool { trade_mode, .. } = &mut message else {
        unreachable!()
    };
    *trade_mode = 2;
    invalid_mode.message = borsh::to_vec(&message).unwrap();
    assert_eq!(handle(&invalid_mode).err(), Some(Error::InvalidTerms));
    let addresses = [
        compute_factory_pda(id(40), id(7), [3; 32]),
        id(51),
        compute_mint_pda(id(40), id(7), [3; 32]),
        compute_metadata_pda(id(40), id(7), [3; 32]),
        compute_escrow_pda(id(40), id(7), [3; 32]),
    ];
    for (index, address) in addresses.iter().enumerate() {
        assert!(!addresses[..index].contains(address));
    }
    assert_ne!(
        compute_factory_pda(id(40), id(7), [3; 32]),
        compute_factory_pda(id(41), id(7), [3; 32])
    );
    assert_ne!(
        compute_factory_pda(id(40), id(7), [3; 32]),
        compute_factory_pda(id(40), id(7), [4; 32])
    );
    assert_ne!(
        compute_curve_creator_role_pda(id(40), id(7), [3; 32]),
        compute_curve_creator_role_pda(id(40), id(7), [4; 32])
    );
}

#[test]
fn curve_creation_queues_the_namespace_read_before_its_continuations() {
    let input = creation();
    let response = handle(&input).unwrap();
    Creation::new(&input, &response);
}

#[test]
fn curve_creation_rejects_trailing_bytes() {
    let mut input = creation();
    input.message.push(0);
    assert!(matches!(handle(&input), Err(Error::InvalidMessage)));
}

#[test]
fn curve_creation_checks_the_ending_matrix_before_reads() {
    for ending in [
        EndingPolicy::Manual,
        EndingPolicy::Scheduled,
        EndingPolicy::Depletion,
        EndingPolicy::Either,
    ] {
        for end in [None, Some(400)] {
            let mut input = creation();
            let mut command: Message = borsh::from_slice(&input.message).unwrap();
            if let Message::CreateFactoryPool {
                ending_policy,
                end_timestamp,
                ..
            } = &mut command
            {
                *ending_policy = ending;
                *end_timestamp = end;
            }
            input.message = borsh::to_vec(&command).unwrap();
            let result = handle(&input);
            let valid = match ending {
                EndingPolicy::Manual | EndingPolicy::Depletion => false,
                EndingPolicy::Scheduled | EndingPolicy::Either => end.is_some(),
            };
            if valid {
                let state =
                    FactoryState::decode(result.unwrap().post_state.as_ref().unwrap()).unwrap();
                assert_eq!((state.ending_policy, state.end_timestamp), (ending, end));
            } else {
                assert_eq!(result.err(), Some(Error::InvalidTerms));
            }
        }
    }
}

#[test]
fn curve_timestamp_overflow_rejects_before_setup_reads_or_minting() {
    let mut input = creation();
    let mut command: Message = borsh::from_slice(&input.message).unwrap();
    if let Message::CreateFactoryPool { end_timestamp, .. } = &mut command {
        *end_timestamp = Some(u64::MAX);
    }
    input.message = borsh::to_vec(&command).unwrap();
    assert_eq!(handle(&input).err(), Some(Error::InvalidTerms));
}

#[test]
fn curve_rejects_malformed_saved_policies_before_resuming_setup() {
    let input = creation();
    let response = handle(&input).unwrap();
    let setup = Creation::new(&input, &response);
    let state = FactoryState::decode(response.post_state.as_ref().unwrap()).unwrap();
    for case in 0..3 {
        let mut changed = state.clone();
        match case {
            0 => changed.ending_policy = EndingPolicy::Manual,
            1 => changed.ending_policy = EndingPolicy::Depletion,
            _ => changed.end_timestamp = Some(u64::MAX),
        }
        let bytes = borsh::to_vec(&changed).unwrap();
        assert_eq!(
            FactoryState::decode(&bytes).err(),
            Some(Error::InvalidState)
        );
        let mut input = setup.namespace_reply(&response, config());
        input.pre_state = bytes.into();
        assert_eq!(handle(&input).err(), Some(Error::InvalidState));
    }
}

#[test]
fn curve_activation_rejects_a_valid_direct_pool_ending_policy() {
    let (_, mint, setup) = deposited();
    let (_, allocated) = continued(&setup, &mint, 900, 0, 0);
    let (_, prepared) = continued(&setup, &allocated, 0, 800, 100);
    let (mut input, mut response) = continued(&setup, &prepared, 0, 800, 100);
    let state = FactoryState::decode(response.post_state.as_ref().unwrap()).unwrap();
    let mut saved = pool_state(&state, input.receiver, false);
    saved.pool.ending_policy = EndingPolicy::Manual;
    saved.pool.close_timestamp = None;
    saved.pool.close_on_depletion = None;
    input = reply(&input, &response, borsh::to_vec(&saved).unwrap());
    response = handle(&input).unwrap();
    input = reply(&input, &response, holding(state.token_definition_id, 0));
    assert_eq!(handle(&input).err(), Some(Error::InvalidCustody));
}

#[test]
fn curve_setup_keeps_each_selected_ending_and_its_depletion_side() {
    for ending in [
        EndingPolicy::Scheduled,
        EndingPolicy::Depletion,
        EndingPolicy::Either,
    ] {
        let mut input = creation();
        let mut command: Message = borsh::from_slice(&input.message).unwrap();
        let end = if ending == EndingPolicy::Depletion {
            None
        } else {
            Some(400)
        };
        if let Message::CreateFactoryPool {
            early_close_policy,
            ending_policy,
            end_timestamp,
            ..
        } = &mut command
        {
            if end.is_none() {
                *early_close_policy = EarlyClosePolicy::CreatorControlled;
            }
            *ending_policy = ending;
            *end_timestamp = end;
        }
        input.message = borsh::to_vec(&command).unwrap();
        let (_, response, setup) = mint_from(&input);
        assert_eq!(
            response.validity.timestamps.end(),
            end.map(|end| end * 1000)
        );
        let (_, allocated) = continued(&setup, &response, 900, 0, 0);
        let (_, prepared) = continued(&setup, &allocated, 0, 800, 100);
        let message: curve_core::Message =
            borsh::from_slice(&prepared.sync_messages[0].message).unwrap();
        let expected_side = if ending == EndingPolicy::Scheduled {
            None
        } else {
            Some(0)
        };
        assert!(matches!(message, curve_core::Message::CreatePool {
            ending_policy, close_timestamp, close_on_depletion, token0_amount: 800, token1_amount: 0, ..
        } if ending_policy == ending && close_timestamp == end && close_on_depletion == expected_side));
        let (mut input, mut response) = continued(&setup, &prepared, 0, 800, 100);
        let state = FactoryState::decode(response.post_state.as_ref().unwrap()).unwrap();
        for bytes in [
            borsh::to_vec(&pool_state(&state, input.receiver, false)).unwrap(),
            holding(state.token_definition_id, 0),
        ] {
            input = reply(&input, &response, bytes);
            response = handle(&input).unwrap();
        }
        let active = FactoryState::decode(response.post_state.as_ref().unwrap()).unwrap();
        assert_eq!(active.creation_stage, CreationStage::Active);
        assert_eq!(active.ending_policy, ending);
        assert_eq!(active.end_timestamp, end);
        assert_eq!(active.creator_allocation, 100);
    }
}

#[test]
fn curve_created_event_names_the_launch_and_immutable_terms_once() {
    let input = creation();
    let response = handle(&input).unwrap();
    let state = FactoryState::decode(response.post_state.as_ref().unwrap()).unwrap();
    assert_eq!(
        launch_events(&response),
        vec![SaleEventV1::new(
            *state.namespace.value(),
            PricingEngineV1::Curve,
            EventSubjectV1::Launch {
                factory: *input.receiver.account_id.value(),
                pool: *state.pool_id.value()
            },
            SaleEventKindV1::Created {
                creator: *id(42).value(),
                creator_role: *state.creator_role_id.value(),
                token_definition: *state.token_definition_id.value(),
                collateral_definition: *state.collateral_definition_id.value(),
                sale_inventory: 800,
                creator_allocation: 100,
                collateral_seed: 0,
                start_timestamp: None,
                end_timestamp: Some(400),
                policies: EventPoliciesV1 {
                    ending: EndingPolicy::Either,
                    creator_fee_bps: 0,
                    creator_fee_recipient: [0; 32]
                }
            }
        )]
    );
    let (_, deposited, _) = deposited();
    assert!(deposited.events.is_empty());
    let mut replay = input;
    replay.pre_state = deposited.post_state.unwrap();
    assert_eq!(handle(&replay).err(), Some(Error::AlreadyInitialized));
}

#[test]
fn curve_forwards_the_creator_fee_and_purchase_limit() {
    for rate in [0, 125, 9999] {
        let mut input = creation();
        let mut command: Message = borsh::from_slice(&input.message).unwrap();
        if let Message::CreateFactoryPool {
            creator_fee_bps,
            creator_fee_recipient,
            per_block_token_limit,
            ..
        } = &mut command
        {
            *creator_fee_bps = rate;
            *creator_fee_recipient = id(73);
            *per_block_token_limit = Some(500);
        }
        input.message = borsh::to_vec(&command).unwrap();
        let initial = handle(&input).unwrap();
        let setup = Creation::new(&input, &initial);
        let input = setup.namespace_reply(&initial, config());
        let checked = handle(&input).unwrap();
        let ready = handle(&reply(&input, &checked, definition())).unwrap();
        let mint = setup.finish_deposit(&ready);
        for response in [&checked, &mint] {
            assert_eq!(
                FactoryState::decode(response.post_state.as_ref().unwrap())
                    .unwrap()
                    .creator_fee_bps,
                rate
            );
        }
        let (_, allocated) = continued(&setup, &mint, 900, 0, 0);
        let (_, prepared) = continued(&setup, &allocated, 0, 800, 100);
        let state = FactoryState::decode(prepared.post_state.as_ref().unwrap()).unwrap();
        assert_eq!(state.creator_fee_bps, rate);
        assert_eq!(state.per_block_token_limit, Some(500));
        let prepare = prepared
            .sync_messages
            .iter()
            .find(|call| call.to == Actor::new(input.receiver.account_id, state.curve_program_id))
            .unwrap();
        let curve_core::Message::CreatePool {
            creator_fee_bps,
            creator_fee_recipient,
            per_block_token_limit,
            ..
        } = borsh::from_slice(&prepare.message).unwrap()
        else {
            panic!("expected pool creation");
        };
        assert_eq!(creator_fee_bps, rate);
        assert_eq!(creator_fee_recipient, id(73));
        assert_eq!(per_block_token_limit, Some(500));
        for case in 0..8 {
            let (mut request, response) = continued(&setup, &prepared, 0, 800, 100);
            let mut saved = pool_state(&state, request.receiver, false);
            match case {
                0 => {}
                1 => saved.pool.creator_fee_bps = if rate == 0 { 1 } else { 0 },
                2 => {
                    saved.pool.k += 1;
                    saved.pool.virtual_reserve1 += 1;
                }
                3 => saved.pool.initial_k -= 1,
                4 => saved.creator_fee_recipient = id(74),
                5 => saved.pool.creator_fees_accrued = 1,
                6 => saved.pool.fees_accrued = 1,
                _ => saved.block_allocation.limit = Some(501),
            }
            request = reply(&request, &response, borsh::to_vec(&saved).unwrap());
            let response = handle(&request).unwrap();
            request = reply(&request, &response, holding(state.token_definition_id, 0));
            let result = handle(&request);
            if case == 0 {
                assert_eq!(
                    FactoryState::decode(result.unwrap().post_state.as_ref().unwrap())
                        .unwrap()
                        .creation_stage,
                    CreationStage::Active
                );
            } else {
                assert!(result.is_err(), "rate {rate}, case {case}");
            }
        }
    }
}

#[test]
fn creator_allocation_counts_toward_deposit_but_not_curve_pricing() {
    for allocation in [0, 120, u128::MAX] {
        let mut input = creation();
        let mut command: Message = borsh::from_slice(&input.message).unwrap();
        if let Message::CreateFactoryPool {
            creator_allocation, ..
        } = &mut command
        {
            *creator_allocation = allocation;
        }
        input.message = borsh::to_vec(&command).unwrap();
        let response = handle(&input);
        if allocation == u128::MAX {
            assert_eq!(response.err(), Some(Error::InvalidTerms));
        } else {
            let state =
                FactoryState::decode(response.unwrap().post_state.as_ref().unwrap()).unwrap();
            assert_eq!(state.deposit, 800 + allocation);
            assert_eq!(
                (
                    state.sale_reserve,
                    state.virtual_token_reserve,
                    state.virtual_collateral_reserve
                ),
                (800, 1000, 100)
            );
        }
    }
    assert_eq!(required_deposit(1, u128::MAX - 1), Ok(u128::MAX));
}

#[test]
fn short_curve_sale_still_requires_inclusion_before_expiry() {
    for (now, accepted) in [
        (99, true),
        (100, true),
        (399, true),
        (400, false),
        (u64::MAX, false),
    ] {
        let mut input = creation();
        let mut message: Message = borsh::from_slice(&input.message).unwrap();
        if let Message::CreateFactoryPool { now: hint, .. } = &mut message {
            *hint = now;
        }
        input.message = borsh::to_vec(&message).unwrap();
        let result = handle(&input);
        if accepted {
            let response = result.unwrap();
            assert_eq!(response.validity.timestamps.end(), Some(400_000));
        } else {
            assert_eq!(result.err(), Some(Error::InvalidTerms));
        }
    }
    assert!(validate_curve_expiry(None, u64::MAX).is_ok());
}

#[test]
fn internal_curve_continuation_rejects_a_hint_at_or_after_expiry() {
    let (_, mint, setup) = deposited();
    let mut input = setup.continuation(&mint, LbpCreationStage::Depositing);
    for now in [399, 400, u64::MAX] {
        input.message = borsh::to_vec(&Message::ContinueCreation {
            creator: id(42),
            now,
        })
        .unwrap();
        let result = handle(&input);
        if now < 400 {
            assert_eq!(result.unwrap().validity.timestamps.end(), Some(400_000));
        } else {
            assert_eq!(result.err(), Some(Error::InvalidTerms));
        }
    }
}

#[test]
fn curve_setup_keeps_an_exclusive_expiry_and_no_lower_bound() {
    let input = creation();
    let initial = handle(&input).unwrap();
    let setup = Creation::new(&input, &initial);
    let input = setup.namespace_reply(&initial, config());
    let checked = handle(&input).unwrap();
    let ready = handle(&reply(&input, &checked, definition())).unwrap();
    let mint = setup.finish_deposit(&ready);
    let (_, allocated) = continued(&setup, &mint, 900, 0, 0);
    let (_, prepared) = continued(&setup, &allocated, 0, 800, 100);
    let (mut input, funding) = continued(&setup, &prepared, 0, 800, 100);
    let state = FactoryState::decode(funding.post_state.as_ref().unwrap()).unwrap();
    input = reply(
        &input,
        &funding,
        borsh::to_vec(&pool_state(&state, input.receiver, false)).unwrap(),
    );
    let checked_pool = handle(&input).unwrap();
    let active = handle(&reply(
        &input,
        &checked_pool,
        holding(state.token_definition_id, 0),
    ))
    .unwrap();
    for response in [
        initial,
        checked,
        mint,
        allocated,
        prepared,
        funding,
        checked_pool,
        active,
    ] {
        let window = response.validity.timestamps;
        assert_eq!(window.start(), None);
        assert_eq!(window.end(), Some(400_000));
        assert!(window.is_valid_for(399_999));
        assert!(!window.is_valid_for(400_000));
    }
}

#[test]
fn curve_creation_rejects_invalid_or_unaddressed_creator_fees_before_side_effects() {
    let mut state = FactoryState::decode(active().1.post_state.as_ref().unwrap()).unwrap();
    for (rate, recipient) in [
        (0, state.pool_id),
        (1, state.pool_id),
        (1, AccountId::default()),
        (10_000, id(73)),
        (u16::MAX, id(73)),
    ] {
        let mut input = creation();
        let mut command: Message = borsh::from_slice(&input.message).unwrap();
        if let Message::CreateFactoryPool {
            creator_fee_bps,
            creator_fee_recipient,
            ..
        } = &mut command
        {
            *creator_fee_recipient = recipient;
            *creator_fee_bps = rate;
        }
        input.message = borsh::to_vec(&command).unwrap();
        assert_eq!(handle(&input).err(), Some(Error::InvalidTerms));
        state.creator_fee_recipient = recipient;
        state.creator_fee_bps = rate;
        assert!(state.validate(input.receiver).is_err());
    }
}
