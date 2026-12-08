use lee_core::{
    account::{AccountId, Actor, ActorState},
    program::{PdaSeed, ReceiveInput, Response},
};
use lez_compat_core::{
    Error,
    authority::{self, Message},
};

const PROGRAM: AccountId = AccountId::new([8; 32]);
const ROLE: AccountId = AccountId::new([1; 32]);
const ALICE: AccountId = AccountId::new([2; 32]);
const BOB: AccountId = AccountId::new([3; 32]);
const CAROL: AccountId = AccountId::new([4; 32]);

fn input(
    account: AccountId,
    state: ActorState,
    authorized: bool,
    message: Message,
) -> ReceiveInput {
    let receiver = Actor::new(account, PROGRAM);
    ReceiveInput {
        receiver,
        from: None,
        grants: authorized.then_some(receiver).into_iter().collect(),
        pre_state: state,
        message: borsh::to_vec(&message).unwrap(),
    }
}

fn creation(message: Message) -> ReceiveInput {
    let mut request = input(ROLE, ActorState::empty(), true, message);
    request.grants.insert(Actor::new(ALICE, PROGRAM));
    request
}

fn bootstrap() -> ActorState {
    bootstrap_with(Message::Bootstrap { authority: ALICE })
}

fn bootstrap_with(message: Message) -> ActorState {
    authority::handle(&creation(message))
        .unwrap()
        .post_state
        .unwrap()
}

fn forward(request: &ReceiveInput, state: ActorState) -> Result<ReceiveInput, Error> {
    let response = authority::handle(request)?;
    assert!(response.post_state.is_none());
    assert_eq!(response.sync_messages.len(), 1);
    let call = response.sync_messages.into_iter().next().unwrap();
    Ok(ReceiveInput {
        receiver: call.to,
        from: Some(request.receiver),
        grants: call.grants,
        pre_state: state,
        message: call.message,
    })
}

fn apply(request: &ReceiveInput, state: ActorState) -> Result<ActorState, Error> {
    let response = authority::handle(&forward(request, state)?)?;
    assert!(response.sync_messages.is_empty());
    Ok(response.post_state.unwrap())
}

fn check(state: ActorState, who: AccountId) -> Result<Response, Error> {
    let request = input(
        who,
        ActorState::empty(),
        true,
        Message::Check {
            role: ROLE,
            callback: Actor::new(who, PROGRAM),
        },
    );
    authority::handle(&forward(&request, state)?)
}

fn nominate(state: ActorState, holder: AccountId, next: AccountId) -> Result<ActorState, Error> {
    apply(
        &input(
            holder,
            ActorState::empty(),
            true,
            Message::Nominate { role: ROLE, next },
        ),
        state,
    )
}

fn accept(state: ActorState, nominee: AccountId) -> Result<ActorState, Error> {
    apply(
        &input(
            nominee,
            ActorState::empty(),
            true,
            Message::Accept {
                role: ROLE,
                pda_seed: None,
            },
        ),
        state,
    )
}

#[test]
fn creation_requires_the_role_and_the_creation_signer_seat() {
    let request = creation(Message::Bootstrap { authority: ALICE });
    let seat = Actor::new(ALICE, PROGRAM);
    for grants in [
        [seat, Actor::native_balance(ALICE)],
        [request.receiver, Actor::native_balance(ALICE)],
    ] {
        assert!(matches!(
            authority::handle(&ReceiveInput {
                grants: grants.into(),
                ..request.clone()
            }),
            Err(Error::Unauthorized)
        ));
    }
    let response = authority::handle(&request).unwrap();
    assert!(response.sync_messages.is_empty());
    assert!(check(response.post_state.unwrap(), ALICE).is_ok());
}

