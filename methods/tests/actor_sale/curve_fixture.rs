use super::*;

pub(super) fn seeded_state(
    alice: AccountId,
    bob: AccountId,
    close_timestamp: Option<u64>,
) -> (V03State, AccountId) {
    let salt = [24; 32];
    let factory = factory_core::compute_factory_pda(NAMESPACE, FACTORY, salt);
    let factory_seed = factory_core::compute_factory_seed(NAMESPACE, salt);
    let pool = curve_core::compute_pool_pda(NAMESPACE, CURVE, LAUNCH, COLLATERAL, factory);
    let curve = Program::new(Cow::Borrowed(launchpad_methods::CURVE_ELF)).unwrap();
    let pool_state = PoolAccount {
        creator_fee_recipient: AccountId::default(),
        buy_policy: curve_core::BuyPolicy::Open,
        trade_control: curve_core::TradeControl::Unrestricted,
        early_close: curve_core::EarlyCloseControl::Disabled,
        allowed_input_token: Some(pool::TokenSide::Token1),
        funded: true,
        closure_observed: false,
        block_allocation: Default::default(),
        namespace: NAMESPACE,
        token0_definition_id: LAUNCH,
        token1_definition_id: COLLATERAL,
        owner: factory,
        owner_program: (FACTORY, *factory_seed.as_bytes()),
        pool: pool::Pool::create(pool::PoolCreateParams {
            token0_amount: 4_000,
            token1_amount: 0,
            virtual_reserve0: 10_000,
            virtual_reserve1: 1_000,
            ending_policy: if close_timestamp.is_some() {
                curve_core::EndingPolicy::Either
            } else {
                curve_core::EndingPolicy::Depletion
            },
            creator_fee_bps: 0,
            close_timestamp,
            close_on_depletion: Some(pool::TokenSide::Token0),
        })
        .unwrap(),
    };
    // Seeded funded state does not test sale setup.
    let config = borsh::to_vec(&(
        *b"LZNSCONF",
        3u16,
        NAMESPACE,
        0u16,
        AccountId::new([12; 32]),
        (AccountId::new([13; 32]), false),
    ))
    .unwrap();
    curve_core::Config::decode(&config).unwrap();
    let mut accounts = vec![
        account(Actor::new(pool, CURVE), borsh::to_vec(&pool_state).unwrap()),
        token_definition(LAUNCH, "Launch", 4_000),
        token_definition(COLLATERAL, "Collateral", 10_000),
        account(
            Actor::new(curve_core::compute_config_pda(NAMESPACE, CURVE), CURVE),
            config,
        ),
    ];
    for (owner, definition, balance) in [
        (pool, LAUNCH, 4_000),
        (pool, COLLATERAL, 0),
        (alice, LAUNCH, 0),
        (alice, COLLATERAL, 200),
        (bob, LAUNCH, 0),
        (bob, COLLATERAL, 200),
    ] {
        accounts.push(token_holding(owner, definition, balance));
    }
    (
        V03State::new()
            .with_zone(TEST_ZONE)
            .with_programs_at(token_ata_programs())
            .with_programs_at(
                [
                    (CURVE, curve),
                    (clock_core::clock_account_id(), programs::clock()),
                ]
                .map(|(address, program)| (address, program, true)),
            )
            .with_public_accounts(accounts),
        pool,
    )
}

pub(super) fn buy_transaction(
    state: &V03State,
    pool: AccountId,
    key: &PublicAccountSecret,
    max_amount_in: u128,
    now: u64,
) -> PublicTransaction {
    let buyer = public_account_id(key);
    let actors = vec![
        Actor::new(buyer, CURVE),
        Actor::new(pool, CURVE),
        Actor::new(curve_core::compute_config_pda(NAMESPACE, CURVE), CURVE),
        ata_actor(buyer),
        ata_actor(pool),
        ata_actor(ATA_PROGRAM_ACCOUNT_ID),
        token_actor(LAUNCH),
        token_actor(COLLATERAL),
        holding(pool, LAUNCH),
        holding(pool, COLLATERAL),
        holding(buyer, LAUNCH),
        holding(buyer, COLLATERAL),
        clock_core::clock_actor(),
    ];
    let mut message = Message::try_new(
        Actor::new(buyer, CURVE),
        declarations(actors, &[Actor::new(buyer, CURVE), ata_actor(buyer)]),
        BTreeMap::from([(buyer, state.get_account_by_id(buyer).nonce)]),
        CurveMessage::Execute {
            pool,
            instruction: Box::new(CurveMessage::SwapExactOutput {
                membership: None,
                amount_out: 1_000,
                max_amount_in,
                token_in: COLLATERAL,
                now,
            }),
        },
    )
    .unwrap();
    for owner in [buyer, pool] {
        for asset in [LAUNCH, COLLATERAL] {
            message
                .admission_evidence
                .push(holding_evidence(owner, asset));
        }
    }
    let witnesses = test_witnesses(&message, &[key]);
    PublicTransaction::new(message, witnesses)
}

