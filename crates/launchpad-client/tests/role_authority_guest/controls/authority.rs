use super::{admin_call, create_controls_sale, emergency_key, namespace_config};
use crate::fixture::{
    AUTHORITY, CURVE, TREASURY, balance, base_state, curve_call, curve_sale_fixture, id, key,
    rejected_without_changes, role_holder, signed_role_call,
};
use launchpad_client::build_set_factory_paused_invocation;
use lee::{AccountId, Actor};
use lez_compat_core::authority::Message as AuthorityMessage;

#[test]
#[ignore = "requires fresh Curve, Role Authority and clock ELFs"]
fn namespace_admin_updates_fee_and_treasury_with_validation_and_authority_checks() {
    let namespace = key(60);
    let outsider = key(61);
    let namespace_id = id(&namespace);
    let (mut state, actors) = base_state(&namespace, &[id(&outsider)]);
    for message in [
        curve_core::Message::UpdateFee {
            namespace: namespace_id,
            protocol_fee_bps: 250,
        },
        curve_core::Message::UpdateTreasury {
            namespace: namespace_id,
            treasury: id(&outsider),
        },
    ] {
        rejected_without_changes(
            &mut state,
            |state| admin_call(state, &actors, &outsider, message.clone()),
            "Unauthorized",
        );
        admin_call(&mut state, &actors, &namespace, message).unwrap();
    }
    let config = namespace_config(&state, namespace_id);
    assert_eq!(config.protocol_fee_bps, 250);
    assert_eq!(config.treasury, id(&outsider));
    for (message, reason) in [
        (
            curve_core::Message::UpdateFee {
                namespace: namespace_id,
                protocol_fee_bps: 10_000,
            },
            "InvalidFee",
        ),
        (
            curve_core::Message::UpdateTreasury {
                namespace: namespace_id,
                treasury: AccountId::default(),
            },
            "InvalidTreasury",
        ),
    ] {
        rejected_without_changes(
            &mut state,
            |state| admin_call(state, &actors, &namespace, message),
            reason,
        );
    }
}

#[test]
#[ignore = "requires fresh Curve, Role Authority and clock ELFs"]
fn signer_admin_handoff_preserves_other_roles_and_keeps_the_current_admin_until_acceptance() {
    let namespace = key(60);
    let successor = key(61);
    let other = key(62);
    let emergency = emergency_key();
    let namespace_id = id(&namespace);
    let (mut state, mut actors) =
        base_state(&namespace, &[id(&successor), id(&other), id(&emergency)]);
    actors.extend([
        Actor::new(curve_core::compute_config_pda(id(&other), CURVE), CURVE),
        Actor::new(curve_core::compute_admin_role(id(&other), CURVE), AUTHORITY),
    ]);
    admin_call(
        &mut state,
        &actors,
        &other,
        curve_core::Message::InitializeNamespace {
            namespace: id(&other),
            protocol_fee_bps: 50,
            treasury: TREASURY,
        },
    )
    .unwrap();
    admin_call(
        &mut state,
        &actors,
        &emergency,
        curve_core::Message::SetFrozen {
            namespace: namespace_id,
            frozen: true,
        },
    )
    .unwrap();
    let role = curve_core::compute_admin_role(namespace_id, CURVE);
    signed_role_call(
        &mut state,
        &actors,
        &namespace,
        AuthorityMessage::Nominate {
            role,
            next: id(&successor),
        },
    )
    .unwrap();
    assert_eq!(role_holder(&state, role), namespace_id);
    let fee = curve_core::Message::UpdateFee {
        namespace: namespace_id,
        protocol_fee_bps: 75,
    };
    rejected_without_changes(
        &mut state,
        |state| admin_call(state, &actors, &successor, fee.clone()),
        "Unauthorized",
    );
    admin_call(&mut state, &actors, &namespace, fee).unwrap();
    signed_role_call(
        &mut state,
        &actors,
        &successor,
        AuthorityMessage::Accept {
            role,
            pda_seed: None,
        },
    )
    .unwrap();
    assert_eq!(role_holder(&state, role), id(&successor));
    for signer in [&namespace, &other] {
        rejected_without_changes(
            &mut state,
            |state| {
                admin_call(
                    state,
                    &actors,
                    signer,
                    curve_core::Message::UpdateFee {
                        namespace: namespace_id,
                        protocol_fee_bps: 100,
                    },
                )
            },
            "Unauthorized",
        );
    }
    admin_call(
        &mut state,
        &actors,
        &successor,
        curve_core::Message::UpdateFee {
            namespace: namespace_id,
            protocol_fee_bps: 100,
        },
    )
    .unwrap();
    admin_call(
        &mut state,
        &actors,
        &successor,
        curve_core::Message::RenounceAdmin {
            namespace: namespace_id,
        },
    )
    .unwrap();
    for signer in [&namespace, &successor, &emergency] {
        rejected_without_changes(
            &mut state,
            |state| {
                admin_call(
                    state,
                    &actors,
                    signer,
                    curve_core::Message::UpdateTreasury {
                        namespace: namespace_id,
                        treasury: id(&successor),
                    },
                )
            },
            "Renounced",
        );
    }
    let config = namespace_config(&state, namespace_id);
    assert_eq!(config.protocol_fee_bps, 100);
    assert_eq!(config.treasury, TREASURY);
    assert!(config.emergency.is_frozen);
    assert_eq!(config.emergency.authority(), id(&emergency));
    let other_config = namespace_config(&state, id(&other));
    assert_eq!(other_config.protocol_fee_bps, 50);
    assert!(!other_config.emergency.is_frozen);
    admin_call(
        &mut state,
        &actors,
        &other,
        curve_core::Message::UpdateFee {
            namespace: id(&other),
            protocol_fee_bps: 200,
        },
    )
    .unwrap();
    admin_call(
        &mut state,
        &actors,
        &emergency,
        curve_core::Message::SetFrozen {
            namespace: namespace_id,
            frozen: false,
        },
    )
    .unwrap();
    assert!(!namespace_config(&state, namespace_id).emergency.is_frozen);
}