#[test]
fn bootstrap_keeps_the_stored_role_bytes_for_both_policies() {
    for (message, can_renounce) in [
        (Message::Bootstrap { authority: ALICE }, 1),
        (Message::BootstrapTransferOnly { authority: ALICE }, 0),
    ] {
        let state = bootstrap_with(message);
        let expected = [&[1][..], &[2; 32], &[0, 0, can_renounce]].concat();
        assert_eq!(&state[..], expected);
    }
}

#[test]
fn only_the_holder_can_nominate_and_only_the_signed_nominee_can_accept() {
    let initial = bootstrap();
    assert!(matches!(
        accept(initial.clone(), BOB),
        Err(Error::Unauthorized)
    ));
    assert!(matches!(
        nominate(initial.clone(), CAROL, BOB),
        Err(Error::Unauthorized)
    ));
    let pending = nominate(initial, ALICE, BOB).unwrap();
    assert!(check(pending.clone(), ALICE).is_ok());
    assert!(check(pending.clone(), BOB).is_err());
    assert!(matches!(
        accept(pending.clone(), CAROL),
        Err(Error::Unauthorized)
    ));
    let unsigned = input(
        BOB,
        ActorState::empty(),
        false,
        Message::Accept {
            role: ROLE,
            pda_seed: None,
        },
    );
    assert!(matches!(
        apply(&unsigned, pending.clone()),
        Err(Error::Unauthorized)
    ));
    assert_eq!(authority::current_holder(&pending), Ok(ALICE));
    let accepted = accept(pending, BOB).unwrap();
    assert!(check(accepted.clone(), ALICE).is_err());
    assert!(check(accepted.clone(), BOB).is_ok());
    assert!(matches!(accept(accepted, BOB), Err(Error::Unauthorized)));
}

#[test]
fn the_holder_can_replace_or_cancel_a_nomination() {
    let pending = nominate(bootstrap(), ALICE, BOB).unwrap();
    let replaced = nominate(pending, ALICE, CAROL).unwrap();
    assert!(matches!(
        accept(replaced.clone(), BOB),
        Err(Error::Unauthorized)
    ));
    let cancelled = nominate(replaced, ALICE, AccountId::default()).unwrap();
    assert!(matches!(
        accept(cancelled.clone(), CAROL),
        Err(Error::Unauthorized)
    ));
    assert_eq!(authority::current_holder(&cancelled), Ok(ALICE));
    let pending = nominate(cancelled, ALICE, CAROL).unwrap();
    assert_eq!(
        authority::current_holder(&accept(pending, CAROL).unwrap()),
        Ok(CAROL)
    );
}

#[test]
fn the_role_requires_the_originating_seat_and_its_grant_on_each_hop() {
    let request = input(
        ALICE,
        ActorState::empty(),
        true,
        Message::Nominate {
            role: ROLE,
            next: BOB,
        },
    );
    let record = forward(&request, bootstrap()).unwrap();
    assert_eq!(record.receiver, Actor::new(ROLE, PROGRAM));
    assert_eq!(record.grants, [request.receiver].into());
    for from in [
        None,
        Some(Actor::native_balance(ALICE)),
        Some(record.receiver),
    ] {
        assert!(
            authority::handle(&ReceiveInput {
                from,
                ..record.clone()
            })
            .is_err()
        );
    }
    assert!(
        authority::handle(&ReceiveInput {
            grants: [record.receiver].into(),
            ..record.clone()
        })
        .is_err()
    );
    let pending = authority::handle(&record).unwrap().post_state.unwrap();

    let request = input(
        BOB,
        ActorState::empty(),
        true,
        Message::Accept {
            role: ROLE,
            pda_seed: None,
        },
    );
    let record = forward(&request, pending).unwrap();
    assert_eq!(record.grants, [request.receiver].into());
    assert!(
        authority::handle(&ReceiveInput {
            from: None,
            ..record.clone()
        })
        .is_err()
    );
    assert!(
        authority::handle(&ReceiveInput {
            grants: [Actor::native_balance(BOB)].into(),
            ..record.clone()
        })
        .is_err()
    );
    let wrong_role = input(
        BOB,
        ActorState::empty(),
        true,
        Message::Accept {
            role: CAROL,
            pda_seed: None,
        },
    );
    assert!(matches!(
        apply(&wrong_role, ActorState::empty()),
        Err(Error::InvalidState)
    ));
    let wrong_seat = input(
        ROLE,
        ActorState::empty(),
        true,
        Message::Accept {
            role: ROLE,
            pda_seed: None,
        },
    );
    assert!(matches!(
        authority::handle(&wrong_seat),
        Err(Error::Unauthorized)
    ));
    assert_eq!(authority::current_holder(&record.pre_state), Ok(ALICE));
    assert_eq!(
        authority::current_holder(&authority::handle(&record).unwrap().post_state.unwrap()),
        Ok(BOB)
    );
}

