use borsh::{BorshDeserialize, BorshSerialize};
use lee_core::account::{AccountId, Actor};

#[derive(BorshDeserialize, BorshSerialize)]
pub struct PrivateCurveBuy {
    pub curve: Actor,
    pub instruction: curve_core::Message,
    pub collateral: AccountId,
    pub launch: AccountId,
    pub collateral_return: AccountId,
    pub launch_return: AccountId,
    pub cap: u128,
    pub output: u128,
    pub change: u128,
}
