use borsh::{BorshDeserialize, BorshSerialize};
use serde::{Deserialize, Serialize};

#[derive(
    Debug,
    Default,
    Clone,
    Copy,
    PartialEq,
    Eq,
    BorshSerialize,
    BorshDeserialize,
    Serialize,
    Deserialize,
)]
pub enum EarlyClosePolicy {
    #[default]
    Disabled,
    CreatorControlled,
}

#[derive(
    Debug, Clone, Copy, PartialEq, Eq, BorshSerialize, BorshDeserialize, Serialize, Deserialize,
)]
pub enum EarlyCloseControl {
    Disabled,
    Available,
    Exercised,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum EarlyCloseError {
    Disabled,
    AlreadyExercised,
}

impl EarlyCloseControl {
    pub fn new(policy: EarlyClosePolicy) -> Self {
        match policy {
            EarlyClosePolicy::Disabled => Self::Disabled,
            EarlyClosePolicy::CreatorControlled => Self::Available,
        }
    }

    pub fn policy(self) -> EarlyClosePolicy {
        match self {
            Self::Disabled => EarlyClosePolicy::Disabled,
            Self::Available | Self::Exercised => EarlyClosePolicy::CreatorControlled,
        }
    }

    pub fn is_exercised(self) -> bool {
        self == Self::Exercised
    }

    /// Callers must authenticate authority and enforce closure and inclusion bounds.
    pub fn exercise(&mut self) -> Result<(), EarlyCloseError> {
        match *self {
            Self::Disabled => Err(EarlyCloseError::Disabled),
            Self::Available => {
                *self = Self::Exercised;
                Ok(())
            }
            Self::Exercised => Err(EarlyCloseError::AlreadyExercised),
        }
    }
}

#[derive(
    Debug, Clone, Copy, PartialEq, Eq, BorshSerialize, BorshDeserialize, Serialize, Deserialize,
)]
pub enum TradeControl {
    Running,
    Paused,
}

impl TradeControl {
    pub fn is_paused(self) -> bool {
        self == Self::Paused
    }

    /// Callers must authenticate authority and enforce closure and inclusion bounds first.
    pub fn set_paused(&mut self, paused: bool) -> bool {
        let next = if paused { Self::Paused } else { Self::Running };
        let changed = *self != next;
        *self = next;
        changed
    }
}
