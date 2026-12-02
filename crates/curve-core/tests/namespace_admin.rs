use curve_core::{
    AUTHORITY_PROGRAM_ACCOUNT_ID as AUTHORITY, AdminCandidate, Config, INITIAL_EMERGENCY_AUTHORITY,
    Message, compute_admin_role, compute_config_pda, handle,
};
use lee_core::{
    account::{AccountId, Actor, ActorState},
    program::{ReceiveInput, Response, SyncMessage},
    signing_key::SigningKeyState,
};
use lez_compat_core::authority::{self, Message as RoleMessage};

const PROGRAM: AccountId = AccountId::new([42; 32]);
const NAMESPACE: AccountId = AccountId::new([1; 32]);
const TREASURY: AccountId = AccountId::new([6; 32]);

fn input(
    receiver: AccountId,
    state: ActorState,
    authorized: bool,
    message: Message,
) -> ReceiveInput {
    ReceiveInput {
        receiver: Actor::new(receiver, PROGRAM),
        from: None,
        grants: (authorized)
            .then_some(Actor::new(receiver, PROGRAM))
            .into_iter()
            .collect(),
        pre_state: state,
        message: borsh::to_vec(&message).unwrap(),
    }
}

fn config_actor() -> Actor {
    Actor::new(compute_config_pda(NAMESPACE, PROGRAM), PROGRAM)
}

fn admin_role() -> Actor {
    Actor::new(compute_admin_role(NAMESPACE, PROGRAM), AUTHORITY)
}

fn initialize_namespace() -> Response {
    let mut request = input(
        NAMESPACE,
        ActorState::empty(),
        true,
        Message::InitializeNamespace {
            namespace: NAMESPACE,
            protocol_fee_bps: 500,
            treasury: TREASURY,
        },
    );
    request.grants.insert(Actor::new(NAMESPACE, AUTHORITY));
    let forwarded = handle(&request).unwrap().sync_messages.remove(0);
    assert_eq!(forwarded.to, config_actor());
    handle(&ReceiveInput {
        receiver: forwarded.to,
        from: Some(request.receiver),
        grants: forwarded.grants,
        pre_state: ActorState::empty(),
        message: forwarded.message,
    })
    .unwrap()
}

fn bootstrap_namespace() -> (ActorState, ActorState) {
    let mut response = initialize_namespace();
    assert_eq!(response.sync_messages.len(), 1);
    let boot = response.sync_messages.remove(0);
    let role = admin_role();
    assert_eq!(boot.to, role);
    assert_eq!(
        borsh::from_slice::<RoleMessage>(&boot.message).unwrap(),
        RoleMessage::BootstrapNamespaceAdmin {
            authority: NAMESPACE,
        }
    );
    assert!(
        boot.pda_seeds
            .contains(&curve_core::compute_admin_role_seed(NAMESPACE))
    );
    let mut pending = authority_call(boot, config_actor(), ActorState::empty(), true).unwrap();
    let consent = pending.sync_messages.remove(0);
    let holder = Actor::new(NAMESPACE, AUTHORITY);
    assert_eq!(consent.to, holder);
    let install = authority_call(consent, role, ActorState::empty(), false)
        .unwrap()
        .sync_messages
        .remove(0);
    let installed = authority_call(install, holder, pending.post_state.unwrap(), false).unwrap();
    (response.post_state.unwrap(), installed.post_state.unwrap())
}

#[test]
fn namespace_signer_creates_its_config_without_an_authority_nft() {
    let (config, role_state) = bootstrap_namespace();
    let state = Config::decode(&config).unwrap();
    assert_eq!(state.protocol_fee_bps, 500);
    assert_eq!(state.treasury, TREASURY);
    assert_eq!(state.emergency.authority(), INITIAL_EMERGENCY_AUTHORITY);
    assert!(!state.emergency.is_frozen);
    assert_eq!(authority::current_holder(&role_state), Ok(NAMESPACE));
    if let Ok(expected) = std::env::var("EXPECTED_LAUNCHPAD_AUTHORITY_PROGRAM_ACCOUNT") {
        assert_eq!(AUTHORITY, expected.parse::<AccountId>().unwrap());
    }
}

