use common::HashType;
use curve_core::{AdminCandidate, Message, compute_config_pda, compute_config_pda_seed};
use lee::AccountId;
use lee_core::{account::Actor, signing_key::SigningKeyState};
use wallet::WalletSequencerClient;

use crate::invocation::invocation;
use crate::{
    ClientError, ProgramHandle, PublicWriteWallet, Result, build_initialize_namespace_invocation,
    build_renounce_admin_invocation, build_transfer_admin_invocation, build_update_fee_invocation,
    build_update_treasury_invocation, submit_public_invocation,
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
    /// The current administrator signs. The public initial key descriptor must match `new_admin`.
    TransferAdmin {
        admin: AccountId,
        new_admin: AccountId,
        initial_key: [u8; 33],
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
pub struct NamespaceReceipt {
    pub transaction_hash: HashType,
    /// The administrator installed by this transfer, if the action was a transfer.
    pub new_admin: Option<AccountId>,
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
        NamespaceAction::TransferAdmin {
            admin,
            new_admin,
            initial_key,
        } => {
            let key: SigningKeyState =
                borsh::from_slice(&initial_key).map_err(|_| ClientError::InvalidAdminInitialKey)?;
            if AccountId::for_initial_key(&key) != Some(new_admin) {
                return Err(ClientError::InvalidAdminInitialKey);
            }
            build_transfer_admin_invocation(
                namespace,
                program.account_id,
                admin,
                new_admin,
                AdminCandidate::Signer { initial_key },
            )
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
    for signer in call.required_signers() {
        if wallet.get_account_initial_key(signer).is_none() {
            return Err(ClientError::PublicSigningKeyUnavailable(signer));
        }
    }
    let transaction_hash = submit_public_invocation(wallet, program, call).await?;
    let new_admin = match action {
        NamespaceAction::TransferAdmin { new_admin, .. } => Some(new_admin),
        _ => None,
    };
    Ok(NamespaceReceipt {
        transaction_hash,
        new_admin,
    })
}
