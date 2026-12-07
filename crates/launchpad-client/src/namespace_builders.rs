use curve_core::{Message as CurveInstruction, compute_admin_role, compute_config_pda};
use lee::AccountId;
use lee_core::account::Actor;
use lez_compat_core::authority::Message as RoleInstruction;

use crate::PublicInvocation;
use crate::invocation::{
    authority_actor, build_accept_role_invocation, build_nominate_role_invocation, invocation,
};

fn namespace_grants(signer: AccountId, curve: AccountId) -> Vec<Actor> {
    vec![Actor::new(signer, curve), authority_actor(signer)]
}

fn namespace_actors(namespace: AccountId, curve: AccountId, signer: AccountId) -> Vec<Actor> {
    vec![
        Actor::new(signer, curve),
        Actor::new(compute_config_pda(namespace, curve), curve),
        Actor::new(
            curve_core::compute_admin_role(namespace, curve),
            curve_core::AUTHORITY_PROGRAM_ACCOUNT_ID,
        ),
        Actor::new(signer, curve_core::AUTHORITY_PROGRAM_ACCOUNT_ID),
    ]
}

pub fn build_initialize_namespace_invocation(
    namespace: AccountId,
    curve: AccountId,
    fee: u16,
    treasury: AccountId,
) -> PublicInvocation<CurveInstruction> {
    invocation(
        Actor::new(namespace, curve),
        namespace_actors(namespace, curve, namespace),
        namespace_grants(namespace, curve),
        CurveInstruction::InitializeNamespace {
            namespace,
            protocol_fee_bps: fee.into(),
            treasury,
        },
    )
    .with_pda(curve, curve_core::compute_config_pda_seed(namespace))
    .with_pda(curve, curve_core::compute_admin_role_seed(namespace))
}
pub fn build_update_fee_invocation(
    namespace: AccountId,
    curve: AccountId,
    admin: AccountId,
    fee: u16,
) -> PublicInvocation<CurveInstruction> {
    invocation(
        Actor::new(admin, curve),
        namespace_actors(namespace, curve, admin),
        namespace_grants(admin, curve),
        CurveInstruction::UpdateFee {
            namespace,
            protocol_fee_bps: fee.into(),
        },
    )
}
pub fn build_update_treasury_invocation(
    namespace: AccountId,
    curve: AccountId,
    admin: AccountId,
    treasury: AccountId,
) -> PublicInvocation<CurveInstruction> {
    invocation(
        Actor::new(admin, curve),
        namespace_actors(namespace, curve, admin),
        namespace_grants(admin, curve),
        CurveInstruction::UpdateTreasury {
            namespace,
            treasury,
        },
    )
}
pub fn build_renounce_admin_invocation(
    namespace: AccountId,
    curve: AccountId,
    admin: AccountId,
) -> PublicInvocation<CurveInstruction> {
    invocation(
        Actor::new(admin, curve),
        namespace_actors(namespace, curve, admin),
        namespace_grants(admin, curve),
        CurveInstruction::RenounceAdmin { namespace },
    )
}
pub fn build_nominate_admin_invocation(
    namespace: AccountId,
    curve: AccountId,
    admin: AccountId,
    next: AccountId,
) -> PublicInvocation<RoleInstruction> {
    build_nominate_role_invocation(compute_admin_role(namespace, curve), admin, next)
}

pub fn build_accept_admin_invocation(
    namespace: AccountId,
    curve: AccountId,
    nominee: AccountId,
) -> PublicInvocation<RoleInstruction> {
    build_accept_role_invocation(compute_admin_role(namespace, curve), nominee)
}