pub(super) fn buy(
    state: &mut V03State,
    pool: AccountId,
    key: &PublicAccountSecret,
    max_amount_in: u128,
) -> Result<(), lee::error::LeeError> {
    let transaction = buy_transaction(state, pool, key, max_amount_in, 1);
    state
        .transition_from_public_transaction(&transaction, 1, 0)
        .map(|_| ())
}

pub(super) fn curve_factory_env(
    hook: bool,
    configuration: Vec<u8>,
    policy_terms: factory_core::GraduationPolicy,
) -> FixedFactoryEnv {
    curve_factory_env_with_adapter(
        hook,
        configuration,
        policy_terms,
        launchpad_methods::GRADUATION_FAULT_ADAPTER_ELF,
    )
}

fn curve_factory_env_with_adapter(
    hook: bool,
    configuration: Vec<u8>,
    policy_terms: factory_core::GraduationPolicy,
    adapter_elf: &'static [u8],
) -> FixedFactoryEnv {
    curve_factory_env_with_reserve(hook, configuration, policy_terms, adapter_elf, 0)
}

pub(super) fn curve_factory_env_with_reserve(
    hook: bool,
    configuration: Vec<u8>,
    policy_terms: factory_core::GraduationPolicy,
    adapter_elf: &'static [u8],
    graduation_reserve: u128,
) -> FixedFactoryEnv {
    curve_factory_env_with_fee(
        hook,
        configuration,
        policy_terms,
        adapter_elf,
        graduation_reserve,
        [24; 32],
        0,
        curve_core::EarlyClosePolicy::Disabled,
    )
}

#[allow(clippy::too_many_arguments)]
pub(super) fn curve_factory_env_with_fee(
    hook: bool,
    configuration: Vec<u8>,
    policy_terms: factory_core::GraduationPolicy,
    adapter_elf: &'static [u8],
    graduation_reserve: u128,
    salt: [u8; 32],
    protocol_fee_bps: u16,
    early_close_policy: curve_core::EarlyClosePolicy,
) -> FixedFactoryEnv {
    let mut env = curve_factory_fixture(salt);
    let creator = env.creator();
    let pool = env.pool;
    let launch = env.launch;
    let (policy, _) = allowlist_for(pool, creator);
    let create = factory_core::Message::CreateFactoryPool {
        buy_policy: policy.clone(),
        pause_policy: curve_core::PausePolicy::Disabled,
        early_close_policy,
        ending_policy: curve_core::EndingPolicy::Scheduled,
        trade_mode: 0,
        creator_fee_bps: 0,
        creator_fee_recipient: AccountId::default(),
        per_block_token_limit: None,
        graduation_hook_program_id: hook.then_some(LBP_HOOK_PROGRAM),
        graduation_hook_configuration: configuration,
        namespace: NAMESPACE,
        launch_salt: salt,
        name: "Curve".into(),
        uri: "https://example.test/curve".into(),
        graduation_reserve,
        sale_reserve: 4_000,
        graduation_policy: policy_terms,
        creator_allocation: 200,
        virtual_token_reserve: 10_000,
        virtual_collateral_reserve: 1_000,
        end_timestamp: Some(300),
        curve_program_id: CURVE,
        collateral_definition_id: COLLATERAL,
        creator,
        now: 0,
    };
    env.execute(create, 0).unwrap();
    let stored = saved_curve_factory(&env);
    assert_eq!(stored.creation_stage, factory_core::CreationStage::Active);
    assert_eq!(stored.buy_policy, policy);
    assert_eq!(stored.early_close_policy, early_close_policy);
    assert_eq!(stored.ending_policy, curve_core::EndingPolicy::Scheduled);
    assert_eq!(stored.creator_fee_bps, 0u16);
    env.state = clock_state(env.state, 100_000).with_programs_at([(
        LBP_HOOK_PROGRAM,
        Program::new(Cow::Borrowed(adapter_elf)).unwrap(),
        true,
    )]);
    if hook {
        initialize_lbp_adapter(&mut env, factory_core::GraduationIntentKind::Curve);
    }
    if protocol_fee_bps != 0 {
        env.state = fixed_config(env.state, protocol_fee_bps, TREASURY, false);
    }
    let creator = env.creator();
    let mut message = Message::try_new(
        Actor::new(creator, CURVE),
        declarations(
            env.actors.iter().copied(),
            &[Actor::new(creator, CURVE), ata_actor(creator)],
        ),
        BTreeMap::from([(creator, env.state.get_account_by_id(creator).nonce)]),
        CurveMessage::Execute {
            pool,
            instruction: Box::new(CurveMessage::SwapExactOutput {
                membership: Some(env.path.clone()),
                amount_out: 1_000,
                max_amount_in: if protocol_fee_bps == 0 { 112 } else { 120 },
                token_in: COLLATERAL,
                now: 100,
            }),
        },
    )
    .unwrap();
    message
        .admission_evidence
        .push(holding_evidence(creator, launch));
    let witnesses = test_witnesses(&message, &[&env.key]);
    env.state
        .transition_from_public_transaction(&PublicTransaction::new(message, witnesses), 1, 100_000)
        .unwrap();
    env.state = clock_state(env.state, 300_000);
    env
}

