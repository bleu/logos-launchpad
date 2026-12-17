use super::*;

#[test]
fn curve_factory_single_public_setup_metered() {
    curve_factory_setup_case(curve_core::EndingPolicy::Either, 777, false);
}

#[test]
fn weighted_factory_single_public_setup_rolls_back_failed_funding() {
    use factory_core::{
        CreatorAllocationRelease, LbpCreationStage, LbpLaunchState, WeightedInputs,
    };
    for (release, ending_policy) in [
        (
            CreatorAllocationRelease::AfterEnd,
            lbp_core::EndingPolicy::Scheduled,
        ),
        (
            CreatorAllocationRelease::AfterSetup,
            lbp_core::EndingPolicy::Scheduled,
        ),
        (
            CreatorAllocationRelease::AfterEnd,
            lbp_core::EndingPolicy::Either,
        ),
    ] {
        let key = PublicAccountSecret::new([23; 32]);
        let creator = public_account_id(&key);
        let salt = [24; 32];
        let factory = factory_core::compute_factory_pda(NAMESPACE, FACTORY, salt);
        let launch = factory_core::compute_definition_pda(NAMESPACE, FACTORY, salt);
        let mint = factory_core::compute_mint_pda(NAMESPACE, FACTORY, salt);
        let escrow = factory_core::compute_escrow_pda(NAMESPACE, FACTORY, salt);
        let role = factory_core::compute_creator_role_pda(NAMESPACE, FACTORY, salt);
        let pool = lbp_core::compute_pool_pda(NAMESPACE, LBP, launch, COLLATERAL, factory);
        let (policy, path) = allowlist_for(pool, creator);
        let authority = factory_core::AUTHORITY_PROGRAM_ACCOUNT_ID;
        let mut state = V03State::new()
            .with_zone(TEST_ZONE)
            .with_programs_at(token_ata_programs())
            .with_programs_at(
                [
                    (
                        FACTORY,
                        Program::new(Cow::Borrowed(launchpad_methods::FACTORY_ELF)).unwrap(),
                    ),
                    (
                        LBP,
                        Program::new(Cow::Borrowed(launchpad_methods::LBP_ELF)).unwrap(),
                    ),
                    (
                        CURVE,
                        Program::new(Cow::Borrowed(launchpad_methods::CURVE_ELF)).unwrap(),
                    ),
                    (
                        authority,
                        Program::new(Cow::Borrowed(lez_compat_methods::COMPAT_AUTHORITY_ELF))
                            .unwrap(),
                    ),
                    (clock_core::clock_account_id(), programs::clock()),
                ]
                .map(|(address, program)| (address, program, true)),
            )
            .with_public_accounts([
                token_definition(COLLATERAL, "Collateral", 10_000),
                token_holding(creator, COLLATERAL, 99),
            ]);
        state = fixed_config(clock_state(state, 100_000), 100, TREASURY, false);
        let mut actors = vec![
            Actor::new(factory, FACTORY),
            Actor::new(pool, LBP),
            Actor::new(role, authority),
            Actor::new(creator, authority),
            token_actor(mint),
            ata_actor(ATA_PROGRAM_ACCOUNT_ID),
            token_actor(launch),
            token_actor(COLLATERAL),
            Actor::new(curve_core::compute_config_pda(NAMESPACE, CURVE), CURVE),
            clock_core::clock_actor(),
        ];
        for owner in [factory, mint, escrow, pool, creator, role, launch] {
            actors.push(Actor::new(owner, FACTORY));
            actors.push(ata_actor(owner));
            actors.push(holding(owner, launch));
            actors.push(holding(owner, COLLATERAL));
        }
        let signed_create = |state: &V03State, instruction| {
            factory_transaction(
                state,
                factory,
                &actors,
                &key,
                salt,
                launch,
                pool,
                instruction,
            )
        };
        let execute_at = |state: &mut V03State, instruction, timestamp| {
            let transaction = signed_create(state, instruction);
            state.transition_from_public_transaction(&transaction, 1, timestamp)
        };
        let creation = factory_core::Message::CreateWeightedLbp {
            inputs: WeightedInputs {
                per_block_token_limit: Some(800),
                buy_policy: policy.clone(),
                pause_policy: curve_core::PausePolicy::AuthorityControlled,
                early_close_policy: curve_core::EarlyClosePolicy::Disabled,
                ending_policy,
                trade_mode: lbp_core::TradeMode::BuyOnly,
                creator_fee_bps: 0,
                creator_fee_recipient: AccountId::default(),
                graduation_policy: factory_core::GraduationPolicy::default(),
                graduation_hook: None,
                namespace: NAMESPACE,
                launch_salt: salt,
                name: "Weighted".into(),
                uri: "https://example.test/weighted".into(),
                graduation_reserve: 50,
                sale_inventory: 800,
                creator_allocation: 200,
                collateral_seed: 100,
                token_weight_start: 95 * lbp_core::WEIGHT_TOTAL / 100 + 1,
                token_weight_end: lbp_core::WEIGHT_TOTAL / 2,
                start_timestamp: 150,
                end_timestamp: 300,
                allocation_release: release,
                namespace_program_id: CURVE,
                lbp_program_id: LBP,
                collateral_definition_id: COLLATERAL,
                creator,
            },
        };
        let funded = state
            .clone()
            .with_public_accounts([token_holding(creator, COLLATERAL, 100)]);
        for timestamp in [150_001, 299_999, 300_000] {
            let mut rejected = funded.clone();
            assert!(matches!(
                execute_at(&mut rejected, creation.clone(), timestamp),
                Err(lee::error::LeeError::OutOfValidityWindow)
            ));
            assert!(rejected == funded, "late creation changed state or nonce");
        }
        // The saved-clock check also runs when inclusion alone would permit setup.
        let mut future_clock = clock_state(state.clone(), 150_001);
        let unchanged = future_clock.clone();
        assert!(
            matches!(execute_at(&mut future_clock, creation.clone(), 150_000),
            Err(lee::error::LeeError::ProgramExecutionFailed(message)) if message.contains("InvalidTerms"))
        );
        assert!(
            future_clock == unchanged,
            "rejected clock changed creation effects or nonce"
        );
        let nonce = state.get_account_by_id(creator).nonce;
        let transaction = signed_create(&state, creation.clone());
        let (charge, diff) = lee::ValidatedStateDiff::from_public_transaction_metered(
            &transaction,
            &state,
            1,
            100_000,
            10_000_000,
        );
        assert!(
            matches!(
                &charge.revert,
                Some(message) if message.contains("InvalidCustody")
            ),
            "expected insufficient creator seed, got {:?}",
            charge.revert
        );
        let mut signer = state.get_account_by_id(creator);
        signer.nonce.0 += 1;
        let next_key = lee::signature::key_state(&key, KeyType::Schnorr, signer.nonce);
        let signer = signer.with_actor_state(
            lee_core::signing_key::signature_program_id(),
            next_key.encode(),
        );
        let expected = state.clone().with_public_accounts([(creator, signer)]);
        assert!(state.apply_state_diff(diff.unwrap()).unwrap().is_empty());
        assert!(
            state == expected,
            "failed creation committed application changes"
        );

        // A donation cannot replace any part of the creator's seed.
        let mut donated = state
            .clone()
            .with_public_accounts([token_holding(pool, COLLATERAL, 100)]);
        let before = donated.clone();
        assert!(matches!(
            execute_at(&mut donated, creation.clone(), 100_000),
            Err(lee::error::LeeError::ProgramExecutionFailed(message)) if message.contains("InvalidCustody")
        ));
        assert!(donated == before);

        state = state.with_public_accounts([token_holding(creator, COLLATERAL, 100)]);
        if release == CreatorAllocationRelease::AfterSetup {
            let mut rejected =
                state
                    .clone()
                    .with_public_accounts([token_holding(creator, launch, u128::MAX)]);
            let unchanged = rejected.clone();
            assert!(execute_at(&mut rejected, creation.clone(), 100_000).is_err());
            assert!(
                rejected == unchanged,
                "failed allocation credit changed creation effects"
            );
        }
        // Setup must add the creator's whole seed to the preexisting collateral ATA.
        state =
            clock_state(state, 150_000).with_public_accounts([token_holding(pool, COLLATERAL, 41)]);
        let transaction = signed_create(&state, creation);
        let (diff, charge) = lee::ValidatedStateDiff::from_public_transaction_with_cycle_budget(
            &transaction,
            &state,
            1,
            150_000,
            10_000_000,
        )
        .unwrap();
        state.apply_state_diff(diff).unwrap();
        assert_eq!(state.get_account_by_id(creator).nonce.0, nonce.0 + 2);
        eprintln!(
            "single public weighted setup: {} cycles, {} signed transaction bytes",
            charge.cycles,
            borsh::object_length(&transaction).unwrap()
        );
        let launch_state =
            LbpLaunchState::decode(state.get_account_by_id(factory).data.actor_state(FACTORY))
                .unwrap();
        assert_eq!(launch_state.creation_stage, LbpCreationStage::Complete);
        assert_eq!(launch_state.buy_policy, policy);
        assert_eq!(launch_state.ending_policy, ending_policy);
        assert_eq!(launch_state.per_block_token_limit, Some(800));
        assert_eq!(balance(&state, pool, launch), 800);
        assert_eq!(balance(&state, pool, COLLATERAL), 141);
        assert_eq!(balance(&state, mint, launch), 50);
        assert_eq!(balance(&state, creator, COLLATERAL), 0);
        if release == CreatorAllocationRelease::AfterSetup {
            assert_eq!(balance(&state, creator, launch), 200);
        } else {
            assert!(
                state
                    .get_account_by_id(holding(creator, launch).account_id)
                    .data
                    .actor_state(TOKEN_PROGRAM_ACCOUNT_ID)
                    .is_empty()
            );
        }
        assert_eq!(
            balance(&state, escrow, launch),
            if release == CreatorAllocationRelease::AfterEnd {
                200
            } else {
                0
            }
        );
        let sale = fixed_pool(&state, pool);
        assert!(sale.funded);
        assert_eq!(sale.recorded_collateral, 100);
        assert_eq!(sale.factory_owner, factory);
        assert_eq!(sale.factory_program_id, FACTORY);
        assert_eq!(
            sale.factory_seed,
            *factory_core::compute_factory_seed(NAMESPACE, salt).as_bytes()
        );
        assert_eq!(sale.buy_policy, policy);
        assert_eq!(sale.ending_policy, ending_policy);
        assert_eq!(sale.block_allocation.limit, Some(800));
        assert!(matches!(
            sale.mode,
            lbp_core::PoolMode::Weighted {
                pricing_collateral: 100,
                ..
            }
        ));
        state = clock_state(state, 150_000)
            .with_public_accounts([token_holding(creator, COLLATERAL, 1000)]);
        let transaction = fixed_transaction(
            &state,
            pool,
            &key,
            lbp_core::Message::BuyWeightedExactInput {
                membership: Some(path.clone()),
                amount_in: 50,
                min_amount_out: 1,
            },
        );
        let (diff, charge) = lee::ValidatedStateDiff::from_public_transaction_with_cycle_budget(
            &transaction,
            &state,
            2,
            150_000,
            10_000_000,
        )
        .unwrap();
        eprintln!(
            "created weighted allowlist exact-input cycles (upstream clock): {}",
            charge.cycles
        );
        state.apply_state_diff(diff).unwrap();
        let remaining_before_output = balance(&state, pool, launch);
        let creator_before_output = balance(&state, creator, launch);
        assert!(remaining_before_output < 800);
        assert_eq!(balance(&state, creator, COLLATERAL), 950);
        assert_eq!(fixed_pool(&state, pool).buy_policy, policy);
        let transaction = fixed_transaction(
            &state,
            pool,
            &key,
            lbp_core::Message::BuyWeightedExactOutput {
                membership: Some(path),
                amount_out: 10,
                max_amount_in: 100,
            },
        );
        let (diff, charge) = lee::ValidatedStateDiff::from_public_transaction_with_cycle_budget(
            &transaction,
            &state,
            2,
            150_000,
            10_000_000,
        )
        .unwrap();
        eprintln!(
            "created weighted allowlist buy cycles (upstream clock): {}",
            charge.cycles
        );
        state.apply_state_diff(diff).unwrap();
        assert_eq!(balance(&state, pool, launch), remaining_before_output - 10);
        assert_eq!(balance(&state, creator, launch), creator_before_output + 10);
    }
}

