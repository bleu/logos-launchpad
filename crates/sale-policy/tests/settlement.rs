use borsh::{BorshDeserialize, BorshSerialize};
use sale_policy::{SettlementAmounts, SettlementError, SettlementProgress};
use serde::{Deserialize, Serialize};

#[test]
fn settlement_can_only_complete_once() {
    let mut progress = SettlementProgress::Unselected;
    assert_eq!(progress.ensure_available(), Ok(()));
    progress.finish_manual().unwrap();
    assert!(progress.is_complete());
    assert_eq!(
        progress.ensure_available(),
        Err(SettlementError::AlreadySettled)
    );
    assert_eq!(
        progress.finish_manual(),
        Err(SettlementError::AlreadySettled)
    );
    assert_eq!(progress, SettlementProgress::ManualComplete);
}

#[test]
fn persisted_types_have_borsh_and_serde_traits() {
    fn assert_traits<T>()
    where
        T: BorshSerialize + BorshDeserialize + Serialize + for<'de> Deserialize<'de>,
    {
    }
    assert_traits::<SettlementProgress>();
    assert_traits::<SettlementAmounts>();
}

#[test]
fn borsh_round_trip_and_enum_tags() {
    for (progress, tag) in [
        SettlementProgress::Unselected,
        SettlementProgress::ManualComplete,
    ]
    .into_iter()
    .zip(0u8..2)
    {
        let bytes = borsh::to_vec(&progress).unwrap();
        assert_eq!(bytes, vec![tag]);
        assert_eq!(
            borsh::from_slice::<SettlementProgress>(&bytes).unwrap(),
            progress
        );
    }
    for launch_tokens in [0u128, 1, u128::MAX] {
        for collateral in [0u128, 1, u128::MAX] {
            let amounts = SettlementAmounts {
                launch_tokens,
                collateral,
            };
            let bytes = borsh::to_vec(&amounts).unwrap();
            let expected = [launch_tokens.to_le_bytes(), collateral.to_le_bytes()].concat();
            assert_eq!(bytes, expected);
            assert_eq!(
                borsh::from_slice::<SettlementAmounts>(&bytes).unwrap(),
                amounts
            );
        }
    }
}

#[test]
fn borsh_rejects_unknown_tags_truncated_amounts_and_trailing_bytes() {
    assert!(borsh::from_slice::<SettlementProgress>(&[2]).is_err());
    assert!(borsh::from_slice::<SettlementProgress>(&[0, 0]).is_err());
    assert!(borsh::from_slice::<SettlementAmounts>(&[0; 31]).is_err());
    assert!(borsh::from_slice::<SettlementAmounts>(&[0; 33]).is_err());
}