#[test]
fn a_lent_key_grant_does_not_make_a_top_level_handover() {
    let router = Actor::new(ALICE, CAROL);
    let nomination = ReceiveInput {
        from: Some(router),
        ..input(
            ALICE,
            ActorState::empty(),
            true,
            Message::Nominate {
                role: ROLE,
                next: BOB,
            },
        )
    };
    let initial = bootstrap();
    assert!(matches!(
        apply(&nomination, initial.clone()),
        Err(Error::Unauthorized)
    ));
    let pending = nominate(initial, ALICE, BOB).unwrap();
    let acceptance = ReceiveInput {
        from: Some(router),
        ..input(
            BOB,
            ActorState::empty(),
            true,
            Message::Accept {
                role: ROLE,
                pda_seed: None,
            },
        )
    };
    assert!(matches!(
        apply(&acceptance, pending.clone()),
        Err(Error::Unauthorized)
    ));
    let check = ReceiveInput {
        from: Some(router),
        ..input(
            ALICE,
            ActorState::empty(),
            true,
            Message::Check {
                role: ROLE,
                callback: router,
            },
        )
    };
    assert!(authority::handle(&forward(&check, pending.clone()).unwrap()).is_ok());
    assert!(accept(pending, BOB).is_ok());
}

#[test]
fn a_pda_accepts_and_nominates_through_its_deriving_program() {
    let owner = AccountId::new([7; 32]);
    let seed = PdaSeed::new([4; 32]);
    let nominee = AccountId::for_public_pda(&owner, &seed);
    let pending = nominate(bootstrap(), ALICE, nominee).unwrap();
    let request = |program: Option<AccountId>, pda_seed, granted| ReceiveInput {
        from: program.map(|program| Actor::new(CAROL, program)),
        ..input(
            nominee,
            ActorState::empty(),
            granted,
            Message::Accept {
                role: ROLE,
                pda_seed,
            },
        )
    };
    for attempt in [
        request(Some(owner), Some(seed), false),
        request(Some(CAROL), Some(seed), true),
        request(Some(owner), None, true),
        request(Some(owner), Some(PdaSeed::new([5; 32])), true),
        request(None, Some(seed), true),
    ] {
        assert!(matches!(
            apply(&attempt, pending.clone()),
            Err(Error::Unauthorized)
        ));
    }
    assert_eq!(authority::current_holder(&pending), Ok(ALICE));
    let held = apply(&request(Some(owner), Some(seed), true), pending).unwrap();
    assert!(check(held.clone(), nominee).is_ok());
    assert!(matches!(
        nominate(held.clone(), nominee, BOB),
        Err(Error::Unauthorized)
    ));
    let nomination = ReceiveInput {
        from: Some(Actor::new(CAROL, owner)),
        ..input(
            nominee,
            ActorState::empty(),
            true,
            Message::Nominate {
                role: ROLE,
                next: BOB,
            },
        )
    };
    let pending = apply(&nomination, held).unwrap();
    assert_eq!(
        authority::current_holder(&accept(pending, BOB).unwrap()),
        Ok(BOB)
    );
}

