//! Signed controller and PDA successor fixture for guest authority tests.
use lee_core::{
    account::{AccountId, Actor},
    program::{PdaSeed, ReceiveInput, Response, SyncMessage},
};
use lez_compat_core::authority::Message;

lee_core::actor_entrypoint!(raw handle);

const AUTHORITY: AccountId = AccountId::new([
    94, 144, 155, 106, 14, 146, 62, 120, 135, 16, 55, 144, 76, 89, 251, 81, 15, 154, 235, 51, 72,
    22, 124, 218, 6, 52, 198, 24, 253, 158, 192, 243,
]);

fn handle(input: &ReceiveInput) -> Response {
    let [mode, request @ ..] = input.message.as_slice() else {
        panic!("missing owner fixture mode");
    };
    if *mode == 2 {
        let seat = Actor::new(input.receiver.account_id, AUTHORITY);
        assert!(input.grants.contains(&seat), "relay needs the seat grant");
        return Response::keep_state().send(raw_call(seat, request).with_grants([seat]));
    }
    assert!(
        input.from.is_none() && input.is_authorized(),
        "owner controller must sign"
    );
    let seed = PdaSeed::new(*input.receiver.account_id.value());
    let pda = AccountId::for_public_pda(&input.receiver.program_account_id, &seed);
    let seat = Actor::new(pda, AUTHORITY);
    match (*mode, request) {
        (0, request) => forward(input, seat, seed, request),
        (1, [grant @ (0 | 1), message @ ..]) => {
            let seeds = (*grant == 1).then_some(seed);
            Response::keep_state().send(raw_call(seat, message).with_pda_seeds(seeds))
        }
        _ => panic!("invalid owner fixture request"),
    }
}

fn raw_call(seat: Actor, message: &[u8]) -> SyncMessage {
    let mut call = SyncMessage::new(seat, &());
    call.message = message.to_vec();
    call
}

fn forward(input: &ReceiveInput, seat: Actor, seed: PdaSeed, request: &[u8]) -> Response {
    let (program, request) = request.split_at(32);
    let program = AccountId::new(program.try_into().unwrap());
    let (co_signer, message) = match request {
        [0, message @ ..] => (None, message),
        [1, request @ ..] => {
            let (account, message) = request.split_at(32);
            (Some(AccountId::new(account.try_into().unwrap())), message)
        }
        _ => panic!("missing co-signer option"),
    };
    let message = message.to_vec();
    let forward = match co_signer {
        Some(co_signer) => Message::ForwardWithConsent {
            program,
            co_signer,
            message,
        },
        None => Message::Forward { program, message },
    };
    Response::keep_state().send(
        SyncMessage::new(seat, &forward)
            .with_pda_seeds([seed])
            .with_grants(
                co_signer
                    .map(|account| Actor::new(account, AUTHORITY))
                    .filter(|actor| input.grants.contains(actor)),
            ),
    )
}
