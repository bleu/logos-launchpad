use fixture::{
    AUTHORITY, COLLATERAL, CURVE, FACTORY, LAUNCH, SALT, TOKEN, TREASURY, ZONE, account, balance,
    base_state, curve_call, curve_call_at, declare, execute, execute_with_evidence,
    factory_fixture, guest, holding, id, initial_key, key, rejected_without_changes,
};
use lee::{AccountId, Actor, V03State};
use lez_compat_core::{
    authority,
    token::{self, TokenKind, TokenState},
};

#[path = "role_authority_guest/atomic_creation.rs"]
mod atomic_creation;
#[path = "role_authority_guest/controls.rs"]
mod controls;
#[path = "role_authority_guest/settlement.rs"]
mod settlement;

#[path = "role_authority_guest/fixture.rs"]
mod fixture;

#[test]
#[ignore = "requires fresh application and compatibility ELFs and the pinned clock ELF"]
fn program_controlled_admin_accepts_and_hands_off_to_a_signing_key() {
    let namespace = key(44);
    let controller = key(50);
    let next_admin = key(51);
    let owner_program = AccountId::new([18; 32]);
    let seed = lee_core::program::PdaSeed::new(*id(&controller).value());
    let successor = AccountId::for_public_pda(&owner_program, &seed);
    let namespace_id = id(&namespace);
    let controller_actor = Actor::new(id(&controller), owner_program);
    let (state, mut actors) = base_state(&namespace, &[id(&controller)]);
    actors.extend([
        controller_actor,
        Actor::new(successor, owner_program),
        Actor::new(successor, CURVE),
        Actor::new(successor, AUTHORITY),
    ]);
    let mut state = state.with_programs_at(
        [(owner_program, guest("LAUNCHPAD_OWNER_ELF"))]
            .map(|(address, program)| (address, program, true)),
    );
    execute_with_evidence(
        &mut state,
        Actor::new(namespace_id, CURVE),
        declare(
            &actors,
            &[
                Actor::new(namespace_id, CURVE),
                Actor::new(namespace_id, AUTHORITY),
            ],
        ),
        curve_core::Message::TransferAdmin {
            namespace: namespace_id,
            new_admin: successor,
            candidate: curve_core::AdminCandidate::Pda {
                program_id: owner_program,
                seed: *seed.as_bytes(),
            },
        },
        &[&namespace],
        vec![lee::PublicAccountEvidence::Pda {
            program: owner_program,
            seed,
        }],
        1_000,
    )
    .expect("program-controlled successor accepts its role");
    rejected_without_changes(
        &mut state,
        |state| {
            execute_with_evidence(
                state,
                controller_actor,
                declare(&actors, &[]),
                (
                    CURVE,
                    None::<AccountId>,
                    curve_core::Message::UpdateFee {
                        namespace: namespace_id,
                        protocol_fee_bps: 250,
                    },
                ),
                &[],
                vec![controller.evidence()],
                1_000,
            )
        },
        "owner controller must sign",
    );
    execute(
        &mut state,
        controller_actor,
        declare(&actors, &[controller_actor]),
        (
            CURVE,
            None::<AccountId>,
            curve_core::Message::UpdateFee {
                namespace: namespace_id,
                protocol_fee_bps: 250,
            },
        ),
        &[&controller],
    )
    .expect("successor exercises namespace administration");
    let config_actor = curve_core::compute_config_pda(namespace_id, CURVE);
    let read_config = |state: &V03State| {
        curve_core::Config::decode(
            state
                .get_account_by_id(config_actor)
                .data
                .actor_state(CURVE),
        )
        .unwrap()
    };
    let config = read_config(&state);
    assert_eq!(config.protocol_fee_bps, 250);
    rejected_without_changes(
        &mut state,
        |state| {
            execute(
                state,
                Actor::new(namespace_id, CURVE),
                declare(
                    &actors,
                    &[
                        Actor::new(namespace_id, CURVE),
                        Actor::new(namespace_id, AUTHORITY),
                    ],
                ),
                curve_core::Message::UpdateFee {
                    namespace: namespace_id,
                    protocol_fee_bps: 500,
                },
                &[&namespace],
            )
        },
        "Unauthorized",
    );

    let handoff = |state: &mut V03State, descriptor| {
        execute(
            state,
            controller_actor,
            declare(&actors, &[controller_actor]),
            (
                CURVE,
                None::<AccountId>,
                curve_core::Message::TransferAdmin {
                    namespace: namespace_id,
                    new_admin: id(&next_admin),
                    candidate: curve_core::AdminCandidate::Signer {
                        initial_key: descriptor,
                    },
                },
            ),
            &[&controller],
        )
    };
    rejected_without_changes(
        &mut state,
        |state| handoff(state, initial_key(&controller)),
        "Unauthorized",
    );
    handoff(&mut state, initial_key(&next_admin)).expect("PDA admin transfers to a signing key");
    assert_eq!(read_config(&state), config);

    let update_fee = curve_core::Message::UpdateFee {
        namespace: namespace_id,
        protocol_fee_bps: 500,
    };
    rejected_without_changes(
        &mut state,
        |state| {
            execute(
                state,
                controller_actor,
                declare(&actors, &[controller_actor]),
                (CURVE, None::<AccountId>, &update_fee),
                &[&controller],
            )
        },
        "Unauthorized",
    );
    let next_curve = Actor::new(id(&next_admin), CURVE);
    let next_authority = Actor::new(id(&next_admin), AUTHORITY);
    execute(
        &mut state,
        next_curve,
        declare(&actors, &[next_curve, next_authority]),
        update_fee,
        &[&next_admin],
    )
    .expect("new administrator updates the namespace fee");
    assert_eq!(read_config(&state).protocol_fee_bps, 500);
}