#[test]
#[ignore = "requires fresh Curve, Role Authority and clock ELFs"]
fn emergency_transfer_preserves_freeze_and_all_noop_calls_require_current_authority() {
    let namespace = key(60);
    let successor = key(61);
    let emergency = emergency_key();
    let ns = id(&namespace);
    let (mut state, actors) = base_state(&namespace, &[id(&successor), id(&emergency)]);
    assert!(!namespace_config(&state, ns).emergency.is_frozen);
    for frozen in [false, true, true] {
        rejected_without_changes(
            &mut state,
            |state| {
                admin_call(
                    state,
                    &actors,
                    &namespace,
                    curve_core::Message::SetFrozen {
                        namespace: ns,
                        frozen,
                    },
                )
            },
            "Unauthorized",
        );
        admin_call(
            &mut state,
            &actors,
            &emergency,
            curve_core::Message::SetFrozen {
                namespace: ns,
                frozen,
            },
        )
        .unwrap();
    }
    for new_authority in [id(&emergency), id(&successor)] {
        rejected_without_changes(
            &mut state,
            |state| {
                admin_call(
                    state,
                    &actors,
                    &namespace,
                    curve_core::Message::TransferEmergencyAuthority {
                        namespace: ns,
                        new_authority,
                    },
                )
            },
            "Unauthorized",
        );
        admin_call(
            &mut state,
            &actors,
            &emergency,
            curve_core::Message::TransferEmergencyAuthority {
                namespace: ns,
                new_authority,
            },
        )
        .unwrap();
    }
    let config = namespace_config(&state, ns);
    assert!(config.emergency.is_frozen);
    assert_eq!(config.emergency.authority(), id(&successor));
    for message in [
        curve_core::Message::SetFrozen {
            namespace: ns,
            frozen: true,
        },
        curve_core::Message::TransferEmergencyAuthority {
            namespace: ns,
            new_authority: id(&successor),
        },
    ] {
        rejected_without_changes(
            &mut state,
            |state| admin_call(state, &actors, &emergency, message),
            "Unauthorized",
        );
    }
    rejected_without_changes(
        &mut state,
        |state| {
            admin_call(
                state,
                &actors,
                &successor,
                curve_core::Message::TransferEmergencyAuthority {
                    namespace: ns,
                    new_authority: AccountId::default(),
                },
            )
        },
        "Unauthorized",
    );
    admin_call(
        &mut state,
        &actors,
        &successor,
        curve_core::Message::TransferEmergencyAuthority {
            namespace: ns,
            new_authority: id(&successor),
        },
    )
    .unwrap();
    for frozen in [false, false] {
        admin_call(
            &mut state,
            &actors,
            &successor,
            curve_core::Message::SetFrozen {
                namespace: ns,
                frozen,
            },
        )
        .unwrap();
    }
    assert!(!namespace_config(&state, ns).emergency.is_frozen);
}