#[test]
fn administrator_changes_only_the_fee_after_an_authenticated_role_reply() {
    let init = input(
        NAMESPACE,
        ActorState::empty(),
        true,
        Message::InitializeNamespace {
            namespace: NAMESPACE,
            protocol_fee_bps: 500,
            treasury: TREASURY,
        },
    );
    let forward = handle(&init).unwrap().sync_messages.remove(0);
    let config_actor = forward.to;
    let created = handle(&ReceiveInput {
        receiver: config_actor,
        from: Some(init.receiver),
        grants: Default::default(),
        pre_state: ActorState::empty(),
        message: forward.message,
    })
    .unwrap();
    let before = created.post_state.unwrap();
    let request = input(
        NAMESPACE,
        ActorState::empty(),
        true,
        Message::UpdateFee {
            namespace: NAMESPACE,
            protocol_fee_bps: 123,
        },
    );
    let forwarded = handle(&request).unwrap().sync_messages.remove(0);
    let pending = handle(&ReceiveInput {
        receiver: config_actor,
        from: Some(request.receiver),
        grants: Default::default(),
        pre_state: before,
        message: forwarded.message,
    })
    .unwrap();
    let proof = lez_compat_core::authority::Authorized {
        role: curve_core::compute_admin_role(NAMESPACE, PROGRAM),
        authority: NAMESPACE,
    };
    let mut reply = ReceiveInput {
        receiver: config_actor,
        from: Some(Actor::new(
            proof.role,
            curve_core::AUTHORITY_PROGRAM_ACCOUNT_ID,
        )),
        grants: Default::default(),
        pre_state: pending.post_state.unwrap(),
        message: borsh::to_vec(&proof).unwrap(),
    };
    let updated = handle(&reply).unwrap();
    let state = Config::decode(&updated.post_state.unwrap()).unwrap();
    assert_eq!(state.protocol_fee_bps, 123);
    assert_eq!(state.treasury, TREASURY);
    reply.from = Some(Actor::new(proof.role, PROGRAM));
    assert!(handle(&reply).is_err());
}

#[test]
fn administrator_changes_only_the_treasury_after_an_authenticated_role_reply() {
    let init = input(
        NAMESPACE,
        ActorState::empty(),
        true,
        Message::InitializeNamespace {
            namespace: NAMESPACE,
            protocol_fee_bps: 500,
            treasury: TREASURY,
        },
    );
    let forward = handle(&init).unwrap().sync_messages.remove(0);
    let config_actor = forward.to;
    let created = handle(&ReceiveInput {
        receiver: config_actor,
        from: Some(init.receiver),
        grants: Default::default(),
        pre_state: ActorState::empty(),
        message: forward.message,
    })
    .unwrap();
    let before = created.post_state.unwrap();
    let request = input(
        NAMESPACE,
        ActorState::empty(),
        true,
        Message::UpdateTreasury {
            namespace: NAMESPACE,
            treasury: AccountId::new([7; 32]),
        },
    );
    let forwarded = handle(&request).unwrap().sync_messages.remove(0);
    let pending = handle(&ReceiveInput {
        receiver: config_actor,
        from: Some(request.receiver),
        grants: Default::default(),
        pre_state: before,
        message: forwarded.message,
    })
    .unwrap();
    let proof = lez_compat_core::authority::Authorized {
        role: curve_core::compute_admin_role(NAMESPACE, PROGRAM),
        authority: NAMESPACE,
    };
    let mut reply = ReceiveInput {
        receiver: config_actor,
        from: Some(Actor::new(
            proof.role,
            curve_core::AUTHORITY_PROGRAM_ACCOUNT_ID,
        )),
        grants: Default::default(),
        pre_state: pending.post_state.unwrap(),
        message: borsh::to_vec(&proof).unwrap(),
    };
    let updated = handle(&reply).unwrap();
    let state = Config::decode(&updated.post_state.unwrap()).unwrap();
    assert_eq!(state.protocol_fee_bps, 500);
    assert_eq!(state.treasury, AccountId::new([7; 32]));
    reply.from = Some(Actor::new(proof.role, PROGRAM));
    assert!(handle(&reply).is_err());
}

