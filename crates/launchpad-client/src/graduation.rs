use factory_core::{FactoryState, Message as FactoryInstruction};
use lee::AccountId;
use lee_core::account::Actor;

use crate::curve::{curve_factory_invocation, factory_pool_addresses, validate_factory_state};
use crate::lbp::{lbp_addresses, lbp_setup_invocation, validate_lbp_factory_state};
use crate::{ClientError, FactorySale, LbpSale, PublicInvocation, Result};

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
            let call = curve_factory_invocation(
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
    call = call
        .with_actor(Actor::new(custody, hook.program_id))
        .with_ata_holding(treasury, collateral);
    for asset in [definition, collateral] {
        call = call.with_ata_holding(custody, asset);
    }
    Ok(call.with_pda(
        hook.program_id,
        factory_core::compute_graduation_seed(factory),
    ))
}