#[test]
fn factory_creation_rejects_invalid_ending_matrix_without_state_changes() {
    use curve_core::{EndingPolicy, PausePolicy};
    let key = PublicAccountSecret::new([23; 32]);
    let creator = public_account_id(&key);
    let salt = [24; 32];
    let factory = factory_core::compute_factory_pda(NAMESPACE, FACTORY, salt);
    let launch = factory_core::compute_definition_pda(NAMESPACE, FACTORY, salt);
    let mint = factory_core::compute_mint_pda(NAMESPACE, FACTORY, salt);
    let escrow = factory_core::compute_escrow_pda(NAMESPACE, FACTORY, salt);
    let authority = factory_core::AUTHORITY_PROGRAM_ACCOUNT_ID;
    let mut state = fixed_config(
        clock_state(
            V03State::new()
                .with_zone(TEST_ZONE)
                .with_programs_at(token_ata_programs())
                .with_programs_at(
                    [
                        (
                            FACTORY,
                            Program::new(Cow::Borrowed(launchpad_methods::FACTORY_ELF)).unwrap(),
                        ),
                        (
                            CURVE,
                            Program::new(Cow::Borrowed(launchpad_methods::CURVE_ELF)).unwrap(),
                        ),
                        (
                            LBP,
                            Program::new(Cow::Borrowed(launchpad_methods::LBP_ELF)).unwrap(),
                        ),
                        (
                            authority,
                            Program::new(Cow::Borrowed(lez_compat_methods::COMPAT_AUTHORITY_ELF))
                                .unwrap(),
                        ),
                        (clock_core::clock_account_id(), programs::clock()),
                    ]
                    .map(|(address, program)| (address, program, true)),
                )
                .with_public_accounts([
                    token_definition(COLLATERAL, "Collateral", 1_000),
                    token_holding(creator, COLLATERAL, 1_000),
                ]),
            100_000,
        ),
        333,
        TREASURY,
        false,
    );
    for engine in [CURVE, LBP] {
        let pool = curve_core::compute_pool_pda(NAMESPACE, engine, launch, COLLATERAL, factory);
        let mut actors = vec![
            Actor::new(factory, FACTORY),
            Actor::new(pool, engine),
            Actor::new(curve_core::compute_config_pda(NAMESPACE, CURVE), CURVE),
            token_actor(COLLATERAL),
            token_actor(mint),
            ata_actor(ATA_PROGRAM_ACCOUNT_ID),
            token_actor(launch),
            Actor::new(creator, authority),
            Actor::new(
                factory_core::compute_creator_role_pda(NAMESPACE, FACTORY, salt),
                authority,
            ),
            Actor::new(
                factory_core::compute_curve_creator_role_pda(NAMESPACE, FACTORY, salt),
                authority,
            ),
            clock_core::clock_actor(),
        ];
        for owner in [factory, mint, escrow, pool, creator, launch] {
            actors.extend([
                Actor::new(owner, FACTORY),
                Actor::new(owner, engine),
                ata_actor(owner),
                holding(owner, launch),
                holding(owner, COLLATERAL),
            ]);
        }
        let mut commands = Vec::new();
        if engine == CURVE {
            for (ending_policy, end_timestamp) in [
                (EndingPolicy::Manual, None),
                (EndingPolicy::Depletion, Some(200)),
                (EndingPolicy::Scheduled, None),
                (EndingPolicy::Either, None),
            ] {
                commands.push(factory_core::Message::CreateFactoryPool {
                    buy_policy: curve_core::BuyPolicy::Open,
                    pause_policy: PausePolicy::Disabled,
                    early_close_policy: curve_core::EarlyClosePolicy::Disabled,
                    ending_policy,
                    trade_mode: 0,
                    creator_fee_bps: 0,
                    creator_fee_recipient: AccountId::default(),
                    per_block_token_limit: None,
                    graduation_hook_program_id: None,
                    graduation_hook_configuration: vec![],
                    namespace: NAMESPACE,
                    launch_salt: salt,
                    name: "Curve".into(),
                    uri: "https://example.test/curve".into(),
                    graduation_reserve: 0,
                    sale_reserve: 800,
                    graduation_policy: factory_core::GraduationPolicy::default(),
                    creator_allocation: 200,
                    virtual_token_reserve: 10_000,
                    virtual_collateral_reserve: 1_000,
                    end_timestamp,
                    curve_program_id: CURVE,
                    collateral_definition_id: COLLATERAL,
                    creator,
                    now: 100,
                });
            }
        } else {
            for (ending_policy, end_timestamp) in [
                (EndingPolicy::Manual, None),
                (EndingPolicy::Depletion, Some(200)),
                (EndingPolicy::Scheduled, None),
                (EndingPolicy::Either, None),
            ] {
                commands.push(factory_core::Message::CreateFixedPriceLbp {
                    inputs: factory_core::FixedPriceInputs {
                        per_block_token_limit: None,
                        buy_policy: curve_core::BuyPolicy::Open,
                        pause_policy: PausePolicy::Disabled,
                        early_close_policy: curve_core::EarlyClosePolicy::Disabled,
                        ending_policy,
                        trade_mode: lbp_core::TradeMode::BuyOnly,
                        creator_fee_bps: 0,
                        creator_fee_recipient: AccountId::default(),
                        graduation_policy: factory_core::GraduationPolicy::default(),
                        graduation_hook: None,
                        namespace: NAMESPACE,
                        launch_salt: salt,
                        name: "Fixed".into(),
                        uri: "https://example.test/fixed".into(),
                        graduation_reserve: 0,
                        sale_inventory: 800,
                        creator_allocation: 200,
                        price: lbp_core::FixedPrice {
                            collateral_units: 3,
                            token_units: 2,
                        },
                        start: factory_core::SaleStart::Now { timestamp: 100 },
                        end_timestamp,
                        allocation_release: factory_core::CreatorAllocationRelease::AfterEnd,
                        namespace_program_id: CURVE,
                        lbp_program_id: LBP,
                        collateral_definition_id: COLLATERAL,
                        creator,
                        now: 100,
                    },
                });
            }
            for ending_policy in [EndingPolicy::Depletion, EndingPolicy::Manual] {
                commands.push(factory_core::Message::CreateWeightedLbp {
                    inputs: factory_core::WeightedInputs {
                        per_block_token_limit: None,
                        buy_policy: curve_core::BuyPolicy::Open,
                        pause_policy: PausePolicy::Disabled,
                        early_close_policy: curve_core::EarlyClosePolicy::Disabled,
                        ending_policy,
                        trade_mode: lbp_core::TradeMode::BuyOnly,
                        creator_fee_bps: 0,
                        creator_fee_recipient: AccountId::default(),
                        graduation_policy: factory_core::GraduationPolicy::default(),
                        graduation_hook: None,
                        namespace: NAMESPACE,
                        launch_salt: salt,
                        name: "Weighted".into(),
                        uri: "https://example.test/weighted".into(),
                        graduation_reserve: 0,
                        sale_inventory: 800,
                        creator_allocation: 200,
                        collateral_seed: 100,
                        token_weight_start: lbp_core::WEIGHT_TOTAL / 2,
                        token_weight_end: lbp_core::WEIGHT_TOTAL / 2,
                        start_timestamp: 150,
                        end_timestamp: 300,
                        allocation_release: factory_core::CreatorAllocationRelease::AfterEnd,
                        namespace_program_id: CURVE,
                        lbp_program_id: LBP,
                        collateral_definition_id: COLLATERAL,
                        creator,
                    },
                });
            }
        }
        for command in commands {
            let before = state.clone();
            let nonce = state.get_account_by_id(creator).nonce;
            let mut message = Message::try_new(
                Actor::new(factory, FACTORY),
                declarations(actors.iter().copied(), &creator_grants(creator, FACTORY)),
                BTreeMap::from([(creator, nonce)]),
                command,
            )
            .unwrap();
            message
                .admission_evidence
                .push(lee::PublicAccountEvidence::Pda {
                    program: FACTORY,
                    seed: factory_core::compute_factory_seed(NAMESPACE, salt),
                });
            let witnesses = test_witnesses(&message, &[&key]);
            let rejected = state.transition_from_public_transaction(
                &PublicTransaction::new(message, witnesses),
                1,
                100_000,
            );
            assert!(
                matches!(&rejected, Err(lee::error::LeeError::ProgramExecutionFailed(reason)) if reason.contains("InvalidTerms")),
                "expected policy rejection before creation, got {rejected:?}",
            );
            assert!(
                state == before,
                "invalid policy creation changed runtime state"
            );
            assert_eq!(state.get_account_by_id(creator).nonce, nonce);
        }
    }
}