#[test]
#[ignore = "requires fresh application, Role Authority, Token/ATA and clock ELFs"]
fn namespace_freeze_and_emergency_transfer_do_not_control_another_namespace_sale() {
    let mut first = crate::fixture::factory_fixture_with_supply(900);
    first.actors.push(Actor::new(id(&emergency_key()), CURVE));
    create_controls_sale(
        &mut first,
        1,
        None,
        curve_core::EarlyClosePolicy::CreatorControlled,
    );
    let second_admin = key(63);
    let second_namespace = id(&second_admin);
    let participant = key(49);
    let emergency = emergency_key();
    first.actors.extend([
        Actor::new(second_namespace, CURVE),
        Actor::new(second_namespace, AUTHORITY),
        Actor::new(
            curve_core::compute_config_pda(second_namespace, CURVE),
            CURVE,
        ),
        Actor::new(
            curve_core::compute_admin_role(second_namespace, CURVE),
            AUTHORITY,
        ),
    ]);
    admin_call(
        &mut first.state,
        &first.actors,
        &second_admin,
        curve_core::Message::InitializeNamespace {
            namespace: second_namespace,
            protocol_fee_bps: 0,
            treasury: TREASURY,
        },
    )
    .unwrap();
    let mut second = curve_sale_fixture(
        first.state,
        first.actors,
        second_namespace,
        first.definition,
        first.collateral,
        &[id(&key(48)), id(&participant)],
    );
    create_controls_sale(
        &mut second,
        1,
        None,
        curve_core::EarlyClosePolicy::CreatorControlled,
    );
    assert_ne!(first.pool, second.pool);
    let pause_second = build_set_factory_paused_invocation(second.sale(), id(&participant), true);
    let state = &mut second.state;
    let actors = &second.actors;
    admin_call(
        state,
        actors,
        &emergency,
        curve_core::Message::SetFrozen {
            namespace: first.namespace,
            frozen: true,
        },
    )
    .unwrap();
    admin_call(
        state,
        actors,
        &emergency,
        curve_core::Message::TransferEmergencyAuthority {
            namespace: first.namespace,
            new_authority: id(&participant),
        },
    )
    .unwrap();
    rejected_without_changes(
        state,
        |state| {
            admin_call(
                state,
                actors,
                &participant,
                curve_core::Message::SetFrozen {
                    namespace: second_namespace,
                    frozen: true,
                },
            )
        },
        "Unauthorized",
    );
    rejected_without_changes(
        state,
        |state| {
            admin_call(
                state,
                actors,
                &second_admin,
                curve_core::Message::UpdateFee {
                    namespace: first.namespace,
                    protocol_fee_bps: 100,
                },
            )
        },
        "Unauthorized",
    );
    rejected_without_changes(
        state,
        |state| {
            crate::fixture::execute_invocation(
                state,
                &pause_second,
                &[&participant],
                second.inclusion_timestamp_ms,
            )
        },
        "Unauthorized",
    );
    let first_config = namespace_config(state, first.namespace);
    let second_config = namespace_config(state, second_namespace);
    assert!(first_config.emergency.is_frozen);
    assert_eq!(first_config.emergency.authority(), id(&participant));
    assert!(!second_config.emergency.is_frozen);
    assert_eq!(second_config.emergency.authority(), id(&emergency));

    let buy = curve_core::Message::SwapExactInput {
        membership: None,
        amount_in: 100,
        min_amount_out: 90,
        token_in: second.collateral,
        now: 1,
    };
    rejected_without_changes(
        state,
        |state| curve_call(state, first.pool, &participant, buy.clone()),
        "Frozen",
    );
    curve_call(state, second.pool, &participant, buy).unwrap();
    assert_eq!(balance(state, second.pool, second.definition), 310);
    assert_eq!(balance(state, second.pool, second.collateral), 100);
    assert_eq!(balance(state, id(&participant), second.definition), 90);
    assert_eq!(balance(state, id(&participant), second.collateral), 900);
    assert_eq!(balance(state, first.pool, first.definition), 400);
    assert_eq!(balance(state, first.pool, first.collateral), 0);
}