#[test]
#[ignore = "requires fresh application and compatibility ELFs and the pinned clock ELF"]
fn transferred_curve_creator_claims_allocation_and_settles_without_pool_custody() {
    let mut fixture = factory_fixture();
    let creator = key(48);
    let successor = key(49);
    fixture
        .call(
            &creator,
            factory_core::Message::CreateFactoryPool {
                buy_policy: curve_core::BuyPolicy::Open,
                pause_policy: curve_core::PausePolicy::Disabled,
                ending_policy: curve_core::EndingPolicy::Either,
                trade_mode: 0,
                sell_fee_bps: 0,
                per_block_token_limit: None,
                graduation_hook_program_id: None,
                graduation_hook_configuration: vec![],
                namespace: fixture.namespace,
                launch_salt: SALT,
                name: "Sale".into(),
                uri: "ipfs://sale".into(),
                graduation_reserve: 0,
                sale_reserve: 400,
                graduation_policy: launchpad_client::GraduationPolicy::default(),
                creator_allocation: 50,
                virtual_token_reserve: 1_000,
                virtual_collateral_reserve: 1_000,
                end_timestamp: Some(301),
                curve_program_id: CURVE,
                collateral_definition_id: COLLATERAL,
                creator: id(&creator),
                now: 1,
            },
        )
        .expect("create and fund curve sale");
    let saved = curve_core::PoolAccount::decode(
        fixture
            .state
            .get_account_by_id(fixture.pool)
            .data
            .actor_state(CURVE),
    )
    .unwrap();
    assert!(saved.funded);
    assert_eq!(saved.owner, fixture.factory);
    assert_eq!(
        saved.owner_program,
        Some((
            FACTORY,
            *factory_core::compute_factory_seed(fixture.namespace, SALT).as_bytes()
        ))
    );
    assert_eq!(
        balance(&fixture.state, fixture.pool, fixture.definition),
        400
    );
    assert_eq!(
        balance(&fixture.state, fixture.factory, fixture.definition),
        0
    );
    let factory_before = fixture.state.get_account_by_id(fixture.factory).data;
    let pool_before = fixture.state.get_account_by_id(fixture.pool).data;
    let escrow = factory_core::compute_escrow_pda(fixture.namespace, FACTORY, SALT);
    let escrow_before = balance(&fixture.state, escrow, fixture.definition);
    let launch = factory_core::FactoryState::decode(factory_before.actor_state(FACTORY)).unwrap();
    let role = factory_core::compute_curve_creator_role_pda(fixture.namespace, FACTORY, SALT);
    assert_eq!(launch.creator_role_id, role);
    let call =
        launchpad_client::build_transfer_creator_invocation(&launch, id(&creator), id(&successor))
            .unwrap();
    assert_eq!(
        call.signer_grants(),
        [
            Actor::new(id(&creator), AUTHORITY),
            Actor::new(id(&successor), AUTHORITY),
        ]
    );
    let actors = declare(&call.actors, call.signer_grants());
    let evidence = call
        .pda_accounts
        .into_iter()
        .map(|(program, seed)| lee::PublicAccountEvidence::Pda { program, seed })
        .collect();
    execute_with_evidence(
        &mut fixture.state,
        call.destination,
        actors,
        call.instruction,
        &[&creator, &successor],
        evidence,
        fixture.inclusion_timestamp_ms,
    )
    .unwrap();
    assert_eq!(
        authority::current_holder(
            fixture
                .state
                .get_account_by_id(role)
                .data
                .actor_state(AUTHORITY)
                .as_ref()
        )
        .unwrap(),
        id(&successor),
    );
    assert!(fixture.state.get_account_by_id(fixture.factory).data == factory_before);
    assert!(fixture.state.get_account_by_id(fixture.pool).data == pool_before);
    assert_eq!(
        balance(&fixture.state, escrow, fixture.definition),
        escrow_before
    );
    rejected_without_changes(
        &mut fixture.state,
        |state| {
            curve_call(
                state,
                &fixture.actors,
                fixture.pool,
                &successor,
                curve_core::Message::ClosePool { now: 1 },
            )
        },
        "Unauthorized",
    );
    for owner in [id(&creator), id(&successor)] {
        execute(
            &mut fixture.state,
            Actor::new(fixture.definition, TOKEN),
            declare(&fixture.actors, &[]),
            token::Message::Initialize { owner },
            &[],
        )
        .unwrap();
    }
    curve_call(
        &mut fixture.state,
        &fixture.actors,
        fixture.pool,
        &successor,
        curve_core::Message::SwapExactOutput {
            membership: None,
            amount_out: 100,
            max_amount_in: 112,
            token_in: COLLATERAL,
            now: 1,
        },
    )
    .unwrap();
    assert_eq!(
        balance(&fixture.state, id(&successor), fixture.definition),
        100
    );
    assert_eq!(balance(&fixture.state, fixture.pool, COLLATERAL), 112);
    fixture.inclusion_timestamp_ms = 301_000;
    for signer in [&creator, &key(47)] {
        let before = fixture.state.clone();
        let rejected = fixture.call(
            signer,
            factory_core::Message::ClaimCreatorAllocation {
                creator: id(signer),
                now: 301,
            },
        );
        assert!(
            matches!(&rejected, Err(lee::error::LeeError::ProgramExecutionFailed(reason)) if reason.contains("Unauthorized")),
            "{rejected:?}"
        );
        assert!(fixture.state == before, "non-creator claimed allocation");
    }
    let valid_state = fixture.state.clone();
    fixture.state = fixture.state.clone().with_public_accounts([account(
        holding(id(&successor), fixture.definition),
        borsh::to_vec(&TokenState::Holding {
            definition: COLLATERAL,
            owner: id(&successor),
            kind: TokenKind::Fungible,
            balance: 100,
        })
        .unwrap(),
    )]);
    let before = fixture.state.clone();
    let rejected = fixture.call(
        &successor,
        factory_core::Message::ClaimCreatorAllocation {
            creator: id(&successor),
            now: 301,
        },
    );
    assert!(
        matches!(&rejected, Err(lee::error::LeeError::ProgramExecutionFailed(reason)) if reason.contains("WrongDefinition")),
        "{rejected:?}"
    );
    assert!(
        fixture.state == before,
        "failed payout changed allocation, escrow, role state or nonce"
    );
    fixture.state = valid_state;
    fixture
        .call(
            &successor,
            factory_core::Message::ClaimCreatorAllocation {
                creator: id(&successor),
                now: 301,
            },
        )
        .unwrap();
    assert_eq!(
        balance(&fixture.state, id(&successor), fixture.definition),
        150
    );
    for expected_stage in [
        factory_core::SettlementStage::Ready,
        factory_core::SettlementStage::Withdrawn {
            unsold: 300,
            collateral_due: 112,
        },
        factory_core::SettlementStage::Complete,
    ] {
        let before = fixture.state.clone();
        let rejected = fixture.call(
            &creator,
            factory_core::Message::WithdrawFactoryProceeds {
                creator: id(&creator),
                now: 301,
            },
        );
        assert!(
            matches!(&rejected, Err(lee::error::LeeError::ProgramExecutionFailed(reason)) if reason.contains("Unauthorized")),
            "{rejected:?}"
        );
        assert!(fixture.state == before, "former creator changed settlement");
        fixture
            .call(
                &successor,
                factory_core::Message::WithdrawFactoryProceeds {
                    creator: id(&successor),
                    now: 301,
                },
            )
            .unwrap();
        let saved = factory_core::FactoryState::decode(
            fixture
                .state
                .get_account_by_id(fixture.factory)
                .data
                .actor_state(FACTORY),
        )
        .unwrap();
        assert_eq!(saved.settlement_stage, expected_stage);
        if expected_stage == factory_core::SettlementStage::Ready {
            rejected_without_changes(
                &mut fixture.state,
                |state| {
                    curve_call_at(
                        state,
                        &fixture.actors,
                        fixture.pool,
                        &successor,
                        curve_core::Message::WithdrawReserves { now: 301 },
                        301_000,
                    )
                },
                "Unauthorized",
            );
        }
    }
    assert_eq!(
        balance(&fixture.state, id(&successor), fixture.definition),
        450
    );
    assert_eq!(balance(&fixture.state, id(&successor), COLLATERAL), 1_000);
    assert_eq!(balance(&fixture.state, id(&creator), fixture.definition), 0);
    assert_eq!(
        balance(&fixture.state, fixture.factory, fixture.definition),
        0
    );
    assert_eq!(balance(&fixture.state, fixture.factory, COLLATERAL), 0);
    assert_eq!(balance(&fixture.state, fixture.pool, fixture.definition), 0);
    let definition = TokenState::decode(
        fixture
            .state
            .get_account_by_id(fixture.definition)
            .data
            .actor_state(TOKEN),
    )
    .unwrap();
    assert!(matches!(
        definition,
        TokenState::Definition { supply: 450, .. }
    ));
}