#[test]
fn renunciation_clears_the_nomination_and_cannot_reopen_bootstrap() {
    let pending = nominate(bootstrap(), ALICE, BOB).unwrap();
    let request = input(
        ALICE,
        ActorState::empty(),
        true,
        Message::Renounce { role: ROLE },
    );
    let renounced = apply(&request, pending).unwrap();
    assert_eq!(authority::current_holder(&renounced), Err(Error::Renounced));
    assert!(check(renounced.clone(), ALICE).is_err());
    assert!(matches!(
        accept(renounced.clone(), BOB),
        Err(Error::Renounced)
    ));
    assert!(matches!(
        nominate(renounced.clone(), ALICE, BOB),
        Err(Error::Renounced)
    ));
    let boot = ReceiveInput {
        pre_state: renounced,
        ..creation(Message::Bootstrap { authority: ALICE })
    };
    assert!(matches!(
        authority::handle(&boot),
        Err(Error::AlreadyInitialized)
    ));
}

#[test]
fn a_transfer_only_role_cannot_renounce_before_or_after_handover() {
    let initial = bootstrap_with(Message::BootstrapTransferOnly { authority: ALICE });
    let held = accept(nominate(initial.clone(), ALICE, BOB).unwrap(), BOB).unwrap();
    for (holder, state) in [(ALICE, initial), (BOB, held)] {
        let request = input(
            holder,
            ActorState::empty(),
            true,
            Message::Renounce { role: ROLE },
        );
        assert!(matches!(
            apply(&request, state.clone()),
            Err(Error::Unauthorized)
        ));
        assert!(check(state, holder).is_ok());
    }
}

#[test]
fn a_role_proof_cannot_authorize_another_role_or_program() {
    let response = check(bootstrap(), ALICE).unwrap();
    let callback = &response.sync_messages[0];
    let mut reply = ReceiveInput {
        receiver: callback.to,
        from: Some(Actor::new(ROLE, PROGRAM)),
        grants: Default::default(),
        pre_state: ActorState::empty(),
        message: callback.message.clone(),
    };
    assert_eq!(
        authority::verify(&reply, Actor::new(ROLE, PROGRAM), ALICE),
        Ok(())
    );
    assert!(authority::verify(&reply, Actor::new(CAROL, PROGRAM), ALICE).is_err());
    reply.from = Some(Actor::new(ROLE, CAROL));
    assert!(authority::verify(&reply, Actor::new(ROLE, PROGRAM), ALICE).is_err());
}

fn resolve(state: ActorState) -> ReceiveInput {
    let caller = Actor::new(AccountId::new([9; 32]), AccountId::new([7; 32]));
    let request = ReceiveInput {
        from: Some(caller),
        ..input(ROLE, state, false, Message::Resolve)
    };
    let response = authority::handle(&request).unwrap();
    assert!(response.post_state.is_none());
    assert_eq!(response.sync_messages.len(), 1);
    let callback = &response.sync_messages[0];
    assert_eq!(callback.to, caller);
    assert!(callback.pda_seeds.is_empty());
    assert!(callback.grants.is_empty());
    ReceiveInput {
        receiver: callback.to,
        from: Some(request.receiver),
        grants: Default::default(),
        pre_state: ActorState::empty(),
        message: callback.message.clone(),
    }
}

#[test]
fn unsigned_resolution_returns_only_the_current_holder() {
    let expected = Actor::new(ROLE, PROGRAM);
    let initial = bootstrap();
    let pending = nominate(initial.clone(), ALICE, BOB).unwrap();
    let accepted = accept(pending.clone(), BOB).unwrap();
    for (state, holder) in [(initial, ALICE), (pending, ALICE), (accepted, BOB)] {
        assert_eq!(authority::current_holder(&state), Ok(holder));
        assert_eq!(
            authority::verify_resolved(&resolve(state), expected),
            Ok(holder)
        );
    }
}