#[test]
fn curve_short_setup_is_atomic_and_enforces_exclusive_expiry() {
    let salt = [24; 32];
    let mut env = curve_factory_fixture(salt);
    let (factory, pool, launch, creator) = (env.factory, env.pool, env.launch, env.creator());
    let create = factory_core::Message::CreateFactoryPool {
        buy_policy: curve_core::BuyPolicy::Open,
        pause_policy: curve_core::PausePolicy::Disabled,
        early_close_policy: curve_core::EarlyClosePolicy::Disabled,
        ending_policy: curve_core::EndingPolicy::Scheduled,
        trade_mode: 1,
        creator_fee_bps: 0,
        creator_fee_recipient: AccountId::default(),
        per_block_token_limit: None,
        graduation_hook_program_id: None,
        graduation_hook_configuration: vec![],
        namespace: NAMESPACE,
        launch_salt: salt,
        name: "Curve".into(),
        uri: "https://example.test/curve".into(),
        sale_reserve: 800,
        graduation_reserve: 0,
        graduation_policy: factory_core::GraduationPolicy::default(),
        creator_allocation: 0,
        virtual_token_reserve: 1000,
        virtual_collateral_reserve: 100,
        end_timestamp: Some(500),
        curve_program_id: CURVE,
        collateral_definition_id: COLLATERAL,
        creator,
        now: 100,
    };
    let before = env.state.clone();
    let rejected = env.execute_events(create.clone(), 500_000);
    assert!(matches!(
        rejected,
        Err(lee::error::LeeError::OutOfValidityWindow)
    ));
    assert!(env.state == before);

    let events = env.execute_events(create, 499_999).unwrap();
    assert!(matches!(
        sale_event_kinds(&events, FACTORY, launch_subject(factory, pool)).as_slice(),
        [SaleEventKindV1::Created {
            sale_inventory: 800,
            ..
        }]
    ));
    assert!(matches!(
        sale_event_kinds(&events, CURVE, pool_subject(pool)).as_slice(),
        [
            SaleEventKindV1::Prepared { .. },
            SaleEventKindV1::Activated { reserve0: 800, .. }
        ]
    ));
    let stored =
        PoolAccount::decode(env.state.get_account_by_id(pool).data.actor_state(CURVE)).unwrap();
    assert!(stored.funded);
    assert_eq!(stored.owner, factory);
    assert_eq!(
        stored.owner_program,
        (
            FACTORY,
            *factory_core::compute_factory_seed(NAMESPACE, salt).as_bytes()
        )
    );
    assert_eq!(stored.pool.lifecycle, pool::PoolLifecycle::Open);
    assert_eq!(balance(&env.state, pool, launch), 800);
    let before = env.state.clone();
    let result = env.execute(
        factory_core::Message::ContinueCreation { creator, now: 100 },
        499_999,
    );
    assert!(
        matches!(result, Err(lee::error::LeeError::ProgramExecutionFailed(message)) if message.contains("Unauthorized"))
    );
    assert!(env.state == before);
    for _ in 0..3 {
        env.execute(
            factory_core::Message::WithdrawFactoryProceeds { creator, now: 500 },
            500_000,
        )
        .unwrap();
    }
    assert_eq!(balance(&env.state, creator, launch), 800);
}