#[test]
#[ignore = "requires fresh application and compatibility ELFs and the pinned clock ELF"]
fn transferred_direct_pool_owner_funds_closes_and_receives_reserves() {
    let namespace = key(44);
    let first = key(45);
    let next = key(46);
    let namespace_id = id(&namespace);
    let (mut state, mut actors) = base_state(&namespace, &[id(&first), id(&next)]);
    let pool = curve_core::compute_pool_pda(namespace_id, CURVE, LAUNCH, COLLATERAL, id(&first));
    let role = curve_core::compute_pool_owner_role(namespace_id, pool, CURVE);
    actors.extend([
        Actor::new(pool, CURVE),
        Actor::new(pool, TOKEN),
        Actor::new(role, AUTHORITY),
        holding(pool, LAUNCH),
        holding(pool, COLLATERAL),
    ]);
    curve_call(
        &mut state,
        &actors,
        pool,
        &first,
        curve_core::Message::CreatePool {
            buy_policy: curve_core::BuyPolicy::Open,
            pause_policy: curve_core::PausePolicy::Disabled,
            ending_policy: curve_core::EndingPolicy::Manual,
            sell_fee_bps: 0,
            per_block_token_limit: None,
            namespace: namespace_id,
            token0_definition_id: LAUNCH,
            token1_definition_id: COLLATERAL,
            allowed_input_token: None,
            defer_funding: true,
            token0_amount: 400,
            token1_amount: 100,
            virtual_reserve0: 1_000,
            virtual_reserve1: 1_000,
            close_timestamp: None,
            close_on_depletion: None,
            owner: id(&first),
            owner_program_id: None,
            owner_program_seed: None,
            curve_program_id: CURVE,
            now: 1,
        },
    )
    .unwrap();
    execute(
        &mut state,
        Actor::new(id(&first), AUTHORITY),
        declare(
            &actors,
            &[
                Actor::new(id(&first), AUTHORITY),
                Actor::new(id(&next), AUTHORITY),
            ],
        ),
        authority::Message::Transfer {
            role,
            successor: id(&next),
        },
        &[&first, &next],
    )
    .unwrap();
    rejected_without_changes(
        &mut state,
        |state| {
            curve_call(
                state,
                &actors,
                pool,
                &first,
                curve_core::Message::ActivatePool { now: 1 },
            )
        },
        "Unauthorized",
    );
    curve_call(
        &mut state,
        &actors,
        pool,
        &next,
        curve_core::Message::ActivatePool { now: 1 },
    )
    .unwrap();
    assert_eq!(balance(&state, id(&first), LAUNCH), 1_000);
    assert_eq!(balance(&state, id(&next), LAUNCH), 600);
    assert_eq!(balance(&state, id(&next), COLLATERAL), 900);
    assert_eq!(balance(&state, pool, LAUNCH), 400);
    assert_eq!(balance(&state, pool, COLLATERAL), 100);
    let saved =
        curve_core::PoolAccount::decode(state.get_account_by_id(pool).data.actor_state(CURVE))
            .unwrap();
    assert_eq!(saved.owner, id(&first));
    assert!(saved.owner_program.is_none());
    rejected_without_changes(
        &mut state,
        |state| {
            curve_call(
                state,
                &actors,
                pool,
                &first,
                curve_core::Message::ClosePool { now: 1 },
            )
        },
        "Unauthorized",
    );
    curve_call(
        &mut state,
        &actors,
        pool,
        &next,
        curve_core::Message::ClosePool { now: 1 },
    )
    .unwrap();
    rejected_without_changes(
        &mut state,
        |state| {
            curve_call(
                state,
                &actors,
                pool,
                &first,
                curve_core::Message::WithdrawReserves { now: 1 },
            )
        },
        "Unauthorized",
    );
    curve_call(
        &mut state,
        &actors,
        pool,
        &next,
        curve_core::Message::WithdrawReserves { now: 1 },
    )
    .unwrap();
    assert_eq!(balance(&state, id(&next), LAUNCH), 1_000);
    assert_eq!(balance(&state, id(&next), COLLATERAL), 1_000);
    assert_eq!(balance(&state, pool, LAUNCH), 0);
    assert_eq!(balance(&state, pool, COLLATERAL), 0);
}

