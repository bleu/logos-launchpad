use curve_core::token_custody::token::TokenState;
use fixture::{
    AUTHORITY, CURVE, FACTORY, SALT, TOKEN, ZONE, balance, base_state, curve_call, declare,
    execute, execute_at, execute_with_evidence, factory_fixture, guest, holding_account, id, key,
    rejected_without_changes, role_holder, signed_role_call,
};
use lee::{AccountId, Actor, V03State};
use lez_compat_core::authority;

#[path = "role_authority_guest/atomic_creation.rs"]
mod atomic_creation;
#[path = "role_authority_guest/controls.rs"]
mod controls;
#[path = "role_authority_guest/settlement.rs"]
mod settlement;

#[path = "role_authority_guest/fixture.rs"]
mod fixture;

#[test]
#[ignore = "requires fresh Curve, Role Authority, owner fixture and clock ELFs"]
fn program_controlled_admin_accepts_and_hands_off_to_a_signing_key() {
    const OWNER: AccountId = AccountId::new([18; 32]);
    const RELAY: AccountId = AccountId::new([19; 32]);
    let namespace = key(44);
    let controller = key(50);
    let next_admin = key(51);
    let namespace_id = id(&namespace);
    let role = curve_core::compute_admin_role(namespace_id, CURVE);
    let controller_actor = Actor::new(id(&controller), OWNER);
    let seed = lee_core::program::PdaSeed::new(*id(&controller).value());
    let successor = AccountId::for_public_pda(&OWNER, &seed);
    let (state, mut actors) = base_state(&namespace, &[id(&next_admin)]);
    actors.extend([
        controller_actor,
        Actor::new(successor, CURVE),
        Actor::new(successor, AUTHORITY),
        Actor::new(successor, RELAY),
    ]);
    let mut state = state.with_programs_at(
        [OWNER, RELAY].map(|program| (program, guest("LAUNCHPAD_OWNER_ELF"), true)),
    );
    macro_rules! owner_call {
        ($state:expr, $request:expr) => {
            execute_with_evidence(
                $state,
                controller_actor,
                declare(&actors, &[controller_actor]),
                (AUTHORITY, $request),
                &[&controller],
                vec![lee::PublicAccountEvidence::Pda {
                    program: OWNER,
                    seed,
                }],
                1_000,
            )
        };
    }
    let pda_call = |state: &mut V03State, grant: bool, message: &authority::Message| {
        owner_call!(state, (1_u8, grant, message))
    };
    let relay_call = |state: &mut V03State, message: &authority::Message| {
        owner_call!(
            state,
            (0_u8, RELAY, None::<AccountId>, AUTHORITY, 2_u8, message)
        )
    };
    let nomination = authority::Message::Nominate {
        role,
        next: successor,
    };
    signed_role_call(&mut state, &actors, &namespace, nomination).unwrap();
    assert_eq!(role_holder(&state, role), namespace_id);

    let acceptance = authority::Message::Accept {
        role,
        pda_seed: Some(seed),
    };
    rejected_without_changes(
        &mut state,
        |state| pda_call(state, false, &acceptance),
        "Unauthorized",
    );
    rejected_without_changes(
        &mut state,
        |state| relay_call(state, &acceptance),
        "Unauthorized",
    );
    for pda_seed in [None, Some(lee_core::program::PdaSeed::new([0; 32]))] {
        rejected_without_changes(
            &mut state,
            |state| pda_call(state, true, &authority::Message::Accept { role, pda_seed }),
            "Unauthorized",
        );
    }
    pda_call(&mut state, true, &acceptance).expect("PDA accepts through its owner program");
    assert_eq!(role_holder(&state, role), successor);

    let update_fee = |protocol_fee_bps| curve_core::Message::UpdateFee {
        namespace: namespace_id,
        protocol_fee_bps,
    };
    let forward_fee =
        |protocol_fee_bps| (0_u8, CURVE, None::<AccountId>, update_fee(protocol_fee_bps));
    rejected_without_changes(
        &mut state,
        |state| {
            execute_with_evidence(
                state,
                controller_actor,
                declare(&actors, &[]),
                (AUTHORITY, forward_fee(250)),
                &[],
                vec![controller.evidence()],
                1_000,
            )
        },
        "owner controller must sign",
    );
    owner_call!(&mut state, forward_fee(250)).expect("PDA administrator updates the namespace fee");
    let read_config = |state: &V03State| {
        let config = curve_core::compute_config_pda(namespace_id, CURVE);
        curve_core::Config::decode(state.get_account_by_id(config).data.actor_state(CURVE)).unwrap()
    };
    let config = read_config(&state);
    assert_eq!(config.protocol_fee_bps, 250);

    let nomination = authority::Message::Nominate {
        role,
        next: id(&next_admin),
    };
    rejected_without_changes(
        &mut state,
        |state| signed_role_call(state, &actors, &namespace, nomination.clone()),
        "Unauthorized",
    );
    rejected_without_changes(
        &mut state,
        |state| pda_call(state, false, &nomination),
        "Unauthorized",
    );
    rejected_without_changes(
        &mut state,
        |state| relay_call(state, &nomination),
        "Unauthorized",
    );
    pda_call(&mut state, true, &nomination).expect("PDA administrator nominates a signing key");
    assert_eq!(role_holder(&state, role), successor);
    assert_eq!(read_config(&state), config);

    signed_role_call(
        &mut state,
        &actors,
        &next_admin,
        authority::Message::Accept {
            role,
            pda_seed: None,
        },
    )
    .unwrap();
    assert_eq!(role_holder(&state, role), id(&next_admin));
    assert_eq!(read_config(&state), config);
    rejected_without_changes(
        &mut state,
        |state| owner_call!(state, forward_fee(500)),
        "Unauthorized",
    );
    let next_curve = Actor::new(id(&next_admin), CURVE);
    let next_authority = Actor::new(id(&next_admin), AUTHORITY);
    execute(
        &mut state,
        next_curve,
        declare(&actors, &[next_curve, next_authority]),
        update_fee(500),
        &[&next_admin],
    )
    .expect("new administrator updates the namespace fee");
    assert_eq!(read_config(&state).protocol_fee_bps, 500);
}