pub(super) fn curve_factory_fixture(salt: [u8; 32]) -> FixedFactoryEnv {
    let key = PublicAccountSecret::new([23; 32]);
    let creator = public_account_id(&key);
    let factory = factory_core::compute_factory_pda(NAMESPACE, FACTORY, salt);
    let launch = factory_core::compute_definition_pda(NAMESPACE, FACTORY, salt);
    let mint = factory_core::compute_mint_pda(NAMESPACE, FACTORY, salt);
    let escrow = factory_core::compute_escrow_pda(NAMESPACE, FACTORY, salt);
    let role = factory_core::compute_curve_creator_role_pda(NAMESPACE, FACTORY, salt);
    let pool = curve_core::compute_pool_pda(NAMESPACE, CURVE, launch, COLLATERAL, factory);
    let (_, path) = allowlist_for(pool, creator);
    let state = fixed_config(
        V03State::new()
            .with_zone(TEST_ZONE)
            .with_programs_at(token_ata_programs())
            .with_programs_at(
                ([
                    (
                        FACTORY,
                        Program::new(Cow::Borrowed(launchpad_methods::FACTORY_ELF)).unwrap(),
                    ),
                    (
                        CURVE,
                        Program::new(Cow::Borrowed(launchpad_methods::CURVE_ELF)).unwrap(),
                    ),
                    (
                        factory_core::AUTHORITY_PROGRAM_ACCOUNT_ID,
                        Program::new(Cow::Borrowed(lez_compat_methods::COMPAT_AUTHORITY_ELF))
                            .unwrap(),
                    ),
                ])
                .map(|(address, program)| (address, program, true)),
            )
            .with_public_accounts([
                token_holding(TREASURY, COLLATERAL, 0),
                token_holding(NEXT_TREASURY, COLLATERAL, 0),
                token_definition(COLLATERAL, "Collateral", 10_000),
                token_holding(creator, COLLATERAL, 1_000),
            ]),
        0,
        TREASURY,
        false,
    );
    let mut actors = vec![
        clock_core::clock_actor(),
        holding(TREASURY, COLLATERAL),
        holding(NEXT_TREASURY, COLLATERAL),
        Actor::new(factory, FACTORY),
        Actor::new(pool, CURVE),
        Actor::new(role, factory_core::AUTHORITY_PROGRAM_ACCOUNT_ID),
        Actor::new(creator, factory_core::AUTHORITY_PROGRAM_ACCOUNT_ID),
        Actor::new(curve_core::compute_config_pda(NAMESPACE, CURVE), CURVE),
        token_actor(mint),
        ata_actor(ATA_PROGRAM_ACCOUNT_ID),
        token_actor(launch),
        token_actor(COLLATERAL),
    ];
    for owner in [factory, mint, escrow, pool, creator, role, launch] {
        actors.extend([
            Actor::new(owner, FACTORY),
            Actor::new(owner, CURVE),
            ata_actor(owner),
            holding(owner, launch),
            holding(owner, COLLATERAL),
        ]);
    }
    FixedFactoryEnv {
        state,
        factory,
        pool,
        launch,
        escrow,
        key,
        actors,
        salt,
        path,
    }
}