#[test]
#[ignore = "requires fresh application and compatibility ELFs and the pinned clock ELF"]
fn program_controlled_direct_pool_owner_pauses_closes_and_receives_reserves() {
    let namespace = key(44);
    let owner = key(45);
    let controller = key(50);
    let owner_program = AccountId::new([18; 32]);
    let seed = lee_core::program::PdaSeed::new(*id(&controller).value());
    let successor = AccountId::for_public_pda(&owner_program, &seed);
    let namespace_id = id(&namespace);
    let pool = curve_core::compute_pool_pda(namespace_id, CURVE, LAUNCH, COLLATERAL, id(&owner));
    let role = curve_core::compute_pool_owner_role(namespace_id, pool, CURVE);
    let (state, mut actors) = base_state(&namespace, &[id(&owner)]);
    let controller_actor = Actor::new(id(&controller), owner_program);
    actors.extend([
        controller_actor,
        Actor::new(successor, owner_program),
        Actor::new(successor, CURVE),
        Actor::new(successor, AUTHORITY),
        Actor::new(pool, CURVE),
        Actor::new(pool, TOKEN),
        Actor::new(role, AUTHORITY),
        holding(pool, LAUNCH),
        holding(pool, COLLATERAL),
        holding(successor, LAUNCH),
        holding(successor, COLLATERAL),
    ]);
    let mut state = state.with_programs_at(
        [(owner_program, guest("LAUNCHPAD_OWNER_ELF"))]
            .map(|(address, program)| (address, program, true)),
    );
    curve_call(
        &mut state,
        &actors,
        pool,
        &owner,
        curve_core::Message::CreatePool {
            buy_policy: curve_core::BuyPolicy::Open,
            pause_policy: curve_core::PausePolicy::AuthorityControlled,
            ending_policy: curve_core::EndingPolicy::Manual,
            sell_fee_bps: 0,
            per_block_token_limit: None,
            namespace: namespace_id,
            token0_definition_id: LAUNCH,
            token1_definition_id: COLLATERAL,
            allowed_input_token: None,
            defer_funding: false,
            token0_amount: 400,
            token1_amount: 100,
            virtual_reserve0: 1_000,
            virtual_reserve1: 1_000,
            close_timestamp: None,
            close_on_depletion: None,
            owner: id(&owner),
            owner_program_id: None,
            owner_program_seed: None,
            curve_program_id: CURVE,
            now: 1,
        },
    )
    .expect("create and fund direct pool");
    let holder = Actor::new(id(&owner), AUTHORITY);
    execute_with_evidence(
        &mut state,
        holder,
        declare(&actors, &[holder]),
        authority::Message::TransferPda {
            role,
            program: owner_program,
            seed,
        },
        &[&owner],
        vec![lee::PublicAccountEvidence::Pda {
            program: owner_program,
            seed,
        }],
        1_000,
    )
    .expect("program-controlled successor accepts the pool owner role");
    rejected_without_changes(
        &mut state,
        |state| {
            curve_call(
                state,
                &actors,
                pool,
                &owner,
                curve_core::Message::ClosePool { now: 1 },
            )
        },
        "Unauthorized",
    );

    let owner_call = |state: &mut V03State, instruction| {
        execute(
            state,
            controller_actor,
            declare(&actors, &[controller_actor]),
            (
                CURVE,
                None::<AccountId>,
                curve_core::Message::Execute {
                    pool,
                    instruction: Box::new(instruction),
                },
            ),
            &[&controller],
        )
    };
    let read_pool = |state: &V03State| {
        curve_core::PoolAccount::decode(state.get_account_by_id(pool).data.actor_state(CURVE))
            .unwrap()
    };
    owner_call(&mut state, curve_core::Message::SetPaused { paused: true })
        .expect("PDA owner pauses the funded pool");
    assert!(read_pool(&state).trade_control.is_paused());
    owner_call(&mut state, curve_core::Message::ClosePool { now: 1 })
        .expect("PDA owner closes the pool");
    assert!(read_pool(&state).closure_observed);

    for definition in [LAUNCH, COLLATERAL] {
        execute(
            &mut state,
            Actor::new(definition, TOKEN),
            declare(&actors, &[]),
            token::Message::Initialize { owner: successor },
            &[],
        )
        .unwrap();
    }
    owner_call(&mut state, curve_core::Message::WithdrawReserves { now: 1 })
        .expect("PDA owner withdraws the reserves");
    assert_eq!(balance(&state, successor, LAUNCH), 400);
    assert_eq!(balance(&state, successor, COLLATERAL), 100);
    assert_eq!(balance(&state, pool, LAUNCH), 0);
    assert_eq!(balance(&state, pool, COLLATERAL), 0);
}

