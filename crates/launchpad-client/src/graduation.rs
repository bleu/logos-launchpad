use common::HashType;
use factory_core::{FactoryState, Message as FactoryInstruction, SettlementStage};
use lee::AccountId;
use lee_core::account::Actor;
use wallet::WalletSequencerClient;

use crate::curve::{
    admit_factory_accounts, factory_actors, factory_pool_addresses, validate_factory_state,
};
use crate::invocation::{associated_token_account, invocation, token_actor};
use crate::lbp::{lbp_addresses, lbp_setup_invocation, validate_lbp_factory_state};
use crate::sale_info::{SavedFactorySale, load_funded_sale, read_saved_factory_sale};
use crate::{
    ClientError, FactorySale, LbpSale, ProgramHandle, PublicInvocation, PublicWriteWallet, Result,
    load_curve_config, submit_public_invocation,
};

/// Persisted terms select the adapter. A creator hint only admits the resolved payout accounts.
#[derive(Debug, Clone, Copy)]
pub enum GraduationTarget<'a> {
    Curve {
        sale: FactorySale,
        state: &'a FactoryState,
        creator_hint: AccountId,
    },
    Lbp {
        sale: LbpSale,
        state: &'a factory_core::LbpLaunchState,
        creator_hint: AccountId,
    },
}

/// The callback has a fixed typed context and no arbitrary account extension.
pub fn build_graduation_invocation(
    target: GraduationTarget<'_>,
    treasury: AccountId,
) -> Result<PublicInvocation<FactoryInstruction>> {
    let (mut call, factory, hook, definition, collateral) = match target {
        GraduationTarget::Curve {
            sale,
            state,
            creator_hint,
        } => {
            validate_factory_state(sale, state)?;
            let hook = state
                .graduation_hook
                .as_ref()
                .ok_or(ClientError::GraduationNotConfigured)?;
            let a = factory_pool_addresses(sale);
            let call = admit_factory_accounts(
                invocation(
                    Actor::new(a.factory, sale.factory_program_id),
                    factory_actors(sale, creator_hint, Some(treasury)),
                    vec![],
                    FactoryInstruction::ExecuteGraduationHook {
                        creator_hint: Some(creator_hint),
                    },
                ),
                sale,
            )
            .with_holding(creator_hint, a.token_definition)
            .with_holding(creator_hint, sale.collateral_definition);
            (
                call,
                a.factory,
                hook,
                a.token_definition,
                sale.collateral_definition,
            )
        }
        GraduationTarget::Lbp {
            sale,
            state,
            creator_hint,
        } => {
            validate_lbp_factory_state(sale, state)?;
            let hook = state
                .graduation_hook
                .as_ref()
                .ok_or(ClientError::GraduationNotConfigured)?;
            let a = lbp_addresses(sale);
            let call = lbp_setup_invocation(
                sale,
                creator_hint,
                vec![],
                FactoryInstruction::ExecuteGraduationHook {
                    creator_hint: Some(creator_hint),
                },
            );
            (
                call,
                a.factory,
                hook,
                a.token_definition,
                sale.collateral_definition,
            )
        }
    };
    let custody = factory_core::compute_graduation_pda(hook.program_id, factory);
    call.actors.push(Actor::new(custody, hook.program_id));
    call.actors.push(token_actor(custody));
    for owner in [custody, treasury] {
        for token in [definition, collateral] {
            call.actors
                .push(token_actor(associated_token_account(owner, token)));
            call = call.with_holding(owner, token);
        }
    }
    let mut seen = std::collections::HashSet::new();
    call.actors.retain(|actor| seen.insert(*actor));
    Ok(call.with_pda(
        hook.program_id,
        factory_core::compute_graduation_seed(factory),
    ))
}

#[derive(Debug, Clone, Copy)]
pub struct GraduationRequest {
    pub namespace: AccountId,
    pub launch_salt: [u8; 32],
    pub creator_hint: AccountId,
    pub fee_payer: AccountId,
    pub distribution: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, strum::IntoStaticStr)]