fn authority_call(
    call: SyncMessage,
    from: Actor,
    state: ActorState,
    pda_grant: bool,
) -> Result<Response, lez_compat_core::Error> {
    let mut grants = call.grants;
    if pda_grant {
        grants.insert(call.to);
    }
    authority::handle(&ReceiveInput {
        receiver: call.to,
        from: Some(from),
        grants,
        pre_state: state,
        message: call.message,
    })
}

#[test]
fn pda_successor_requires_owner_approval_and_can_then_administer_the_namespace() {
    use lee_core::program::PdaSeed;
    let owner_program = AccountId::new([81; 32]);
    let seed = PdaSeed::new([82; 32]);
    let successor = AccountId::for_public_pda(&owner_program, &seed);
    let (config, role_state) = bootstrap_namespace();
    let role_actor = admin_role();
    let response = admin_change_as(
        NAMESPACE,
        config.clone(),
        &role_state,
        Message::TransferAdmin {
            namespace: NAMESPACE,
            new_admin: successor,
            candidate: AdminCandidate::Pda {
                program_id: owner_program,
                seed: [82; 32],
            },
        },
    )
    .unwrap();
    let transfer = authority_call(
        response.sync_messages.into_iter().next().unwrap(),
        config_actor(),
        ActorState::empty(),
        false,
    )
    .unwrap();
    let proposed = authority_call(
        transfer.sync_messages.into_iter().next().unwrap(),
        Actor::new(NAMESPACE, AUTHORITY),
        role_state,
        false,
    )
    .unwrap();
    let request = proposed.sync_messages.into_iter().next().unwrap();
    assert_eq!(request.to, Actor::new(successor, owner_program));
    let owner_input = ReceiveInput {
        receiver: request.to,
        from: Some(role_actor),
        grants: Default::default(),
        pre_state: ActorState::empty(),
        message: request.message,
    };
    let approval = authority::approve_pda(&owner_input, AUTHORITY)
        .unwrap()
        .sync_messages
        .remove(0);
    assert!(approval.pda_seeds.contains(&seed));
    assert!(
        authority_call(
            approval.clone(),
            owner_input.receiver,
            ActorState::empty(),
            false
        )
        .is_err()
    );
    let accepted =
        authority_call(approval, owner_input.receiver, ActorState::empty(), true).unwrap();
    let installed = authority_call(
        accepted.sync_messages.into_iter().next().unwrap(),
        Actor::new(successor, AUTHORITY),
        proposed.post_state.unwrap(),
        false,
    )
    .unwrap();
    let updated = admin_change_as(
        successor,
        config,
        &installed.post_state.unwrap(),
        Message::UpdateFee {
            namespace: NAMESPACE,
            protocol_fee_bps: 77,
        },
    )
    .unwrap();
    assert_eq!(
        Config::decode(&updated.post_state.unwrap())
            .unwrap()
            .protocol_fee_bps,
        77
    );
}

fn signer_successor() -> (AccountId, [u8; 33]) {
    // LEZ v0.4.1 Schnorr keygen fixture for seed [1; 32].
    let key: SigningKeyState = "00279637a98dc961c16a86581e6c3aee5b2be656abc4958eaa74195d4c4083c32c"
        .parse()
        .unwrap();
    let initial_key = borsh::to_vec(&key).unwrap().try_into().unwrap();
    (
        "2WYchTfzgEfCjoUB5Zm32gk9Hfcfmco5rHzYPQAa3Hxy"
            .parse()
            .unwrap(),
        initial_key,
    )
}

fn transfer_admin(new_admin: AccountId, initial_key: [u8; 33]) -> Message {
    Message::TransferAdmin {
        namespace: NAMESPACE,
        new_admin,
        candidate: AdminCandidate::Signer { initial_key },
    }
}

