//! Local enrollment and membership inputs for the public buy allowlist.

use std::collections::HashSet;

use eligibility_policy::{
    CAPACITY, CONTEXT_BYTES, DEPTH, VERSION, leaf_hash, node_hash, padding_hash,
};
use lee::AccountId;
use rand::{
    RngCore, SeedableRng,
    rngs::{OsRng, StdRng},
    seq::index,
};

use crate::{
    AllowlistPolicy, BuyPolicy, ClientError, MembershipPath, SaleSelection,
    curve::factory_pool_addresses,
    lbp::lbp_addresses,
    types::{deserialize_base58_account_id, parse_base58_account_id},
};

#[derive(serde::Deserialize, serde::Serialize)]
#[serde(deny_unknown_fields)]
pub struct AllowlistBundle {
    pub sale: SaleSelection,
    pub policy: AllowlistPolicy,
    pub members: Vec<AllowlistMember>,
}

#[derive(serde::Deserialize, serde::Serialize)]
#[serde(deny_unknown_fields)]
pub struct AllowlistMember {
    #[serde(deserialize_with = "deserialize_base58_account_id")]
    pub address: AccountId,
    pub path: MembershipPath,
}

/// One participant's locally delivered membership for a public buy.
#[derive(Clone, serde::Deserialize, serde::Serialize)]
#[serde(deny_unknown_fields)]
pub struct TradeMembership {
    pub version: u8,
    #[serde(deserialize_with = "deserialize_base58_account_id")]
    pub namespace: AccountId,
    #[serde(deserialize_with = "deserialize_base58_account_id")]
    pub pool: AccountId,
    #[serde(deserialize_with = "deserialize_base58_account_id")]
    pub address: AccountId,
    pub path: MembershipPath,
}

impl TradeMembership {
    pub(super) fn verify_for(
        self,
        sale: SaleSelection,
        policy: &BuyPolicy,
        trader: AccountId,
    ) -> crate::Result<MembershipPath> {
        if self.version != 1 {
            return Err(ClientError::TradeMembershipVersion);
        }
        let (namespace, pool) = sale_context(sale);
        if self.namespace.value() != &namespace || self.pool.value() != &pool {
            return Err(ClientError::TradeMembershipSaleMismatch);
        }
        if self.address != trader {
            return Err(ClientError::TradeMembershipTraderMismatch);
        }
        policy
            .validate_binding(&namespace, &pool)
            .map_err(|_| ClientError::TradeMembershipInvalid)?;
        policy
            .admit(trader.value(), Some(&self.path))
            .map_err(|_| ClientError::TradeMembershipInvalid)?;
        Ok(self.path)
    }
}

#[derive(Debug, thiserror::Error)]
pub enum AllowlistError {
    #[error("allowlist needs at least one public trading address")]
    Empty,
    #[error("duplicate public trading address at entry {entry}")]
    DuplicateAddress { entry: usize },
    #[error("allowlist capacity is {CAPACITY} addresses")]
    Capacity,
    #[error("expected a public trading address at entry {entry}")]
    InvalidAddress { entry: usize },
    #[error("could not obtain randomness for the allowlist")]
    Entropy,
    #[error("allowlist bundle belongs to a different sale")]
    SaleMismatch,
    #[error("allowlist policy version or binding is invalid for this sale")]
    InvalidBinding,
    #[error("allowlist bundle has an invalid position at entry {entry}")]
    InvalidPosition { entry: usize },
    #[error("allowlist bundle has a duplicate position at entry {entry}")]
    DuplicatePosition { entry: usize },
    #[error("allowlist root does not match the full roster")]
    RootMismatch,
    #[error("allowlist membership proof failed at entry {entry}")]
    InvalidProof { entry: usize },
}

