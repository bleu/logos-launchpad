use borsh::{BorshDeserialize, BorshSerialize};
use serde::{Deserialize, Serialize};

#[derive(
    Debug, Clone, Copy, PartialEq, Eq, BorshSerialize, BorshDeserialize, Serialize, Deserialize,
)]
pub enum SettlementProgress {
    Unselected,
    ManualComplete,
}

#[derive(
    Debug,
    Clone,
    Copy,
    Default,
    PartialEq,
    Eq,
    BorshSerialize,
    BorshDeserialize,
    Serialize,
    Deserialize,
)]
pub struct SettlementAmounts {
    pub launch_tokens: u128,
    pub collateral: u128,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SettlementError {
    AlreadySettled,
}

impl SettlementProgress {
    pub fn is_complete(self) -> bool {
        self == Self::ManualComplete
    }

    pub fn ensure_available(self) -> Result<(), SettlementError> {
        if self.is_complete() {
            return Err(SettlementError::AlreadySettled);
        }
        Ok(())
    }

    pub fn finish_manual(&mut self) -> Result<(), SettlementError> {
        self.ensure_available()?;
        *self = Self::ManualComplete;
        Ok(())
    }
}