#[test]
fn signer_transfer_needs_only_the_current_admin_and_renunciation_is_terminal() {
    let (before, role_state) = bootstrap_namespace();
    let role = admin_role();
    let current = Actor::new(NAMESPACE, AUTHORITY);
    let (successor, initial_key) = signer_successor();
    let mut transfer = admin_change_as(
        NAMESPACE,
        before.clone(),
        &role_state,
        transfer_admin(successor, initial_key),
    )
    .unwrap();
    assert_eq!(transfer.post_state.unwrap(), before);
    assert_eq!(transfer.sync_messages.len(), 1);
    let call = transfer.sync_messages.remove(0);
    assert_eq!(call.to, current);
    assert_eq!(call.grants, [current].into());
    assert_eq!(
        borsh::from_slice::<RoleMessage>(&call.message).unwrap(),
        RoleMessage::TransferKey {
            role: role.account_id,
            successor,
            initial_key,
        }
    );
    let mut forwarded = authority_call(call, config_actor(), ActorState::empty(), false).unwrap();
    assert_eq!(forwarded.sync_messages.len(), 1);
    let assign = forwarded.sync_messages.remove(0);
    assert_eq!(assign.to, role);
    assert!(assign.grants.is_empty());
    assert_eq!(
        borsh::from_slice::<RoleMessage>(&assign.message).unwrap(),
        RoleMessage::AssignKey {
            authority: NAMESPACE,
            successor,
            initial_key,
        }
    );
    let installed = authority_call(assign, current, role_state, false).unwrap();
    assert!(installed.sync_messages.is_empty());
    let role_state = installed.post_state.unwrap();

    let update = Message::UpdateFee {
        namespace: NAMESPACE,
        protocol_fee_bps: 77,
    };
    assert!(matches!(
        admin_change_as(NAMESPACE, before.clone(), &role_state, update.clone()),
        Err(curve_core::Error::Unauthorized)
    ));
    let updated = admin_change_as(successor, before, &role_state, update)
        .unwrap()
        .post_state
        .unwrap();
    assert_eq!(Config::decode(&updated).unwrap().protocol_fee_bps, 77);

    let renounce = admin_change_as(
        successor,
        updated.clone(),
        &role_state,
        Message::RenounceAdmin {
            namespace: NAMESPACE,
        },
    )
    .unwrap();
    assert_eq!(renounce.post_state.unwrap(), updated);
    let mut holder = authority_call(
        renounce.sync_messages.into_iter().next().unwrap(),
        config_actor(),
        ActorState::empty(),
        false,
    )
    .unwrap();
    let revoked = authority_call(
        holder.sync_messages.remove(0),
        Actor::new(successor, AUTHORITY),
        role_state,
        false,
    )
    .unwrap()
    .post_state
    .unwrap();
    assert_eq!(
        authority::current_holder(&revoked),
        Err(lez_compat_core::Error::Renounced)
    );
    for former_admin in [successor, NAMESPACE] {
        assert!(matches!(
            admin_change_as(
                former_admin,
                updated.clone(),
                &revoked,
                Message::RenounceAdmin {
                    namespace: NAMESPACE
                },
            ),
            Err(curve_core::Error::Unauthorized)
        ));
    }
    let boot = initialize_namespace().sync_messages.remove(0);
    assert!(matches!(
        authority_call(boot, config_actor(), revoked, true),
        Err(lez_compat_core::Error::AlreadyInitialized)
    ));
}

