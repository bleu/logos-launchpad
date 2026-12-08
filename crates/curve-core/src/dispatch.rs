//! Actor reads bind each reply to the requested account and program.
use crate::{
    Config, Error, Message, PoolAccount, compute_config_pda,
    token_custody::{holding_address, holding_balance, token, token_actor},
};
use borsh::{BorshDeserialize, BorshSerialize};
use lee_core::{
    account::{AccountId, Actor},
    program::{ReceiveInput, Response, StateReply, SyncMessage},
};

#[derive(Debug, Clone, BorshSerialize, BorshDeserialize)]
pub(crate) enum Query {
    Namespace,
    Definition0,
    Definition1,
    Vault0,
    Vault1,
    AllocationBlock,
    TradeCommit,
}

pub(crate) const TRADE_COMMIT: [u8; 8] = *b"LZCVSWAP";
#[derive(BorshSerialize, BorshDeserialize)]
pub(crate) struct Pending {
    pub tag: [u8; 8],
    pub state: PoolAccount,
    pub message: Message,
    pub authority: AccountId,
    pub queries: Vec<Query>,
    pub config: Option<Config>,
    pub balances: [u128; 2],
    pub allocation_block: Option<u64>,
}
impl Pending {
    pub fn new(
        state: PoolAccount,
        message: Message,
        authority: AccountId,
        queries: Vec<Query>,
    ) -> Self {
        Self {
            tag: *b"LZCVPEND",
            state,
            message,
            authority,
            queries,
            config: None,
            balances: [0; 2],
            allocation_block: None,
        }
    }
    fn definition(&self, query: &Query) -> AccountId {
        match query {
            Query::Definition1 | Query::Vault1 => self.state.token1_definition_id,
            _ => self.state.token0_definition_id,
        }
    }

    fn expected(&self, query: &Query, receiver: Actor) -> Actor {
        let program = receiver.program_account_id;
        match query {
            Query::TradeCommit => receiver,
            Query::Namespace => {
                Actor::new(compute_config_pda(self.state.namespace, program), program)
            }
            Query::AllocationBlock => clock_core::clock_actor(),
            Query::Definition0 | Query::Definition1 => token_actor(self.definition(query)),
            Query::Vault0 | Query::Vault1 => {
                token_actor(holding_address(receiver.account_id, self.definition(query)))
            }
        }
    }
    pub fn advance(self, receiver: Actor) -> Result<Response, Error> {
        self.state.validate_address(receiver)?;
        let Some(query) = self.queries.first() else {
            return match self.message {
                Message::WithdrawReserves { .. }
                | Message::SetPaused { .. }
                | Message::CollectFees => crate::pool_lifecycle::finish(self, receiver),
                Message::CreatePool { .. } | Message::ActivatePool { .. } => {
                    crate::pool_create::finish(self, receiver)
                }
                _ => Err(Error::InvalidState),
            };
        };
        let saved = Response::set_state(borsh::to_vec(&self).unwrap());
        let call = match query {
            Query::TradeCommit => return Ok(saved),
            Query::Namespace => SyncMessage::new(
                self.expected(query, receiver),
                &Message::ReadNamespace {
                    namespace: self.state.namespace,
                },
            ),
            Query::AllocationBlock => SyncMessage::new(
                clock_core::clock_actor(),
                &clock_core::Message::ReadBlockId { granularity: 1 },
            ),
            _ => SyncMessage::new(self.expected(query, receiver), &token::Message::ReadState),
        };
        Ok(saved.send(call))
    }
}
pub fn resume(input: &ReceiveInput) -> Option<Result<Response, Error>> {
    if !input.pre_state.starts_with(b"LZCVPEND") {
        return None;
    }
    Some((|| {
        let mut pending: Pending =
            borsh::from_slice(&input.pre_state).map_err(|_| Error::InvalidState)?;
        pending.state.validate_address(input.receiver)?;
        let query = pending.queries.first().ok_or(Error::InvalidState)?.clone();
        let expected = pending.expected(&query, input.receiver);
        if input.from != Some(expected) {
            return Err(Error::Unauthorized);
        }
        match query {
            Query::TradeCommit => {
                if input.message != TRADE_COMMIT || pending.queries.len() != 1 {
                    return Err(Error::InvalidMessage);
                }
                return crate::pool_swap::finish(pending, input);
            }
            Query::Namespace => {
                let reply: StateReply =
                    borsh::from_slice(&input.message).map_err(|_| Error::InvalidMessage)?;
                let config = Config::decode(&reply.state)?;
                if config.namespace != pending.state.namespace {
                    return Err(Error::WrongAccount);
                }
                pending.config = Some(config);
            }
            Query::AllocationBlock => {
                let clock_core::Reply::BlockId(block) =
                    borsh::from_slice(&input.message).map_err(|_| Error::InvalidMessage)?
                else {
                    return Err(Error::InvalidMessage);
                };
                pending.allocation_block = Some(block);
            }
            Query::Definition0 | Query::Definition1 => {
                let reply: StateReply =
                    borsh::from_slice(&input.message).map_err(|_| Error::InvalidToken)?;
                if !matches!(
                    borsh::from_slice(&reply.state),
                    Ok(token::TokenState::Definition(_))
                ) {
                    return Err(Error::InvalidToken);
                }
            }
            Query::Vault0 | Query::Vault1 => {
                let reply: StateReply =
                    borsh::from_slice(&input.message).map_err(|_| Error::InvalidToken)?;
                let side = usize::from(matches!(query, Query::Vault1));
                pending.balances[side] = holding_balance(&reply.state, pending.definition(&query))
                    .ok_or(Error::InvalidToken)?;
            }
        }
        pending.queries.remove(0);
        pending.advance(input.receiver)
    })())
}