#[test]
fn standalone_signer_cannot_prepare_a_curve_pool() {
    let mut env = curve_factory_fixture([24; 32]);
    let factory_seed = *factory_core::compute_factory_seed(NAMESPACE, env.salt).as_bytes();
    let pool_seed =
        curve_core::compute_pool_pda_seed(NAMESPACE, env.launch, COLLATERAL, env.factory);
    let create = CurveMessage::CreatePool {
        buy_policy: curve_core::BuyPolicy::Open,
        pause_policy: curve_core::PausePolicy::Disabled,
        early_close_policy: curve_core::EarlyClosePolicy::Disabled,
        ending_policy: curve_core::EndingPolicy::Depletion,
        creator_fee_bps: 0,
        creator_fee_recipient: AccountId::default(),
        per_block_token_limit: None,
        namespace: NAMESPACE,
        token0_definition_id: env.launch,
        token1_definition_id: COLLATERAL,
        allowed_input_token: None,
        token0_amount: 800,
        token1_amount: 0,
        virtual_reserve0: 1_000,
        virtual_reserve1: 100,
        close_timestamp: None,
        close_on_depletion: Some(0),
        factory_seed,
    };
    let pool = Actor::new(env.pool, CURVE);
    for (root, instruction) in [
        (pool, create.clone()),
        (
            Actor::new(env.creator(), CURVE),
            CurveMessage::Execute {
                pool: env.pool,
                instruction: Box::new(create),
            },
        ),
    ] {
        assert_setup_rejected(&mut env.state, &env.key, pool, pool_seed, root, instruction);
    }
}