#[test]
fn namespace_creation_requires_its_signer_valid_settings_and_empty_canonical_state() {
    let message = Message::InitializeNamespace {
        namespace: NAMESPACE,
        protocol_fee_bps: 500,
        treasury: TREASURY,
    };
    assert!(
        handle(&input(
            NAMESPACE,
            ActorState::empty(),
            false,
            message.clone()
        ))
        .is_err()
    );
    let mut wrong = input(
        AccountId::new([9; 32]),
        ActorState::empty(),
        true,
        message.clone(),
    );
    assert!(handle(&wrong).is_err());
    wrong.receiver.account_id = compute_config_pda(NAMESPACE, PROGRAM);
    wrong.from = Some(Actor::new(AccountId::new([9; 32]), PROGRAM));
    assert!(handle(&wrong).is_err());
    wrong.from = Some(Actor::new(NAMESPACE, PROGRAM));
    wrong.pre_state = namespace_state();
    assert!(handle(&wrong).is_err());
    for (namespace, fee, treasury) in [
        (AccountId::default(), 500, TREASURY),
        (NAMESPACE, 10000, TREASURY),
        (NAMESPACE, u32::MAX, TREASURY),
        (NAMESPACE, 500, AccountId::default()),
    ] {
        assert!(
            handle(&input(
                namespace,
                ActorState::empty(),
                true,
                Message::InitializeNamespace {
                    namespace,
                    protocol_fee_bps: fee,
                    treasury
                }
            ))
            .is_err()
        );
    }
    for fee in [0, 9999] {
        assert!(
            handle(&input(
                NAMESPACE,
                ActorState::empty(),
                true,
                Message::InitializeNamespace {
                    namespace: NAMESPACE,
                    protocol_fee_bps: fee,
                    treasury: TREASURY
                }
            ))
            .is_ok()
        );
    }
}

#[test]
fn controls_reject_legacy_corrupt_or_unknown_version_namespace_state() {
    let original = namespace_state();
    let mut unknown = original.to_vec();
    unknown[8..10].copy_from_slice(&4u16.to_le_bytes());
    let mut corrupt = original.to_vec();
    corrupt[0] ^= 1;
    for state in [
        ActorState::empty(),
        vec![0; 64].into(),
        unknown.into(),
        corrupt.into(),
        original[..original.len() - 1].to_vec().into(),
    ] {
        for message in [
            Message::ReadNamespace {
                namespace: NAMESPACE,
            },
            Message::UpdateFee {
                namespace: NAMESPACE,
                protocol_fee_bps: 1,
            },
            Message::SetFrozen {
                namespace: NAMESPACE,
                frozen: true,
            },
        ] {
            let mut request = input(
                compute_config_pda(NAMESPACE, PROGRAM),
                state.clone(),
                false,
                message,
            );
            request.from = Some(Actor::new(NAMESPACE, PROGRAM));
            assert!(handle(&request).is_err());
        }
    }
}

#[test]
fn admin_changes_preserve_emergency_control_and_validate_fee_treasury_and_successor() {
    let emergency = input(
        INITIAL_EMERGENCY_AUTHORITY,
        ActorState::empty(),
        true,
        Message::TransferEmergencyAuthority {
            namespace: NAMESPACE,
            new_authority: AccountId::new([102; 32]),
        },
    );
    let forward = handle(&emergency).unwrap().sync_messages.remove(0);
    let transferred = handle(&ReceiveInput {
        receiver: forward.to,
        from: Some(emergency.receiver),
        grants: Default::default(),
        pre_state: namespace_state(),
        message: forward.message,
    })
    .unwrap();
    let mut config = Config::decode(&transferred.post_state.unwrap()).unwrap();
    assert_eq!(config.emergency.authority(), AccountId::new([102; 32]));
    config.emergency.is_frozen = true;
    let frozen: ActorState = borsh::to_vec(&config).unwrap().into();
    for fee in [0, 9999] {
        let result = admin_change(
            frozen.clone(),
            Message::UpdateFee {
                namespace: NAMESPACE,
                protocol_fee_bps: fee,
            },
        );
        let updated = Config::decode(&result.post_state.unwrap()).unwrap();
        assert_eq!(updated.protocol_fee_bps, fee as u16);
        assert_eq!(updated.emergency, config.emergency);
        assert_eq!(updated.treasury, config.treasury);
    }
    let (successor, initial_key) = signer_successor();
    for message in [
        Message::UpdateFee {
            namespace: NAMESPACE,
            protocol_fee_bps: 10000,
        },
        Message::UpdateFee {
            namespace: NAMESPACE,
            protocol_fee_bps: u32::MAX,
        },
        Message::UpdateTreasury {
            namespace: NAMESPACE,
            treasury: AccountId::default(),
        },
        transfer_admin(AccountId::default(), initial_key),
        Message::TransferAdmin {
            namespace: NAMESPACE,
            new_admin: AccountId::new([9; 32]),
            candidate: curve_core::AdminCandidate::Pda {
                program_id: PROGRAM,
                seed: [9; 32],
            },
        },
    ] {
        assert!(admin_change_result(frozen.clone(), message).is_err());
    }
    for message in [
        Message::UpdateTreasury {
            namespace: NAMESPACE,
            treasury: AccountId::new([8; 32]),
        },
        transfer_admin(successor, initial_key),
        Message::RenounceAdmin {
            namespace: NAMESPACE,
        },
    ] {
        let updated =
            Config::decode(&admin_change(frozen.clone(), message).post_state.unwrap()).unwrap();
        assert_eq!(updated.emergency, config.emergency);
    }
    config.protocol_fee_bps = 10000;
    let corrected = admin_change(
        borsh::to_vec(&config).unwrap().into(),
        Message::UpdateFee {
            namespace: NAMESPACE,
            protocol_fee_bps: 500,
        },
    );
    assert_eq!(
        Config::decode(&corrected.post_state.unwrap())
            .unwrap()
            .protocol_fee_bps,
        500
    );
}