#[test]
#[ignore = "requires fresh application, Role Authority, Token/ATA and clock ELFs"]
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
                early_close_policy: curve_core::EarlyClosePolicy::Disabled,
                ending_policy: curve_core::EndingPolicy::Either,
                trade_mode: 0,
                creator_fee_bps: 0,
                creator_fee_recipient: Default::default(),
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
                collateral_definition_id: fixture.collateral,
                creator: id(&creator),
                now: 1,
            },
        )
        .expect("create and fund curve sale");
    let pool = fixture.pool;
    let read_pool = |state: &V03State| {
        curve_core::PoolAccount::decode(state.get_account_by_id(pool).data.actor_state(CURVE))
            .unwrap()
    };
    let saved = read_pool(&fixture.state);
    let expected_owner_program = (
        FACTORY,
        *factory_core::compute_factory_seed(fixture.namespace, SALT).as_bytes(),
    );
    assert!(saved.funded);
    assert_eq!(saved.owner, fixture.factory);
    assert_eq!(saved.owner_program, expected_owner_program);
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
    let inclusion = fixture.inclusion_timestamp_ms;
    let execute_step =
        |state: &mut V03State,
         signer: &_,
         call: launchpad_client::PublicInvocation<authority::Message>| {
            assert_eq!(call.signer_grants(), [Actor::new(id(signer), AUTHORITY)]);
            assert!(call.pda_accounts.is_empty());
            execute_at(
                state,
                call.destination,
                declare(&call.actors, call.signer_grants()),
                call.instruction,
                &[signer],
                inclusion,
            )
        };
    let nominate =
        |next| launchpad_client::build_nominate_role_invocation(role, id(&creator), next);
    let accept = |nominee| launchpad_client::build_accept_role_invocation(role, nominee);

    execute_step(&mut fixture.state, &creator, nominate(id(&successor))).unwrap();
    assert_eq!(role_holder(&fixture.state, role), id(&creator));
    let stranger = key(47);
    rejected_without_changes(
        &mut fixture.state,
        |state| execute_step(state, &stranger, accept(id(&stranger))),
        "Unauthorized",
    );
    execute_step(&mut fixture.state, &creator, nominate(AccountId::default())).unwrap();
    rejected_without_changes(
        &mut fixture.state,
        |state| execute_step(state, &successor, accept(id(&successor))),
        "Unauthorized",
    );
    execute_step(&mut fixture.state, &creator, nominate(id(&successor))).unwrap();
    execute_step(&mut fixture.state, &successor, accept(id(&successor))).unwrap();
    assert_eq!(role_holder(&fixture.state, role), id(&successor));
    assert!(fixture.state.get_account_by_id(fixture.factory).data == factory_before);
    assert!(fixture.state.get_account_by_id(fixture.pool).data == pool_before);
    assert_eq!(
        balance(&fixture.state, escrow, fixture.definition),
        escrow_before
    );

    let before = fixture.state.clone();
    let early_settlement = fixture.call(
        &successor,
        factory_core::Message::WithdrawFactoryProceeds {
            creator: id(&successor),
            now: 1,
        },
    );
    assert!(
        matches!(
            early_settlement,
            Err(lee::error::LeeError::OutOfValidityWindow)
        ),
        "{early_settlement:?}"
    );
    assert!(
        fixture.state == before,
        "creator settled before the sale ended"
    );
    curve_call(
        &mut fixture.state,
        fixture.pool,
        &successor,
        curve_core::Message::SwapExactOutput {
            membership: None,
            amount_out: 100,
            max_amount_in: 112,
            token_in: fixture.collateral,
            now: 1,
        },
    )
    .unwrap();
    assert_eq!(
        balance(&fixture.state, id(&successor), fixture.definition),
        100
    );
    assert_eq!(
        balance(&fixture.state, fixture.pool, fixture.collateral),
        112
    );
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
    fixture.state = fixture.state.clone().with_public_accounts([holding_account(
        id(&successor),
        fixture.definition,
        fixture.collateral,
        100,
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
        matches!(&rejected, Err(lee::error::LeeError::ProgramExecutionFailed(reason)) if reason.contains("account already holds another token state")),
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
                    execute_at(
                        state,
                        Actor::new(fixture.pool, CURVE),
                        declare(&fixture.actors, &[Actor::new(id(&successor), CURVE)]),
                        curve_core::Message::WithdrawReserves { now: 301 },
                        &[&successor],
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
    assert_eq!(
        balance(&fixture.state, id(&successor), fixture.collateral),
        1_000
    );
    assert_eq!(balance(&fixture.state, id(&creator), fixture.definition), 0);
    assert_eq!(
        balance(&fixture.state, fixture.factory, fixture.definition),
        0
    );
    assert_eq!(
        balance(&fixture.state, fixture.factory, fixture.collateral),
        0
    );
    assert_eq!(balance(&fixture.state, fixture.pool, fixture.definition), 0);
    let definition = TokenState::decode(
        fixture
            .state
            .get_account_by_id(fixture.definition)
            .data
            .actor_state(TOKEN),
    )
    .unwrap();
    let TokenState::Definition(definition) = definition else {
        panic!("expected the launch token definition");
    };
    assert_eq!(definition.total_supply, 450);
    assert_eq!(definition.authority, None);
}

#[test]
#[ignore = "requires a fresh LAUNCHPAD_AUTHORITY_ELF and local guest executor"]
fn transfer_only_role_requires_separate_signatures_and_cannot_renounce() {
    let role_key = key(41);
    let first = key(42);
    let next = key(43);
    let role = id(&role_key);
    let role_actor = Actor::new(role, AUTHORITY);
    let first_seat = Actor::new(id(&first), AUTHORITY);
    let next_seat = Actor::new(id(&next), AUTHORITY);
    let wrong_grant = Actor::new(id(&first), CURVE);
    let actors = [role_actor, first_seat, next_seat, wrong_grant];
    let mut state = V03State::new().with_zone(ZONE).with_programs_at(
        [(AUTHORITY, guest("LAUNCHPAD_AUTHORITY_ELF"))]
            .map(|(address, program)| (address, program, true)),
    );
    let bootstrap = authority::Message::BootstrapTransferOnly {
        authority: id(&first),
    };
    for grants in [
        [role_actor].as_slice(),
        &[role_actor, wrong_grant],
        &[first_seat],
    ] {
        rejected_without_changes(
            &mut state,
            |state| {
                execute(
                    state,
                    role_actor,
                    declare(&actors, grants),
                    &bootstrap,
                    &[&role_key, &first],
                )
            },
            "Unauthorized",
        );
    }
    execute(
        &mut state,
        role_actor,
        declare(&actors, &[role_actor, first_seat]),
        bootstrap,
        &[&role_key, &first],
    )
    .unwrap();
    assert_eq!(role_holder(&state, role), id(&first));

    let acceptance = authority::Message::Accept {
        role,
        pda_seed: None,
    };
    rejected_without_changes(
        &mut state,
        |state| signed_role_call(state, &actors, &next, acceptance.clone()),
        "Unauthorized",
    );
    signed_role_call(
        &mut state,
        &actors,
        &first,
        authority::Message::Nominate {
            role,
            next: id(&next),
        },
    )
    .unwrap();
    assert_eq!(role_holder(&state, role), id(&first));
    rejected_without_changes(
        &mut state,
        |state| signed_role_call(state, &actors, &first, acceptance.clone()),
        "Unauthorized",
    );
    let wrong_grant = Actor::new(id(&next), CURVE);
    for grants in [[].as_slice(), &[wrong_grant]] {
        rejected_without_changes(
            &mut state,
            |state| {
                execute(
                    state,
                    next_seat,
                    declare(&actors, grants),
                    &acceptance,
                    &[&next],
                )
            },
            "Unauthorized",
        );
    }
    signed_role_call(&mut state, &actors, &next, acceptance).unwrap();
    assert_eq!(role_holder(&state, role), id(&next));

    rejected_without_changes(
        &mut state,
        |state| {
            signed_role_call(
                state,
                &actors,
                &first,
                authority::Message::Nominate {
                    role,
                    next: id(&first),
                },
            )
        },
        "Unauthorized",
    );
    rejected_without_changes(
        &mut state,
        |state| signed_role_call(state, &actors, &next, authority::Message::Renounce { role }),
        "Unauthorized",
    );
}