#[test]
fn standalone_signer_cannot_prepare_fixed_price_or_weighted_pools() {
    let mut env = curve_factory_fixture([24; 32]);
    env.state = env.state.with_programs_at([(
        LBP,
        Program::new(Cow::Borrowed(launchpad_methods::LBP_ELF)).unwrap(),
        true,
    )]);
    let factory_seed = *factory_core::compute_factory_seed(NAMESPACE, env.salt).as_bytes();
    let pool_seed = lbp_core::compute_pool_pda_seed(NAMESPACE, env.launch, COLLATERAL, env.factory);
    let pool = Actor::new(AccountId::for_public_pda(&LBP, &pool_seed), LBP);
    let fixed = lbp_core::Message::PrepareFixedPrice {
        inputs: lbp_core::FixedPricePoolInputs {
            per_block_token_limit: None,
            buy_policy: lbp_core::BuyPolicy::Open,
            pause_policy: lbp_core::PausePolicy::Disabled,
            early_close_policy: curve_core::EarlyClosePolicy::Disabled,
            ending_policy: lbp_core::EndingPolicy::Scheduled,
            trade_mode: lbp_core::TradeMode::BuyOnly,
            creator_fee_bps: 0,
            creator_fee_recipient: AccountId::default(),
            graduation_adapter: None,
            graduation_policy: lbp_core::GraduationPolicy::default(),
            namespace: NAMESPACE,
            namespace_program_id: CURVE,
            factory_program_id: FACTORY,
            factory_seed,
            token_definition_id: env.launch,
            collateral_definition_id: COLLATERAL,
            sale_inventory: 800,
            creator_allocation: 0,
            price: lbp_core::FixedPrice {
                token_units: 2,
                collateral_units: 3,
            },
            start_timestamp: 1,
            end_timestamp: Some(200),
            creator_allocation_release: lbp_core::CreatorAllocationRelease::AfterEnd,
        },
    };
    let weighted = lbp_core::Message::PrepareWeighted {
        inputs: lbp_core::WeightedPoolInputs {
            per_block_token_limit: None,
            buy_policy: lbp_core::BuyPolicy::Open,
            pause_policy: lbp_core::PausePolicy::Disabled,
            early_close_policy: curve_core::EarlyClosePolicy::Disabled,
            ending_policy: lbp_core::EndingPolicy::Scheduled,
            trade_mode: lbp_core::TradeMode::BuyOnly,
            creator_fee_bps: 0,
            creator_fee_recipient: AccountId::default(),
            graduation_adapter: None,
            graduation_policy: lbp_core::GraduationPolicy::default(),
            namespace: NAMESPACE,
            namespace_program_id: CURVE,
            factory_program_id: FACTORY,
            factory_seed,
            token_definition_id: env.launch,
            collateral_definition_id: COLLATERAL,
            sale_inventory: 800,
            collateral_seed: 100,
            creator_allocation: 0,
            token_weight_start: lbp_core::WEIGHT_TOTAL / 2,
            token_weight_end: lbp_core::WEIGHT_TOTAL / 2,
            start_timestamp: 1,
            end_timestamp: 200,
            creator_allocation_release: lbp_core::CreatorAllocationRelease::AfterEnd,
        },
    };
    for prepare in [fixed, weighted] {
        let caller = Actor::new(env.creator(), LBP);
        for (root, instruction) in [
            (pool, prepare.clone()),
            (
                caller,
                lbp_core::Message::Execute {
                    pool: pool.account_id,
                    instruction: Box::new(prepare),
                },
            ),
        ] {
            assert_setup_rejected(&mut env.state, &env.key, pool, pool_seed, root, instruction);
        }
    }
}

fn assert_setup_rejected(
    state: &mut V03State,
    key: &PublicAccountSecret,
    pool: Actor,
    pool_seed: lee_core::program::PdaSeed,
    root: Actor,
    instruction: impl borsh::BorshSerialize,
) {
    let signer = public_account_id(key);
    let caller = Actor::new(signer, pool.program_account_id);
    let mut message = Message::try_new(
        root,
        declarations([pool, caller], &[caller]),
        BTreeMap::from([(signer, state.get_account_by_id(signer).nonce)]),
        instruction,
    )
    .unwrap();
    message.admission_evidence = vec![lee::PublicAccountEvidence::Pda {
        program: pool.program_account_id,
        seed: pool_seed,
    }];
    let witnesses = test_witnesses(&message, &[key]);
    let before = state.clone();
    let result = state.transition_from_public_transaction(
        &PublicTransaction::new(message, witnesses),
        1,
        1_000,
    );
    assert!(
        matches!(result, Err(lee::error::LeeError::ProgramExecutionFailed(ref error)) if error.contains("Unauthorized")),
        "{result:?}"
    );
    assert!(*state == before);
}