#[test]
fn every_admin_action_requires_its_current_namespace_role_even_for_no_op_changes() {
    let (_, initial_key) = signer_successor();
    let messages = [
        Message::UpdateFee {
            namespace: NAMESPACE,
            protocol_fee_bps: 500,
        },
        Message::UpdateTreasury {
            namespace: NAMESPACE,
            treasury: TREASURY,
        },
        transfer_admin(NAMESPACE, initial_key),
        Message::RenounceAdmin {
            namespace: NAMESPACE,
        },
    ];
    for message in messages {
        assert!(
            handle(&input(
                NAMESPACE,
                ActorState::empty(),
                false,
                message.clone()
            ))
            .is_err()
        );
        let signed = input(NAMESPACE, ActorState::empty(), true, message);
        let forward = handle(&signed).unwrap().sync_messages.remove(0);
        let pending = handle(&ReceiveInput {
            receiver: forward.to,
            from: Some(signed.receiver),
            grants: Default::default(),
            pre_state: namespace_state(),
            message: forward.message,
        })
        .unwrap();
        let current = curve_core::compute_admin_role(NAMESPACE, PROGRAM);
        for (role, authority) in [
            (
                curve_core::compute_admin_role(AccountId::new([2; 32]), PROGRAM),
                NAMESPACE,
            ),
            (current, AccountId::new([9; 32])),
        ] {
            assert!(
                handle(&ReceiveInput {
                    receiver: forward.to,
                    from: Some(Actor::new(role, curve_core::AUTHORITY_PROGRAM_ACCOUNT_ID)),
                    grants: Default::default(),
                    pre_state: pending.post_state.clone().unwrap(),
                    message: borsh::to_vec(&lez_compat_core::authority::Authorized {
                        role,
                        authority
                    })
                    .unwrap()
                })
                .is_err()
            );
        }
    }
}

fn namespace_state() -> ActorState {
    initialize_namespace().post_state.unwrap()
}

fn admin_change(state: ActorState, message: Message) -> Response {
    admin_change_result(state, message).unwrap()
}

fn admin_change_result(state: ActorState, message: Message) -> Result<Response, curve_core::Error> {
    admin_change_as(NAMESPACE, state, &bootstrap_namespace().1, message)
}

