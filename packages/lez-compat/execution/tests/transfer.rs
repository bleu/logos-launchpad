use lee::{
    AccountId, Actor, Authority, PublicTransaction, V03State,
    program::Program,
    public_transaction::{Message, WitnessSet},
    signature::{PublicAccountSecret, Signer, public_account_id},
};
use lee_core::{account::Nonce, signing_key::KeyType};
use lez_compat_core::{
    authority::{self, Message as RoleMessage},
    token::{self, Message as TokenMessage, TokenKind, TokenState},
};
use std::{borrow::Cow, collections::BTreeMap};

fn signed_transaction(
    state: &V03State,
    program: AccountId,
    key: &PublicAccountSecret,
    actors: Vec<Actor>,
    evidence: Vec<lee::PublicAccountEvidence>,
    body: TokenMessage,
) -> PublicTransaction {
    let owner = public_account_id(key);
    let receiver = Actor::new(owner, program);
    let nonce = state.get_account_by_id(owner).nonce;
    let declared = actors.into_iter().map(|actor| {
        let authority = if actor == receiver {
            Authority::Signer
        } else {
            Authority::None
        };
        (actor, authority)
    });
    let mut message =
        Message::try_new(receiver, declared, BTreeMap::from([(owner, nonce)]), body).unwrap();
    message.admission_evidence = evidence;
    let signer = Signer::new(key, nonce, KeyType::Schnorr, KeyType::Schnorr);
    let witnesses = WitnessSet::sign(&message, &state.zone(), &[signer]);
    PublicTransaction::new(message, witnesses)
}

fn submit(
    state: &mut V03State,
    program: AccountId,
    key: &PublicAccountSecret,
    actors: Vec<Actor>,
    evidence: Vec<lee::PublicAccountEvidence>,
    body: TokenMessage,
) -> Result<(), lee::error::LeeError> {
    let transaction = signed_transaction(state, program, key, actors, evidence, body);
    state
        .transition_from_public_transaction(&transaction, 1, 0)
        .map(|_| ())
}

#[test]
fn transfer_executes_without_a_node_and_a_rejected_transfer_preserves_balances() {
    let guest = Program::new(Cow::Borrowed(lez_compat_methods::COMPAT_TOKEN_ELF)).unwrap();
    let program = AccountId::from_builtin_program(guest.id());
    let creator_key = PublicAccountSecret::new([1; 32]);
    let alice_key = PublicAccountSecret::new([2; 32]);
    let definition = public_account_id(&creator_key);
    let alice = public_account_id(&alice_key);
    let bob = AccountId::new([3; 32]);
    let holding = |owner| Actor::new(token::holding_address(program, owner, definition), program);
    let mut state = V03State::new().with_zone([1; 32]).with_programs([guest]);
    let evidence = |owner| lee::PublicAccountEvidence::Pda {
        program,
        seed: token::holding_seed(owner, definition),
    };
    submit(
        &mut state,
        program,
        &creator_key,
        vec![Actor::new(definition, program), holding(alice)],
        vec![evidence(alice)],
        TokenMessage::Create {
            name: "Fixture".into(),
            kind: TokenKind::Fungible,
            supply: 100,
            recipient: alice,
            metadata: None,
        },
    )
    .unwrap();
    let actors = vec![Actor::new(alice, program), holding(alice), holding(bob)];
    submit(
        &mut state,
        program,
        &alice_key,
        actors.clone(),
        vec![evidence(bob)],
        TokenMessage::Transfer {
            definition,
            recipient: bob,
            amount: 30,
        },
    )
    .unwrap();
    let balance = |state: &V03State, owner| match TokenState::decode(
        state
            .get_account_by_id(holding(owner).account_id)
            .data
            .actor_state(program),
    )
    .unwrap()
    {
        TokenState::Holding { balance, .. } => balance,
        _ => panic!("expected holding"),
    };
    assert_eq!((balance(&state, alice), balance(&state, bob)), (70, 30));
    let nonce = state.get_account_by_id(alice).nonce;
    let rejected = submit(
        &mut state,
        program,
        &alice_key,
        actors,
        vec![],
        TokenMessage::Transfer {
            definition,
            recipient: bob,
            amount: 71,
        },
    );
    assert!(
        matches!(rejected, Err(lee::error::LeeError::ProgramExecutionFailed(reason)) if reason.contains("InsufficientBalance"))
    );
    assert_eq!((balance(&state, alice), balance(&state, bob)), (70, 30));
    assert_eq!(state.get_account_by_id(alice).nonce, nonce);
    assert_ne!(nonce, Nonce(0));

    let transfer = signed_transaction(
        &state,
        program,
        &alice_key,
        vec![Actor::new(alice, program), holding(alice), holding(bob)],
        vec![],
        TokenMessage::Transfer {
            definition,
            recipient: bob,
            amount: 10,
        },
    );
    let mut other_zone = state.clone().with_zone([2; 32]);
    let rejected = other_zone.transition_from_public_transaction(&transfer, 1, 0);
    assert!(
        matches!(rejected, Err(lee::error::LeeError::InvalidInput(reason)) if reason.contains("authentication"))
    );
    assert_eq!(
        (balance(&other_zone, alice), balance(&other_zone, bob)),
        (70, 30)
    );
    assert_eq!(other_zone.get_account_by_id(alice).nonce, nonce);

    let incomplete_context = vec![Actor::new(alice, program), holding(alice)];
    let rejected = submit(
        &mut state,
        program,
        &alice_key,
        incomplete_context,
        vec![],
        TokenMessage::Transfer {
            definition,
            recipient: bob,
            amount: 10,
        },
    );
    assert!(
        matches!(rejected, Err(lee::error::LeeError::InvalidProgramBehavior(
        lee::error::InvalidProgramBehaviorError::Execution(lee_core::execution_state::ExecutionError::UndeclaredActor { actor })
    )) if actor == holding(bob))
    );
    assert_eq!((balance(&state, alice), balance(&state, bob)), (70, 30));
    assert_eq!(state.get_account_by_id(alice).nonce, nonce);
}