#[test]
fn resolution_verifies_the_full_sender_and_payload_role() {
    let expected = Actor::new(ROLE, PROGRAM);
    let reply = resolve(bootstrap());
    for sender in [
        None,
        Some(Actor::new(CAROL, PROGRAM)),
        Some(Actor::new(ROLE, CAROL)),
    ] {
        assert_eq!(
            authority::verify_resolved(
                &ReceiveInput {
                    from: sender,
                    ..reply.clone()
                },
                expected
            ),
            Err(Error::Unauthorized)
        );
    }
    for (role, authority) in [(CAROL, ALICE), (ROLE, AccountId::default())] {
        let wrong = ReceiveInput {
            message: borsh::to_vec(&authority::CurrentAuthority { role, authority }).unwrap(),
            ..reply.clone()
        };
        assert_eq!(
            authority::verify_resolved(&wrong, expected),
            Err(Error::Unauthorized)
        );
    }
    let mut trailing = reply.message.clone();
    trailing.push(0);
    for message in [Vec::new(), reply.message[..63].to_vec(), trailing] {
        assert_eq!(
            authority::verify_resolved(
                &ReceiveInput {
                    message,
                    ..reply.clone()
                },
                expected
            ),
            Err(Error::InvalidMessage)
        );
    }
}

#[test]
fn resolution_requires_a_caller_and_valid_role_state() {
    let request = input(ROLE, bootstrap(), false, Message::Resolve);
    assert!(matches!(
        authority::handle(&request),
        Err(Error::Unauthorized)
    ));
    let mut trailing = bootstrap().into_inner();
    trailing.push(0);
    for malformed in [Vec::new(), trailing] {
        assert_eq!(
            authority::current_holder(&malformed),
            Err(Error::InvalidState)
        );
        let request = ReceiveInput {
            from: Some(Actor::new(CAROL, PROGRAM)),
            pre_state: malformed.into(),
            ..request.clone()
        };
        assert!(matches!(
            authority::handle(&request),
            Err(Error::InvalidState)
        ));
    }
    let renounce = input(
        ALICE,
        ActorState::empty(),
        true,
        Message::Renounce { role: ROLE },
    );
    let renounced = apply(&renounce, request.pre_state.clone()).unwrap();
    assert!(matches!(
        authority::handle(&ReceiveInput {
            from: Some(Actor::new(CAROL, PROGRAM)),
            pre_state: renounced,
            ..request
        }),
        Err(Error::Renounced)
    ));
}

#[test]
fn resolving_a_holder_adds_no_action_rights() {
    let state = bootstrap();
    let reply = resolve(state.clone());
    assert_eq!(
        authority::verify_resolved(&reply, Actor::new(ROLE, PROGRAM)),
        Ok(ALICE)
    );
    let outsider = reply.receiver.account_id;
    let callback = reply.receiver;
    for message in [
        Message::Check {
            role: ROLE,
            callback,
        },
        Message::Nominate {
            role: ROLE,
            next: outsider,
        },
        Message::Accept {
            role: ROLE,
            pda_seed: None,
        },
        Message::Renounce { role: ROLE },
    ] {
        assert!(matches!(
            authority::handle(&input(ALICE, ActorState::empty(), false, message)),
            Err(Error::Unauthorized)
        ));
    }
    assert!(matches!(
        check(state.clone(), outsider),
        Err(Error::Unauthorized)
    ));
    for message in [
        Message::Assert {
            authority: ALICE,
            callback,
        },
        Message::RecordNomination {
            next: outsider,
            via: None,
        },
        Message::RecordAcceptance {
            via: None,
            pda_seed: None,
        },
        Message::Revoke { authority: ALICE },
    ] {
        let request = ReceiveInput {
            from: Some(reply.receiver),
            ..input(ROLE, state.clone(), false, message)
        };
        assert!(matches!(
            authority::handle(&request),
            Err(Error::Unauthorized)
        ));
    }
    assert!(check(state, ALICE).is_ok());
}
