// Copyright (c) 2026 mmlado. Adapted from the upstream slot tests for Launchpad.

use lee_core::{account::AccountId, program::PdaSeed};
use lez_authority_core::{AuthorityError, AuthoritySlot, Holder};

const KEY: AccountId = AccountId::new([1; 32]);
const OTHER: AccountId = AccountId::new([2; 32]);
const GOVERNANCE: AccountId = AccountId::new([6; 32]);

fn key(account: AccountId) -> Holder {
    Holder { account, via: None }
}

fn held_by_key_with(nominee: Option<AccountId>) -> AuthoritySlot {
    AuthoritySlot::Held {
        holder: key(KEY),
        nominee,
    }
}

fn after(
    mut slot: AuthoritySlot,
    op: impl FnOnce(&mut AuthoritySlot) -> Result<(), AuthorityError>,
) -> Result<AuthoritySlot, AuthorityError> {
    let before = slot.clone();
    op(&mut slot).inspect_err(|error| {
        assert_eq!(
            slot, before,
            "the refused operation ({error:?}) changed the slot"
        );
    })?;
    Ok(slot)
}

#[test]
fn existing_slot_encodings_keep_their_bytes() {
    let pda_holder = Holder {
        account: KEY,
        via: Some(GOVERNANCE),
    };
    for (slot, bytes) in [
        (AuthoritySlot::Unset, vec![0]),
        (
            held_by_key_with(None),
            [&[1][..], &[1; 32], &[0, 0]].concat(),
        ),
        (AuthoritySlot::Renounced, vec![2]),
        (
            AuthoritySlot::Offered { nominee: KEY },
            [&[3][..], &[1; 32]].concat(),
        ),
        (
            AuthoritySlot::Held {
                holder: pda_holder,
                nominee: Some(OTHER),
            },
            [&[1][..], &[1; 32], &[1], &[6; 32], &[1], &[2; 32]].concat(),
        ),
    ] {
        assert_eq!(borsh::to_vec(&slot).unwrap(), bytes);
        assert_eq!(borsh::from_slice::<AuthoritySlot>(&bytes).unwrap(), slot);
    }
}

#[test]
fn a_key_nominee_accepts_and_the_offer_ends() {
    for slot in [
        held_by_key_with(Some(OTHER)),
        AuthoritySlot::Offered { nominee: OTHER },
    ] {
        assert_eq!(
            after(slot, |slot| slot.accept(key(OTHER), None)),
            Ok(AuthoritySlot::held(key(OTHER)))
        );
    }
}

#[test]
fn a_pda_nominee_accepts_through_its_program_with_the_seed() {
    let seed = PdaSeed::new([9; 32]);
    let pda = Holder {
        account: AccountId::for_public_pda(&GOVERNANCE, &seed),
        via: Some(GOVERNANCE),
    };
    assert_eq!(
        after(held_by_key_with(Some(pda.account)), |slot| {
            slot.accept(pda, Some(seed))
        }),
        Ok(AuthoritySlot::held(pda))
    );
}

#[test]
fn accept_checks_the_slot_and_nominee_before_the_seed() {
    let stranger = Holder {
        account: GOVERNANCE,
        via: Some(KEY),
    };
    for (slot, error) in [
        (AuthoritySlot::Renounced, AuthorityError::Renounced),
        (AuthoritySlot::Unset, AuthorityError::NoNomination),
        (held_by_key_with(None), AuthorityError::NoNomination),
        (held_by_key_with(Some(OTHER)), AuthorityError::NotNominee),
    ] {
        assert_eq!(after(slot, |slot| slot.accept(stranger, None)), Err(error));
    }
}

#[test]
fn a_nominee_whose_seed_does_not_derive_it_is_refused() {
    let seed = PdaSeed::new([9; 32]);
    let pda = AccountId::for_public_pda(&GOVERNANCE, &seed);
    let through = |via| Holder {
        account: pda,
        via: Some(via),
    };
    for (by, pda_seed) in [
        (through(GOVERNANCE), Some(PdaSeed::new([8; 32]))),
        (through(GOVERNANCE), None),
        (through(OTHER), Some(seed)),
        (key(pda), Some(seed)),
    ] {
        assert_eq!(
            after(held_by_key_with(Some(pda)), |slot| slot
                .accept(by, pda_seed)),
            Err(AuthorityError::SeedProofFailed),
        );
    }
}
