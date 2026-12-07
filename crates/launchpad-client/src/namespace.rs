//! Namespace writes use Curve for settings and Role Authority for handover (ADR 0006).

use borsh::BorshSerialize;
use common::HashType;
use curve_core::{Message, compute_config_pda, compute_config_pda_seed};
use lee::{AccountId, program::Program};
use lee_core::{account::Actor, program::ProgramId};
use wallet::WalletSequencerClient;

use crate::invocation::invocation;
use crate::wallet_ops::submit_pinned_invocation;
use crate::{
    ClientError, ProgramHandle, PublicInvocation, PublicWriteWallet, Result,
    build_accept_admin_invocation, build_initialize_namespace_invocation,
    build_nominate_admin_invocation, build_renounce_admin_invocation, build_update_fee_invocation,
    build_update_treasury_invocation,
};

#[derive(Debug, Clone, Copy)]
pub enum NamespaceAction {
    Initialize {
        protocol_fee_bps: u16,
        treasury: AccountId,
    },
    UpdateFee {
        admin: AccountId,
        protocol_fee_bps: u16,
    },
    UpdateTreasury {
        admin: AccountId,
        treasury: AccountId,
    },
    /// Permanently remove the namespace administrator. The emergency role stays in place.
    RenounceAdmin {
        admin: AccountId,
    },
    SetFrozen {
        frozen: bool,
    },
}

#[derive(Debug, Clone, Copy)]
pub enum NamespaceHandoverAction {
    /// Signed by the current administrator. An all-zero `next` cancels the nomination.
    Nominate { admin: AccountId, next: AccountId },
    /// Signed by the nominee. A PDA nominee must accept through its owner program.
    Accept { nominee: AccountId },
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum AdminHandover {
    Nominated { nominee: AccountId },
    Cancelled,
    Accepted { admin: AccountId },
}

#[derive(Debug, Clone, Copy)]
pub struct NamespaceReceipt {
    pub transaction_hash: HashType,
    pub admin_handover: Option<AdminHandover>,
}

/// Submits one public namespace action and waits for a successful execution receipt.
pub async fn submit_namespace_action(
    wallet: &PublicWriteWallet<impl WalletSequencerClient>,
    program: &ProgramHandle,
    namespace: AccountId,
    action: NamespaceAction,
) -> Result<NamespaceReceipt> {
    let call = match action {
        NamespaceAction::Initialize {
            protocol_fee_bps,
            treasury,
        } => build_initialize_namespace_invocation(
            namespace,
            program.account_id,
            protocol_fee_bps,
            treasury,
        ),
        NamespaceAction::UpdateFee {
            admin,
            protocol_fee_bps,
        } => build_update_fee_invocation(namespace, program.account_id, admin, protocol_fee_bps),
        NamespaceAction::UpdateTreasury { admin, treasury } => {
            build_update_treasury_invocation(namespace, program.account_id, admin, treasury)
        }
        NamespaceAction::RenounceAdmin { admin } => {
            build_renounce_admin_invocation(namespace, program.account_id, admin)
        }
        NamespaceAction::SetFrozen { frozen } => {
            let config =
                crate::load_curve_config(namespace, wallet.client(), program.account_id).await?;
            let signer = config.emergency.authority();
            let target = Actor::new(signer, program.account_id);
            invocation(
                target,
                vec![
                    target,
                    Actor::new(
                        compute_config_pda(namespace, program.account_id),
                        program.account_id,
                    ),
                ],
                vec![target],
                Message::SetFrozen { namespace, frozen },
            )
            .with_pda(program.account_id, compute_config_pda_seed(namespace))
        }
    };
    let transaction_hash =
        submit_namespace_call(wallet, program.account_id, program.image_id(), call).await?;
    Ok(NamespaceReceipt {
        transaction_hash,
        admin_handover: None,
    })
}

/// Submits one handover step to the pinned Role Authority account and checks the trusted image.
pub async fn submit_namespace_handover(
    wallet: &PublicWriteWallet<impl WalletSequencerClient>,
    authority_image: &Program,
    namespace: AccountId,
    curve: AccountId,
    action: NamespaceHandoverAction,
) -> Result<NamespaceReceipt> {
    let (call, outcome) = match action {
        NamespaceHandoverAction::Nominate { admin, next } => (
            build_nominate_admin_invocation(namespace, curve, admin, next),
            if next == AccountId::default() {
                AdminHandover::Cancelled
            } else {
                AdminHandover::Nominated { nominee: next }
            },
        ),
        NamespaceHandoverAction::Accept { nominee } => (
            build_accept_admin_invocation(namespace, curve, nominee),
            AdminHandover::Accepted { admin: nominee },
        ),
    };
    let transaction_hash = submit_namespace_call(
        wallet,
        curve_core::AUTHORITY_PROGRAM_ACCOUNT_ID,
        authority_image.id(),
        call,
    )
    .await?;
    Ok(NamespaceReceipt {
        transaction_hash,
        admin_handover: Some(outcome),
    })
}

async fn submit_namespace_call<I: BorshSerialize>(
    wallet: &PublicWriteWallet<impl WalletSequencerClient>,
    program: AccountId,
    image_id: ProgramId,
    call: PublicInvocation<I>,
) -> Result<HashType> {
    for signer in call.required_signers() {
        if wallet.get_account_initial_key(signer).is_none() {
            return Err(ClientError::PublicSigningKeyUnavailable(signer));
        }
    }
    submit_pinned_invocation(wallet, program, image_id, call).await
}
