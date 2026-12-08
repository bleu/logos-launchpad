use lee_core::{account::AccountId, program::PdaSeed};
use lez_compat_core::authority::{CurrentAuthority, Message};

fn wire(message: Message, expected: Vec<u8>) {
    assert_eq!(borsh::to_vec(&message).unwrap(), expected);
    assert_eq!(borsh::from_slice::<Message>(&expected).unwrap(), message);
}

#[test]
fn bootstrap_and_renounce_keep_their_role_policy_on_wire() {
    let authority = AccountId::new([2; 32]);
    wire(
        Message::Bootstrap { authority },
        [vec![0], vec![2; 32]].concat(),
    );
    wire(
        Message::BootstrapTransferOnly { authority },
        [vec![9], vec![2; 32]].concat(),
    );
    wire(
        Message::Renounce {
            role: AccountId::new([1; 32]),
        },
        [vec![7], vec![1; 32]].concat(),
    );
}

#[test]
fn nomination_and_acceptance_have_distinct_wire_messages() {
    let role = AccountId::new([1; 32]);
    wire(
        Message::Nominate {
            role,
            next: AccountId::new([2; 32]),
        },
        [vec![1], vec![1; 32], vec![2; 32]].concat(),
    );
    wire(
        Message::Accept {
            role,
            pda_seed: None,
        },
        [vec![2], vec![1; 32], vec![0]].concat(),
    );
    wire(
        Message::Accept {
            role,
            pda_seed: Some(PdaSeed::new([3; 32])),
        },
        [vec![2], vec![1; 32], vec![1], vec![3; 32]].concat(),
    );
}

#[test]
fn legacy_transfer_bytes_are_not_handover_messages() {
    for bytes in [
        [vec![5], vec![1; 32], vec![2; 32]].concat(),
        [vec![9], vec![1; 32], vec![2; 32], vec![3; 32]].concat(),
        [vec![17], vec![1; 32], vec![2; 32], vec![3; 33]].concat(),
    ] {
        assert!(borsh::from_slice::<Message>(&bytes).is_err());
    }
}

#[test]
fn authority_resolution_returns_two_account_ids() {
    wire(Message::Resolve, vec![10]);
    let reply = CurrentAuthority {
        role: AccountId::new([1; 32]),
        authority: AccountId::new([2; 32]),
    };
    let expected = [vec![1; 32], vec![2; 32]].concat();
    assert_eq!(borsh::to_vec(&reply).unwrap(), expected);
    assert_eq!(
        borsh::from_slice::<CurrentAuthority>(&expected).unwrap(),
        reply
    );
}