#[test]
fn role_bootstrap_requires_consent_at_the_authority_actor() {
    let guest = Program::new(Cow::Borrowed(lez_compat_methods::COMPAT_AUTHORITY_ELF)).unwrap();
    let program = AccountId::from_builtin_program(guest.id());
    let mut state = V03State::new().with_zone([1; 32]).with_programs([guest]);
    let role_key = PublicAccountSecret::new([4; 32]);
    let holder_key = PublicAccountSecret::new([5; 32]);
    let role = Actor::new(public_account_id(&role_key), program);
    let holder = Actor::new(public_account_id(&holder_key), program);
    let other_actor = Actor::native_balance(holder.account_id);
    let signers = [&role_key, &holder_key];

    let bootstrap = |grant| {
        role_transaction(
            &state,
            role,
            [
                (role, Authority::Signer),
                (holder, grant),
                (other_actor, Authority::Signer),
            ],
            &signers,
            RoleMessage::Bootstrap {
                authority: holder.account_id,
            },
        )
    };
    let missing_grant = bootstrap(Authority::None);
    let exact_grant = bootstrap(Authority::Signer);
    let rejected = state.transition_from_public_transaction(&missing_grant, 1, 0);
    assert!(
        matches!(rejected, Err(lee::error::LeeError::ProgramExecutionFailed(reason)) if reason.contains("Unauthorized"))
    );
    assert!(
        state
            .get_account_by_id(role.account_id)
            .data
            .actor_state(program)
            .is_empty()
    );
    assert_eq!(state.get_account_by_id(role.account_id).nonce, Nonce(0));
    assert_eq!(state.get_account_by_id(holder.account_id).nonce, Nonce(0));

    state
        .transition_from_public_transaction(&exact_grant, 1, 0)
        .unwrap();
    assert_eq!(role_holder(&state, role), holder.account_id);
}

fn role_holder(state: &V03State, role: Actor) -> AccountId {
    authority::current_holder(
        state
            .get_account_by_id(role.account_id)
            .data
            .actor_state(role.program_account_id),
    )
    .unwrap()
}

fn role_transaction(
    state: &V03State,
    receiver: Actor,
    actors: impl IntoIterator<Item = (Actor, Authority)>,
    keys: &[&PublicAccountSecret],
    body: RoleMessage,
) -> PublicTransaction {
    let nonces: BTreeMap<_, _> = keys
        .iter()
        .map(|key| {
            let account = public_account_id(key);
            (account, state.get_account_by_id(account).nonce)
        })
        .collect();
    let signers: Vec<_> = keys
        .iter()
        .map(|key| {
            Signer::new(
                key,
                nonces[&public_account_id(key)],
                KeyType::Schnorr,
                KeyType::Schnorr,
            )
        })
        .collect();
    let message = Message::try_new(receiver, actors, nonces, body).unwrap();
    let witnesses = WitnessSet::sign(&message, &state.zone(), &signers);
    PublicTransaction::new(message, witnesses)
}