#[strum(serialize_all = "snake_case")]
pub enum GraduationStage {
    Unstarted,
    Unselected,
    Ready,
    Withdrawn,
    HookReady,
    Graduated,
}

impl GraduationStage {
    pub fn needs_another_call(self) -> bool {
        self != Self::Graduated
    }
}

#[derive(Debug)]
pub struct GraduationReceipt {
    pub transaction_hash: HashType,
    /// A separate read after execution. It does not identify this invocation's effects.
    pub observed_stage: Result<GraduationStage>,
}

/// Execute one graduation stage. A failed progress read does not undo a successful receipt.
pub async fn graduate(
    wallet: &PublicWriteWallet<impl WalletSequencerClient>,
    factory: &ProgramHandle,
    request: GraduationRequest,
) -> Result<GraduationReceipt> {
    let sale = load_funded_sale(
        wallet.client(),
        request.namespace,
        factory.account_id,
        request.launch_salt,
    )
    .await?;
    let (target, hook, namespace_program) = match &sale {
        SavedFactorySale::Curve(sale, state) => (
            GraduationTarget::Curve {
                sale: *sale,
                state,
                creator_hint: request.creator_hint,
            },
            &state.graduation_hook,
            sale.curve_program_id,
        ),
        SavedFactorySale::Lbp(sale, state) => (
            GraduationTarget::Lbp {
                sale: *sale,
                state,
                creator_hint: request.creator_hint,
            },
            &state.graduation_hook,
            sale.namespace_program_id,
        ),
    };
    hook.as_ref().ok_or(ClientError::GraduationNotConfigured)?;
    let treasury = load_curve_config(request.namespace, wallet.client(), namespace_program)
        .await?
        .treasury;
    let mut call = if request.distribution {
        crate::distribution::graduation(target, treasury)?
    } else {
        build_graduation_invocation(target, treasury)?
    };
    call.fee_payer = Some(request.fee_payer);
    let transaction_hash = submit_public_invocation(wallet, factory, call).await?;
    let observed_stage = read_saved_factory_sale(
        wallet.client(),
        request.namespace,
        factory.account_id,
        request.launch_salt,
    )
    .await
    .and_then(|(_, observed)| observed_stage(&sale, observed));
    Ok(GraduationReceipt {
        transaction_hash,
        observed_stage,
    })
}

fn observed_stage(before: &SavedFactorySale, after: SavedFactorySale) -> Result<GraduationStage> {
    use lbp_core::SettlementProgress;

    let (before, after) = match (before, after) {
        (SavedFactorySale::Curve(sale, before), SavedFactorySale::Curve(observed, after))
            if *sale == observed && after.creation_stage == factory_core::CreationStage::Active =>
        {
            (
                curve_stage(before.settlement_stage)?,
                curve_stage(after.settlement_stage)?,
            )
        }
        (SavedFactorySale::Lbp(sale, before), SavedFactorySale::Lbp(observed, after))
            if *sale == observed
                && before.mode == after.mode
                && after.creation_stage == factory_core::LbpCreationStage::Complete
                && before.settlement_progress == SettlementProgress::Unselected =>
        {
            let after = match after.settlement_progress {
                SettlementProgress::Unselected => GraduationStage::Unselected,
                SettlementProgress::Graduated => GraduationStage::Graduated,
                _ => return Err(ClientError::FactorySaleMismatch),
            };
            (GraduationStage::Unselected, after)
        }
        _ => return Err(ClientError::FactorySaleMismatch),
    };
    if after <= before {
        return Err(ClientError::GraduationProgressUnverified);
    }
    Ok(after)
}

fn curve_stage(stage: SettlementStage) -> Result<GraduationStage> {
    match stage {
        SettlementStage::Unstarted => Ok(GraduationStage::Unstarted),
        SettlementStage::Ready => Ok(GraduationStage::Ready),
        SettlementStage::Withdrawn { .. } => Ok(GraduationStage::Withdrawn),
        SettlementStage::HookReady { .. } => Ok(GraduationStage::HookReady),
        SettlementStage::Graduated => Ok(GraduationStage::Graduated),
        SettlementStage::Complete => Err(ClientError::FactorySaleMismatch),
    }
}
