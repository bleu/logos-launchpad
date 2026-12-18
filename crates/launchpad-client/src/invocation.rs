use std::collections::HashSet;

use borsh::BorshSerialize;
use curve_core::token_custody;
use lee::AccountId;
use lee_core::account::Actor;
use lez_compat_core::authority::Message as RoleInstruction;
use wallet::AccountIdentity;

use crate::{ClientError, Result};

/// Typed message and declared actor states. Actor order does not encode instruction arguments.
#[derive(Debug, Clone)]
pub struct PublicInvocation<I> {
    pub destination: Actor,
    pub actors: Vec<Actor>,
    signer_grants: Vec<Actor>,
    pub instruction: I,
    pub fee_payer: Option<AccountId>,
    pub pda_accounts: Vec<(AccountId, lee_core::program::PdaSeed)>,
}
impl<I> PublicInvocation<I> {
    /// Application signer grants scoped to exact actors. Fee payment is separate.
    pub fn signer_grants(&self) -> &[Actor] {
        &self.signer_grants
    }

    /// Unique account IDs for the wallet ownership check.
    pub fn required_signers(&self) -> impl Iterator<Item = AccountId> + '_ {
        let mut seen = HashSet::new();
        self.signer_grants
            .iter()
            .map(|actor| actor.account_id)
            .filter(move |account| seen.insert(*account))
    }

    /// Wallet mentions retain admission evidence without granting PDA authorization.
    pub fn account_mentions(&self) -> Vec<wallet::AccountMention> {
        self.actors
            .iter()
            .map(|actor| {
                let signs = self.signer_grants.contains(actor);
                let identity = if signs {
                    AccountIdentity::Public(actor.account_id)
                } else if let Some((program, seed)) =
                    self.pda_accounts.iter().find(|(program, seed)| {
                        AccountId::for_public_pda(program, seed) == actor.account_id
                    })
                {
                    AccountIdentity::PublicPda {
                        program: *program,
                        seed: *seed,
                    }
                } else {
                    AccountIdentity::PublicNoSign(actor.account_id)
                };
                let mention = identity.select_program_actor_state(actor.program_account_id);
                if signs {
                    mention
                } else {
                    mention.without_authorization()
                }
            })
            .collect()
    }
    pub(super) fn with_pda(mut self, program: AccountId, seed: lee_core::program::PdaSeed) -> Self {
        if !self.pda_accounts.contains(&(program, seed)) {
            self.pda_accounts.push((program, seed));
        }
        self
    }
    pub(super) fn with_actor(mut self, actor: Actor) -> Self {
        if !self.actors.contains(&actor) {
            self.actors.push(actor);
        }
        self
    }
    pub(super) fn with_fee_holdings(
        self,
        treasury: AccountId,
        recipient: AccountId,
        collateral: AccountId,
    ) -> Self {
        let call = self.with_ata_holding(treasury, collateral);
        if recipient == AccountId::default() {
            call
        } else {
            call.with_ata_holding(recipient, collateral)
        }
    }

    pub(super) fn with_ata_holding(self, owner: AccountId, definition: AccountId) -> Self {
        self.with_actor(token_custody::token_actor(token_custody::holding_address(
            owner, definition,
        )))
        .with_pda(
            token_custody::ATA_PROGRAM_ACCOUNT_ID,
            token_custody::holding_seed(owner, definition),
        )
    }
}
impl<I: BorshSerialize> PublicInvocation<I> {
    pub fn message_bytes(&self) -> Result<Vec<u8>> {
        borsh::to_vec(&self.instruction).map_err(ClientError::EncodeMessage)
    }
}

pub(super) fn invocation<I>(
    destination: Actor,
    mut actors: Vec<Actor>,
    mut signer_grants: Vec<Actor>,
    instruction: I,
) -> PublicInvocation<I> {
    actors.insert(0, destination);
    let mut unique = Vec::new();
    for actor in actors {
        if !unique.contains(&actor) {
            unique.push(actor);
        }
    }
    debug_assert!(signer_grants.iter().all(|actor| unique.contains(actor)));
    let mut seen = HashSet::new();
    signer_grants.retain(|actor| seen.insert(*actor));
    PublicInvocation {
        destination,
        actors: unique,
        signer_grants,
        instruction,
        fee_payer: None,
        pda_accounts: vec![],
    }
}

#[derive(Debug, Clone, Copy)]
pub(super) struct FactoryPoolAddresses {
    pub(super) factory: AccountId,
    pub(super) token_definition: AccountId,
    pub(super) creator_escrow: AccountId,
    pub(super) pool: AccountId,
}

pub(super) fn pause_invocation(
    namespace: AccountId,
    namespace_program: AccountId,
    salt: [u8; 32],
    factory: Actor,
    pool: Actor,
    emergency_authority: AccountId,
    paused: bool,
) -> PublicInvocation<factory_core::Message> {
    let signer = Actor::new(emergency_authority, namespace_program);
    let config = curve_core::compute_config_pda(namespace, namespace_program);
    invocation(
        factory,
        vec![
            signer,
            Actor::new(config, namespace_program),
            Actor::new(factory.account_id, pool.program_account_id),
            pool,
            clock_actor(),
        ],
        vec![signer],
        factory_core::Message::SetPaused {
            emergency_authority,
            paused,
        },
    )
    .with_pda(
        factory.program_account_id,
        factory_core::compute_factory_seed(namespace, salt),
    )
    .with_pda(
        namespace_program,
        curve_core::compute_config_pda_seed(namespace),
    )
}

/// Builds a nomination signed by the current holder. An all-zero `next` cancels the nomination.
pub fn build_nominate_role_invocation(
    role: AccountId,
    holder: AccountId,
    next: AccountId,
) -> PublicInvocation<RoleInstruction> {
    role_invocation(role, holder, RoleInstruction::Nominate { role, next })
}

/// Builds acceptance signed by the nominee. A PDA nominee must accept through its owner program.
pub fn build_accept_role_invocation(
    role: AccountId,
    nominee: AccountId,
) -> PublicInvocation<RoleInstruction> {
    role_invocation(
        role,
        nominee,
        RoleInstruction::Accept {
            role,
            pda_seed: None,
        },
    )
}

fn role_invocation(
    role: AccountId,
    signer: AccountId,
    instruction: RoleInstruction,
) -> PublicInvocation<RoleInstruction> {
    let seat = authority_actor(signer);
    invocation(seat, vec![authority_actor(role)], vec![seat], instruction)
}

pub(super) fn authority_actor(account: AccountId) -> Actor {
    Actor::new(account, curve_core::AUTHORITY_PROGRAM_ACCOUNT_ID)
}
pub(super) fn clock_actor() -> Actor {
    clock_core::clock_actor()
}
