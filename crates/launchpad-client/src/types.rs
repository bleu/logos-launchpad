use std::str::FromStr;

use lee::AccountId;

use crate::{ClientError, Result};

pub(super) fn parse_base58_account_id(address: &str) -> Option<AccountId> {
    // A 32-byte account ID uses at most 44 Base58 characters.
    if address.len() > 44 {
        return None;
    }
    address.parse().ok()
}

pub(super) fn deserialize_base58_account_id<'de, D: serde::Deserializer<'de>>(
    deserializer: D,
) -> std::result::Result<AccountId, D::Error> {
    let address = <String as serde::Deserialize>::deserialize(deserializer)?;
    parse_base58_account_id(&address).ok_or_else(|| serde::de::Error::custom("invalid account ID"))
}

/// An account ID and the ledger where its holding exists.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum AccountLocation {
    Public(AccountId),
    Private(AccountId),
}

impl AccountLocation {
    #[must_use]
    pub fn account_id(self) -> AccountId {
        match self {
            Self::Public(account_id) | Self::Private(account_id) => account_id,
        }
    }

    #[must_use]
    pub fn is_private(self) -> bool {
        matches!(self, Self::Private(_))
    }
}

impl FromStr for AccountLocation {
    type Err = ClientError;

    fn from_str(raw: &str) -> Result<Self> {
        let (is_private, account) = match raw.split_once('/') {
            Some(("Public", account)) => (false, account),
            Some(("Private", account)) => (true, account),
            Some(_) => {
                return Err(ClientError::UnknownAccountLocationPrefix {
                    input: raw.to_owned(),
                });
            }
            None => (false, raw),
        };
        let account_id: AccountId =
            account
                .parse()
                .map_err(|source| ClientError::InvalidAccountId {
                    input: raw.to_owned(),
                    source,
                })?;
        Ok(if is_private {
            Self::Private(account_id)
        } else {
            Self::Public(account_id)
        })
    }
}

/// An account ID known to represent a private holding.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct PrivateAccountId(AccountId);

impl PrivateAccountId {
    #[must_use]
    pub fn account_id(self) -> AccountId {
        self.0
    }
}

impl From<PrivateAccountId> for AccountId {
    fn from(value: PrivateAccountId) -> Self {
        value.0
    }
}

impl FromStr for PrivateAccountId {
    type Err = ClientError;

    fn from_str(raw: &str) -> Result<Self> {
        let account = match raw.split_once('/') {
            Some(("Private", account)) => account,
            Some(("Public", _)) => {
                return Err(ClientError::PrivateAccountIdRequiresPrivateLocation {
                    input: raw.to_owned(),
                });
            }
            Some(_) => {
                return Err(ClientError::UnknownAccountLocationPrefix {
                    input: raw.to_owned(),
                });
            }
            None => raw,
        };
        account
            .parse()
            .map(Self)
            .map_err(|source| ClientError::InvalidAccountId {
                input: raw.to_owned(),
                source,
            })
    }
}

/// Stable identifiers for one factory-created curve sale.
#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Deserialize, serde::Serialize)]
pub struct FactorySale {
    #[serde(deserialize_with = "deserialize_base58_account_id")]
    pub namespace: AccountId,
    #[serde(deserialize_with = "deserialize_base58_account_id")]
    pub factory_program_id: AccountId,
    #[serde(deserialize_with = "deserialize_base58_account_id")]
    pub curve_program_id: AccountId,
    pub launch_salt: [u8; 32],
    #[serde(deserialize_with = "deserialize_base58_account_id")]
    pub collateral_definition: AccountId,
}

/// Stable identifiers for one factory-created fixed-price or weighted sale.
#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Deserialize, serde::Serialize)]
pub struct LbpSale {
    #[serde(deserialize_with = "deserialize_base58_account_id")]
    pub namespace: AccountId,
    #[serde(deserialize_with = "deserialize_base58_account_id")]
    pub namespace_program_id: AccountId,
    #[serde(deserialize_with = "deserialize_base58_account_id")]
    pub factory_program_id: AccountId,
    #[serde(deserialize_with = "deserialize_base58_account_id")]
    pub lbp_program_id: AccountId,
    pub launch_salt: [u8; 32],
    #[serde(deserialize_with = "deserialize_base58_account_id")]
    pub collateral_definition: AccountId,
}

/// Exact-output trade limits.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ExactOutputTradeTerms {
    pub amount_out: u128,
    pub max_amount_in: u128,
}

/// Exact-input trade limits.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ExactInputTradeTerms {
    pub amount_in: u128,
    pub min_amount_out: u128,
}

/// A pool and collateral definition that receive a fee collection call.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct PoolFeeTarget {
    pub pool: AccountId,
    pub collateral_definition: AccountId,
}