impl AllowlistBundle {
    pub fn policy_for(&self, sale: SaleSelection) -> Result<BuyPolicy, AllowlistError> {
        if self.sale != sale {
            return Err(AllowlistError::SaleMismatch);
        }
        let (namespace, pool) = sale_context(sale);
        let policy = BuyPolicy::Allowlist(self.policy.clone());
        policy
            .validate_binding(&namespace, &pool)
            .map_err(|_| AllowlistError::InvalidBinding)?;
        validate_size(self.members.len())?;
        let mut addresses = HashSet::with_capacity(self.members.len());
        let mut positions = HashSet::with_capacity(self.members.len());
        for (i, member) in self.members.iter().enumerate() {
            let entry = i + 1;
            if !addresses.insert(member.address) {
                return Err(AllowlistError::DuplicateAddress { entry });
            }
            if member.path.index >= CAPACITY {
                return Err(AllowlistError::InvalidPosition { entry });
            }
            if !positions.insert(member.path.index) {
                return Err(AllowlistError::DuplicatePosition { entry });
            }
            policy
                .admit(member.address.value(), Some(&member.path))
                .map_err(|_| AllowlistError::InvalidProof { entry })?;
        }
        if build_tree(&self.policy.context_bytes(), &self.members)[1] != self.policy.root {
            return Err(AllowlistError::RootMismatch);
        }
        Ok(policy)
    }

    pub fn build(sale: SaleSelection, addresses: &[String]) -> Result<Self, AllowlistError> {
        let capacity = CAPACITY as usize;
        validate_size(addresses.len())?;
        let accounts = addresses
            .iter()
            .enumerate()
            .map(|(i, address)| {
                let address = address.strip_prefix("Public/").unwrap_or(address);
                parse_base58_account_id(address)
                    .ok_or(AllowlistError::InvalidAddress { entry: i + 1 })
            })
            .collect::<Result<Vec<_>, _>>()?;
        let mut seen = HashSet::with_capacity(addresses.len());
        for (i, &account) in accounts.iter().enumerate() {
            if !seen.insert(account) {
                return Err(AllowlistError::DuplicateAddress { entry: i + 1 });
            }
        }
        let mut rng = StdRng::from_rng(OsRng).map_err(|_| AllowlistError::Entropy)?;
        let positions = index::sample(&mut rng, capacity, accounts.len());
        let mut members: Vec<_> = accounts
            .into_iter()
            .zip(positions)
            .map(|(address, index)| {
                let mut salt = [0; 32];
                rng.fill_bytes(&mut salt);
                AllowlistMember {
                    address,
                    path: MembershipPath {
                        index: index as u32,
                        salt,
                        siblings: [[0; 32]; DEPTH],
                    },
                }
            })
            .collect();
        let (namespace, pool) = sale_context(sale);
        let mut policy = AllowlistPolicy {
            version: VERSION,
            namespace,
            sale_policy_id: pool,
            root: [0; 32],
        };
        let tree = build_tree(&policy.context_bytes(), &members);
        policy.root = tree[1];
        let buy_policy = BuyPolicy::Allowlist(policy.clone());
        for (i, member) in members.iter_mut().enumerate() {
            let leaf = capacity + member.path.index as usize;
            member.path.siblings = std::array::from_fn(|level| tree[(leaf >> level) ^ 1]);
            buy_policy
                .admit(member.address.value(), Some(&member.path))
                .map_err(|_| AllowlistError::InvalidProof { entry: i + 1 })?;
        }
        Ok(Self {
            sale,
            policy,
            members,
        })
    }
}

fn validate_size(count: usize) -> Result<(), AllowlistError> {
    if count == 0 {
        return Err(AllowlistError::Empty);
    }
    if count > CAPACITY as usize {
        return Err(AllowlistError::Capacity);
    }
    Ok(())
}

fn sale_context(sale: SaleSelection) -> ([u8; 32], [u8; 32]) {
    let (namespace, pool) = match sale {
        SaleSelection::BondingCurve(sale) => (sale.namespace, factory_pool_addresses(sale).pool),
        SaleSelection::FixedPrice(sale) | SaleSelection::Weighted(sale) => {
            (sale.namespace, lbp_addresses(sale).pool)
        }
    };
    (*namespace.value(), *pool.value())
}

fn build_tree(context: &[u8; CONTEXT_BYTES], members: &[AllowlistMember]) -> Vec<[u8; 32]> {
    let capacity = CAPACITY as usize;
    let mut tree = vec![[0; 32]; 2 * capacity];
    for (index, leaf) in tree[capacity..].iter_mut().enumerate() {
        *leaf = padding_hash(context, index as u32);
    }
    for member in members {
        tree[capacity + member.path.index as usize] =
            leaf_hash(context, member.address.value(), &member.path.salt);
    }
    for node in (1..capacity).rev() {
        tree[node] = node_hash(context, &tree[2 * node], &tree[2 * node + 1]);
    }
    tree
}