#[test]
#[ignore = "requires fresh application and compatibility ELFs and the pinned clock ELF"]
fn another_namespace_pool_role_and_namespace_admin_cannot_fund_a_pool() {
    let namespace = key(53);
    let other_namespace = key(54);
    let owner = key(55);
    let other_owner = key(56);
    let (mut state, mut actors) = base_state(&namespace, &[id(&owner), id(&other_owner)]);
    actors.extend([
        Actor::new(id(&other_namespace), CURVE),
        Actor::new(id(&other_namespace), AUTHORITY),
        Actor::new(
            curve_core::compute_config_pda(id(&other_namespace), CURVE),
            CURVE,
        ),
        Actor::new(
            curve_core::compute_admin_role(id(&other_namespace), CURVE),
            AUTHORITY,
        ),
    ]);
    execute(
        &mut state,
        Actor::new(id(&other_namespace), CURVE),
        declare(
            &actors,
            &[
                Actor::new(id(&other_namespace), CURVE),
                Actor::new(id(&other_namespace), AUTHORITY),
            ],
        ),
        curve_core::Message::InitializeNamespace {
            namespace: id(&other_namespace),
            protocol_fee_bps: 0,
            treasury: TREASURY,
        },
        &[&other_namespace],
    )
    .unwrap();
    let mut pools = vec![];
    for (namespace, owner) in [
        (id(&namespace), &owner),
        (id(&other_namespace), &other_owner),
    ] {
        let pool = curve_core::compute_pool_pda(namespace, CURVE, LAUNCH, COLLATERAL, id(owner));
        actors.extend([
            Actor::new(pool, CURVE),
            Actor::new(pool, TOKEN),
            holding(pool, LAUNCH),
            holding(pool, COLLATERAL),
            Actor::new(
                curve_core::compute_pool_owner_role(namespace, pool, CURVE),
                AUTHORITY,
            ),
        ]);
        curve_call(
            &mut state,
            &actors,
            pool,
            owner,
            curve_core::Message::CreatePool {
                buy_policy: curve_core::BuyPolicy::Open,
                pause_policy: curve_core::PausePolicy::Disabled,
                ending_policy: curve_core::EndingPolicy::Manual,
                sell_fee_bps: 0,
                per_block_token_limit: None,
                namespace,
                token0_definition_id: LAUNCH,
                token1_definition_id: COLLATERAL,
                allowed_input_token: None,
                defer_funding: true,
                token0_amount: 400,
                token1_amount: 100,
                virtual_reserve0: 1_000,
                virtual_reserve1: 1_000,
                close_timestamp: None,
                close_on_depletion: None,
                owner: id(owner),
                owner_program_id: None,
                owner_program_seed: None,
                curve_program_id: CURVE,
                now: 1,
            },
        )
        .unwrap();
        pools.push(pool);
    }
    for wrong_holder in [&other_owner, &namespace, &other_namespace] {
        rejected_without_changes(
            &mut state,
            |state| {
                curve_call(
                    state,
                    &actors,
                    pools[0],
                    wrong_holder,
                    curve_core::Message::ActivatePool { now: 1 },
                )
            },
            "Unauthorized",
        );
    }
    curve_call(
        &mut state,
        &actors,
        pools[0],
        &owner,
        curve_core::Message::ActivatePool { now: 1 },
    )
    .unwrap();
    curve_call(
        &mut state,
        &actors,
        pools[1],
        &other_owner,
        curve_core::Message::ActivatePool { now: 1 },
    )
    .unwrap();
    assert_eq!(balance(&state, pools[0], LAUNCH), 400);
    assert_eq!(balance(&state, pools[1], LAUNCH), 400);
}