pub(super) fn saved_curve_factory(env: &FixedFactoryEnv) -> factory_core::FactoryState {
    factory_core::FactoryState::decode(
        env.state
            .get_account_by_id(env.factory)
            .data
            .actor_state(FACTORY),
    )
    .unwrap()
}

pub(super) fn curve_factory_setup_case(
    ending_policy: curve_core::EndingPolicy,
    creator_fee_bps: u16,
    buy_after_setup: bool,
) {
    let key = PublicAccountSecret::new([21; 32]);
    let creator = public_account_id(&key);
    let salt = [24; 32];
    let factory = factory_core::compute_factory_pda(NAMESPACE, FACTORY, salt);
    let launch = factory_core::compute_definition_pda(NAMESPACE, FACTORY, salt);
    let mint = factory_core::compute_mint_pda(NAMESPACE, FACTORY, salt);
    let escrow = factory_core::compute_escrow_pda(NAMESPACE, FACTORY, salt);
    let role = factory_core::compute_curve_creator_role_pda(NAMESPACE, FACTORY, salt);
    let pool = curve_core::compute_pool_pda(NAMESPACE, CURVE, launch, COLLATERAL, factory);
    let (policy, path) = allowlist_for(pool, creator);
    let mut state = fixed_config(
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
                        factory_core::AUTHORITY_PROGRAM_ACCOUNT_ID,
                        Program::new(Cow::Borrowed(lez_compat_methods::COMPAT_AUTHORITY_ELF))
                            .unwrap(),
                    ),
                ]
                .map(|(address, program)| (address, program, true)),
            )
            .with_public_accounts([
                token_definition(COLLATERAL, "Collateral", 10_000),
                token_holding(creator, COLLATERAL, 1_000),
            ]),
        0,
        TREASURY,
        false,
    );
    let mut actors = vec![
        Actor::new(factory, FACTORY),
        Actor::new(pool, CURVE),
        Actor::new(role, factory_core::AUTHORITY_PROGRAM_ACCOUNT_ID),
        Actor::new(creator, factory_core::AUTHORITY_PROGRAM_ACCOUNT_ID),
        Actor::new(curve_core::compute_config_pda(NAMESPACE, CURVE), CURVE),
        token_actor(mint),
        ata_actor(ATA_PROGRAM_ACCOUNT_ID),
        token_actor(launch),
        token_actor(COLLATERAL),
    ];
    for owner in [factory, mint, escrow, pool, creator, role, launch] {
        actors.extend([
            Actor::new(owner, FACTORY),
            Actor::new(owner, CURVE),
            ata_actor(owner),
            holding(owner, launch),
            holding(owner, COLLATERAL),
        ]);
    }
    let mut admission_evidence = factory_pda_evidence(salt, true);
    admission_evidence.push(lee::PublicAccountEvidence::Pda {
        program: CURVE,
        seed: curve_core::compute_pool_pda_seed(NAMESPACE, launch, COLLATERAL, factory),
    });
    for owner in [factory, mint, escrow, pool, creator] {
        for definition in [launch, COLLATERAL] {
            admission_evidence.push(holding_evidence(owner, definition));
        }
    }
    let sale_reserve = 4_000;
    let (graduation_reserve, creator_allocation) = (100, 200);
    let create = factory_core::Message::CreateFactoryPool {
        buy_policy: policy.clone(),
        pause_policy: curve_core::PausePolicy::Disabled,
        early_close_policy: curve_core::EarlyClosePolicy::Disabled,
        ending_policy,
        trade_mode: u8::from(creator_fee_bps > 0),
        creator_fee_bps,
        creator_fee_recipient: CREATOR_FEE_RECIPIENT,
        per_block_token_limit: None,
        graduation_hook_program_id: None,
        graduation_hook_configuration: vec![],
        namespace: NAMESPACE,
        launch_salt: salt,
        name: "Curve".into(),
        uri: "https://example.test/curve".into(),
        graduation_reserve,
        sale_reserve,
        graduation_policy: factory_core::GraduationPolicy::default(),
        creator_allocation,
        virtual_token_reserve: 10_000,
        virtual_collateral_reserve: 1_000,
        end_timestamp: if ending_policy == curve_core::EndingPolicy::Depletion {
            None
        } else {
            Some(400)
        },
        curve_program_id: CURVE,
        collateral_definition_id: COLLATERAL,
        creator,
        now: 1,
    };
    let factory_actor = Actor::new(factory, FACTORY);
    const CYCLE_BUDGET: u64 = 10_000_000;
    let nonce = state.get_account_by_id(creator).nonce;
    let mut message = Message::try_new_with_fees(
        factory_actor,
        declarations(actors.iter().copied(), &creator_grants(creator, FACTORY)),
        BTreeMap::from([(creator, nonce)]),
        create,
        lee::FeeDeclaration::new(creator, CYCLE_BUDGET, 0, 100_000_000),
    )
    .unwrap();
    message.admission_evidence = admission_evidence;
    let witnesses = test_witnesses(&message, &[&key]);
    let transaction = PublicTransaction::new(message, witnesses);
    let (charge, result) = lee::ValidatedStateDiff::from_public_transaction_metered(
        &transaction,
        &state,
        1,
        1_000,
        CYCLE_BUDGET,
    );
    assert!(
        charge.revert.is_none(),
        "setup reverted after {} cycles: {:?}",
        charge.cycles,
        charge.revert
    );
    state.apply_state_diff(result.unwrap()).unwrap();
    let factory_state = factory_core::FactoryState::decode(
        state.get_account_by_id(factory).data.actor_state(FACTORY),
    )
    .unwrap();
    assert_eq!(
        factory_state.creation_stage,
        factory_core::CreationStage::Active
    );
    assert_eq!(factory_state.creator_role_id, role);
    assert_eq!(factory_state.buy_policy, policy);
    let stored =
        PoolAccount::decode(state.get_account_by_id(pool).data.actor_state(CURVE)).unwrap();
    assert!(stored.funded);
    assert_eq!(stored.pool.lifecycle, pool::PoolLifecycle::Open);
    assert_eq!(stored.pool.real_reserve0, sale_reserve);
    assert_eq!(balance(&state, pool, launch), sale_reserve);
    assert_eq!(balance(&state, pool, COLLATERAL), 0);
    assert_eq!(balance(&state, factory, launch), 0);
    assert_eq!(balance(&state, mint, launch), graduation_reserve);
    assert_eq!(balance(&state, escrow, launch), creator_allocation);
    assert_eq!(
        token_supply(&state, launch),
        sale_reserve + graduation_reserve + creator_allocation
    );
    assert_eq!(state.get_account_by_id(creator).nonce.0, nonce.0 + 1);
    eprintln!(
        "single public curve setup: {} cycles, {} cycles left, {} signed transaction bytes (without LEZ envelope tag)",
        charge.cycles,
        CYCLE_BUDGET - charge.cycles,
        borsh::object_length(&transaction).unwrap()
    );
    assert_eq!(stored.pool.ending_policy, ending_policy);
    assert_eq!(stored.pool.creator_fee_bps, creator_fee_bps);
    assert_eq!(stored.creator_fee_recipient, CREATOR_FEE_RECIPIENT);
    assert_eq!(factory_state.creator_fee_recipient, CREATOR_FEE_RECIPIENT);
    if !buy_after_setup {
        return;
    }
    let mut message = Message::try_new(
        Actor::new(creator, CURVE),
        declarations(actors, &[Actor::new(creator, CURVE), ata_actor(creator)]),
        BTreeMap::from([(creator, state.get_account_by_id(creator).nonce)]),
        CurveMessage::Execute {
            pool,
            instruction: Box::new(CurveMessage::SwapExactInput {
                amount_in: 50,
                min_amount_out: 1,
                token_in: COLLATERAL,
                now: 1,
                membership: Some(path),
            }),
        },
    )
    .unwrap();
    message
        .admission_evidence
        .push(holding_evidence(creator, launch));
    let witnesses = test_witnesses(&message, &[&key]);
    let transaction = PublicTransaction::new(message, witnesses);
    let (diff, charge) = lee::ValidatedStateDiff::from_public_transaction_with_cycle_budget(
        &transaction,
        &state,
        1,
        0,
        10_000_000,
    )
    .unwrap();
    eprintln!("created curve allowlist buy cycles: {}", charge.cycles);
    state.apply_state_diff(diff).unwrap();
    assert_eq!(balance(&state, creator, COLLATERAL), 950);
    assert!(balance(&state, creator, launch) > 0);
    assert_eq!(balance(&state, pool, COLLATERAL), 50);
}