fn admin_change_as(
    signer: AccountId,
    state: ActorState,
    role_state: &ActorState,
    message: Message,
) -> Result<Response, curve_core::Error> {
    let holder = Actor::new(signer, AUTHORITY);
    let mut request = input(signer, ActorState::empty(), true, message);
    request.grants.insert(holder);
    let call = handle(&request)?.sync_messages.remove(0);
    let mut pending = handle(&ReceiveInput {
        receiver: call.to,
        from: Some(request.receiver),
        grants: call.grants,
        pre_state: state,
        message: call.message,
    })?;
    let check = pending.sync_messages.remove(0);
    let mut forwarded = authority_call(check, call.to, ActorState::empty(), false).unwrap();
    let proof = authority_call(
        forwarded.sync_messages.remove(0),
        holder,
        role_state.clone(),
        false,
    )
    .map_err(|_| curve_core::Error::Unauthorized)?
    .sync_messages
    .remove(0);
    let verified = handle(&ReceiveInput {
        receiver: proof.to,
        from: Some(admin_role()),
        grants: proof.grants,
        pre_state: pending.post_state.unwrap(),
        message: proof.message,
    })?;
    let Some(commit) = pending.sync_messages.into_iter().next() else {
        return Ok(verified);
    };
    handle(&ReceiveInput {
        receiver: commit.to,
        from: Some(call.to),
        grants: commit.grants,
        pre_state: verified.post_state.unwrap(),
        message: commit.message,
    })
}

#[test]
fn signer_transfer_rejects_missing_current_grant_and_invalid_key_evidence() {
    use lez_compat_core::Error::{InvalidMessage, Unauthorized};

    let (config, role_state) = bootstrap_namespace();
    let current = Actor::new(NAMESPACE, AUTHORITY);
    let (successor, initial_key) = signer_successor();
    let transfer = |new_admin, key| {
        admin_change_as(
            NAMESPACE,
            config.clone(),
            &role_state,
            transfer_admin(new_admin, key),
        )
        .unwrap()
        .sync_messages
        .remove(0)
    };
    let mut unsigned = transfer(successor, initial_key);
    unsigned.grants.clear();
    assert!(matches!(
        authority_call(unsigned, config_actor(), ActorState::empty(), false),
        Err(Unauthorized)
    ));

    let assignment = |new_admin, key| {
        authority_call(
            transfer(new_admin, key),
            config_actor(),
            ActorState::empty(),
            false,
        )
        .unwrap()
        .sync_messages
        .remove(0)
    };
    assert!(matches!(
        authority_call(
            assignment(successor, initial_key),
            Actor::new(NAMESPACE, PROGRAM),
            role_state.clone(),
            false
        ),
        Err(Unauthorized)
    ));
    let wrong_account = AccountId::new([2; 32]);
    assert!(matches!(
        authority_call(
            assignment(wrong_account, initial_key),
            current,
            role_state.clone(),
            false
        ),
        Err(Unauthorized)
    ));
    let mut malformed = initial_key;
    malformed[0] = u8::MAX;
    assert!(matches!(
        authority_call(assignment(successor, malformed), current, role_state, false),
        Err(InvalidMessage)
    ));
}

#[test]
fn a_namespace_query_returns_only_the_requested_canonical_config() {
    let state = namespace_state();
    let mut query = input(
        curve_core::compute_config_pda(NAMESPACE, PROGRAM),
        state.clone(),
        false,
        Message::ReadNamespace {
            namespace: NAMESPACE,
        },
    );
    query.from = Some(Actor::new(AccountId::new([9; 32]), AccountId::new([8; 32])));
    let reply = handle(&query).unwrap().sync_messages.remove(0);
    let decoded: lee_core::program::StateReply = borsh::from_slice(&reply.message).unwrap();
    assert_eq!(decoded.state, state);
    assert_eq!(reply.to, query.from.unwrap());
    query.receiver.account_id = AccountId::new([99; 32]);
    assert!(handle(&query).is_err());
}

#[test]
fn renunciation_leaves_namespace_settings_and_revokes_the_separate_admin_role() {
    let before = namespace_state();
    let response = admin_change(
        before.clone(),
        Message::RenounceAdmin {
            namespace: NAMESPACE,
        },
    );
    assert_eq!(response.post_state.unwrap(), before);
    let message: lez_compat_core::authority::Message =
        borsh::from_slice(&response.sync_messages[0].message).unwrap();
    assert_eq!(
        message,
        lez_compat_core::authority::Message::Renounce {
            role: curve_core::compute_admin_role(NAMESPACE, PROGRAM)
        }
    );
}