#[test]
#[ignore = "requires a fresh LAUNCHPAD_AUTHORITY_ELF and local guest executor"]
fn transfer_only_role_requires_successor_consent_and_cannot_renounce() {
    let role_key = key(41);
    let first = key(42);
    let next = key(43);
    let role = id(&role_key);
    let actors = vec![
        Actor::new(role, AUTHORITY),
        Actor::new(id(&first), AUTHORITY),
        Actor::new(id(&next), AUTHORITY),
    ];
    let mut state = V03State::new()
        .with_zone(ZONE)
        .with_programs_at(
            [(AUTHORITY, guest("LAUNCHPAD_AUTHORITY_ELF"))]
                .map(|(address, program)| (address, program, true)),
        )
        .with_public_accounts([account(actors[2], vec![])]);
    execute(
        &mut state,
        actors[0],
        declare(&actors, &actors[..2]),
        authority::Message::BootstrapTransferOnly {
            authority: id(&first),
        },
        &[&role_key, &first],
    )
    .unwrap();

    let before = state.clone();
    let rejected = execute(
        &mut state,
        actors[1],
        declare(&actors, &[actors[1]]),
        authority::Message::Transfer {
            role,
            successor: id(&next),
        },
        &[&first],
    );
    assert!(
        matches!(&rejected, Err(lee::error::LeeError::ProgramExecutionFailed(reason)) if reason.contains("Unauthorized")),
        "{rejected:?}"
    );
    assert!(
        state == before,
        "missing successor consent changed runtime state"
    );

    execute(
        &mut state,
        actors[1],
        declare(&actors, &actors[1..]),
        authority::Message::Transfer {
            role,
            successor: id(&next),
        },
        &[&first, &next],
    )
    .unwrap();
    let before = state.clone();
    let rejected = execute(
        &mut state,
        actors[1],
        declare(&actors, &[actors[1]]),
        authority::Message::Transfer {
            role,
            successor: id(&first),
        },
        &[&first],
    );
    assert!(
        matches!(&rejected, Err(lee::error::LeeError::ProgramExecutionFailed(reason)) if reason.contains("Unauthorized")),
        "{rejected:?}"
    );
    assert!(state == before, "former holder changed runtime state");

    let rejected = execute(
        &mut state,
        actors[2],
        declare(&actors, &[actors[2]]),
        authority::Message::Renounce { role },
        &[&next],
    );
    assert!(
        matches!(&rejected, Err(lee::error::LeeError::ProgramExecutionFailed(reason)) if reason.contains("Unauthorized")),
        "{rejected:?}"
    );
    assert!(state == before, "renounce changed transfer-only role state");
}
