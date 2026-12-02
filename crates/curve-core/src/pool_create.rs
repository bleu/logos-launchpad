//! Pool creation preserves the bounded AMM and token custody rules.
use crate::{
    AUTHORITY_PROGRAM_ACCOUNT_ID, Error, Message, PoolAccount, TOKEN_PROGRAM_ACCOUNT_ID,
    dispatch::{Pending, Query},
};
use lee_core::{
    account::{AccountId, Actor},
    program::{ReceiveInput, Response, SyncMessage},
};
use lez_compat_core::token;
use pool::{Pool, PoolCreateParams, TokenSide};
use sale_policy::events::{ClosureReasonV1, SaleEventKindV1};
use std::collections::BTreeSet;

pub(crate) fn side(side: Option<u8>) -> Result<Option<TokenSide>, Error> {
    match side {
        None => Ok(None),
        Some(0) => Ok(Some(TokenSide::Token0)),
        Some(1) => Ok(Some(TokenSide::Token1)),
        _ => Err(Error::InvalidPool),
    }
}
pub fn begin(input: &ReceiveInput, message: Message) -> Result<Response, Error> {
    let Message::CreatePool {
        buy_policy,
        pause_policy,
        ending_policy,
        sell_fee_bps,
        per_block_token_limit,
        namespace,
        token0_definition_id,
        token1_definition_id,
        allowed_input_token,
        defer_funding,
        token0_amount,
        token1_amount,
        virtual_reserve0,
        virtual_reserve1,
        close_timestamp,
        close_on_depletion,
        owner,
        owner_program_id,
        owner_program_seed,
        curve_program_id,
        now,
    } = message.clone()
    else {
        return Err(Error::InvalidMessage);
    };
    if !input.pre_state.is_empty() {
        return Err(Error::AlreadyInitialized);
    }
    if curve_program_id != input.receiver.program_account_id {
        return Err(Error::WrongAccount);
    }
    if owner == AccountId::default() || token0_definition_id == token1_definition_id {
        return Err(Error::InvalidPool);
    }
    buy_policy
        .validate_binding(
            namespace.value(),
            crate::compute_pool_pda(
                namespace,
                curve_program_id,
                token0_definition_id,
                token1_definition_id,
                owner,
            )
            .value(),
        )
        .map_err(|_| Error::InvalidPool)?;
    if !defer_funding && close_timestamp.is_some_and(|end| now >= end) {
        return Err(Error::Closed);
    }
    close_timestamp.map(crate::timestamp_millis).transpose()?;
    let pool = Pool::create(PoolCreateParams {
        token0_amount,
        token1_amount,
        virtual_reserve0,
        virtual_reserve1,
        ending_policy,
        sell_fee_bps,
        close_timestamp,
        close_on_depletion: side(close_on_depletion)?,
    })
    .map_err(|_| Error::InvalidPool)?;
    let owner_program = match (owner_program_id, owner_program_seed) {
        (None, None) => None,
        (Some(p), Some(s)) if p != AccountId::default() => Some((p, s)),
        _ => return Err(Error::InvalidPool),
    };
    let sender = input.from.ok_or(Error::Unauthorized)?;
    match owner_program {
        Some((program, seed)) => {
            if AccountId::for_public_pda(&program, &lee_core::program::PdaSeed::new(seed)) != owner
            {
                return Err(Error::Unauthorized);
            }
            if input.receiver.account_id == owner {
                if !input.is_authorized() || sender != Actor::new(owner, program) {
                    return Err(Error::Unauthorized);
                }
                let seed = crate::compute_pool_pda_seed(
                    namespace,
                    token0_definition_id,
                    token1_definition_id,
                    owner,
                );
                return Ok(Response::keep_state().send(
                    lee_core::program::SyncMessage::new(
                        Actor::new(
                            AccountId::for_public_pda(&curve_program_id, &seed),
                            curve_program_id,
                        ),
                        &message,
                    )
                    .with_pda_seeds([seed]),
                ));
            }
            if sender != Actor::new(owner, curve_program_id) {
                return Err(Error::Unauthorized);
            }
        }
        None if sender == Actor::new(owner, input.receiver.program_account_id) => (),
        None => return Err(Error::Unauthorized),
    }
    let state = PoolAccount {
        buy_policy,
        trade_control: crate::TradeControl::new(pause_policy),
        allowed_input_token: side(allowed_input_token)?,
        funded: !defer_funding,
        closure_observed: false,
        namespace,
        token0_definition_id,
        token1_definition_id,
        owner,
        owner_program,
        pool,
        block_allocation: sale_policy::block_allocation::BlockAllocation::new(
            per_block_token_limit,
        )
        .map_err(|_| Error::InvalidPool)?,
    };
    state.validate_address(input.receiver)?;
    let mut queries = vec![Query::Namespace, Query::Definition0, Query::Definition1];
    if owner_program.is_some() && !defer_funding {
        queries.extend([Query::Vault0, Query::Vault1]);
    }
    let role_grant = owner_program
        .is_none()
        .then_some(Actor::new(owner, AUTHORITY_PROGRAM_ACCOUNT_ID));
    let token_grant = (!defer_funding)
        .then(|| funding_actor(&state, owner, input.receiver))
        .flatten();
    Pending::new(state, message, sender.account_id, queries)
        .begin_setup(input, role_grant.into_iter().chain(token_grant))
}

fn funding_actor(state: &PoolAccount, owner: AccountId, receiver: Actor) -> Option<Actor> {
    (state.owner_program.is_none()
        && owner != receiver.account_id
        && (state.pool.real_reserve0 != 0 || state.pool.real_reserve1 != 0))
        .then_some(Actor::new(owner, TOKEN_PROGRAM_ACCOUNT_ID))
}

fn transfer(
    response: Response,
    token_owner: Actor,
    definition: AccountId,
    recipient: AccountId,
    amount: u128,
) -> Response {
    if amount == 0 {
        return response;
    }
    response.send(
        SyncMessage::new(
            token_owner,
            &token::Message::Transfer {
                definition,
                recipient,
                amount,
            },
        )
        .with_grants([token_owner]),
    )
}
pub fn activate(input: &ReceiveInput, message: Message) -> Result<Response, Error> {
    let state = PoolAccount::decode(&input.pre_state)?;
    state.validate_address(input.receiver)?;
    if state.funded {
        return Err(Error::AlreadyInitialized);
    }
    let (authority, mut queries) = crate::authority::owner(input, &state)?;
    queries.extend([Query::Namespace, Query::Vault0, Query::Vault1]);
    let token_grant = funding_actor(&state, authority, input.receiver);
    Pending::new(state, message, authority, queries).begin_setup(input, token_grant)
}
pub(crate) fn finish(
    mut pending: Pending,
    receiver: Actor,
    grants: &BTreeSet<Actor>,
) -> Result<Response, Error> {
    pending.state.validate_address(receiver)?;
    let token_owner = funding_actor(&pending.state, pending.authority, receiver);
    pending
        .state
        .pool
        .close_timestamp
        .map(crate::timestamp_millis)
        .transpose()?;
    if let Message::ActivatePool { now } = pending.message {
        if pending.state.owner_program.is_some()
            && (pending.balances[0] < pending.state.pool.real_reserve0
                || pending.balances[1] < pending.state.pool.real_reserve1)
        {
            return Err(Error::Underfunded);
        }
        pending.state.funded = true;
        let expired = pending.state.pool.close_timestamp.filter(|end| now >= *end);
        if expired.is_some() {
            pending.state.pool.lifecycle = pool::PoolLifecycle::Closed;
        }
        let bounds = crate::TimeBounds {
            at_least: expired,
            before: pending
                .state
                .pool
                .close_timestamp
                .filter(|_| expired.is_none()),
        };
        let closure = expired.and_then(|timestamp| {
            pending.state.observe_closure(
                receiver,
                ClosureReasonV1::ScheduledEnd { timestamp },
                bounds,
            )
        });
        let mut response = crate::with_time_bounds(
            Response::set_state(borsh::to_vec(&pending.state).unwrap()),
            bounds.at_least,
            bounds.before,
        )?;
        response = response.event(pending.state.event(
            receiver,
            SaleEventKindV1::Activated {
                reserve0: pending.state.pool.real_reserve0,
                reserve1: pending.state.pool.real_reserve1,
                collateral_seed: 0,
            },
        ));
        if let Some(event) = closure {
            response = response.event(event);
        }
        if let Some(token_owner) = token_owner {
            if !grants.contains(&token_owner) {
                return Err(Error::Unauthorized);
            }
            response = transfer(
                response,
                token_owner,
                pending.state.token0_definition_id,
                receiver.account_id,
                pending.state.pool.real_reserve0,
            );
            response = transfer(
                response,
                token_owner,
                pending.state.token1_definition_id,
                receiver.account_id,
                pending.state.pool.real_reserve1,
            );
        }
        return Ok(response);
    }
    let Message::CreatePool {
        defer_funding,
        pause_policy,
        ending_policy,
        sell_fee_bps,
        per_block_token_limit,
        close_timestamp,
        close_on_depletion,
        ..
    } = pending.message
    else {
        return Err(Error::InvalidMessage);
    };
    if pending.state.trade_control.policy() != pause_policy
        || pending.state.pool.ending_policy != ending_policy
        || pending.state.pool.sell_fee_bps != sell_fee_bps
        || pending.state.block_allocation.limit != per_block_token_limit
        || pending.state.pool.close_timestamp != close_timestamp
        || pending.state.pool.close_on_depletion != side(close_on_depletion)?
    {
        return Err(Error::InvalidPool);
    }
    if pending.state.owner_program.is_some()
        && !defer_funding
        && (pending.balances[0] < pending.state.pool.real_reserve0
            || pending.balances[1] < pending.state.pool.real_reserve1)
    {
        return Err(Error::Underfunded);
    }
    let before = if defer_funding {
        None
    } else {
        pending.state.pool.close_timestamp
    };
    let mut response = crate::with_time_bounds(
        Response::set_state(borsh::to_vec(&pending.state).unwrap()),
        None,
        before,
    )?;
    response = response.event(pending.state.event(
        receiver,
        SaleEventKindV1::Prepared {
            owner: *pending.state.owner.value(),
            token0_definition: *pending.state.token0_definition_id.value(),
            token1_definition: *pending.state.token1_definition_id.value(),
            reserve0: pending.state.pool.real_reserve0,
            reserve1: pending.state.pool.real_reserve1,
            policies: pending.state.event_policies(),
        },
    ));
    if !defer_funding {
        response = response.event(pending.state.event(
            receiver,
            SaleEventKindV1::Activated {
                reserve0: pending.state.pool.real_reserve0,
                reserve1: pending.state.pool.real_reserve1,
                collateral_seed: 0,
            },
        ));
    }
    let token_owner = token_owner.filter(|_| !defer_funding);
    if token_owner.is_some_and(|owner| !grants.contains(&owner)) {
        return Err(Error::Unauthorized);
    }
    for (definition, amount) in [
        (
            pending.state.token0_definition_id,
            pending.state.pool.real_reserve0,
        ),
        (
            pending.state.token1_definition_id,
            pending.state.pool.real_reserve1,
        ),
    ] {
        response = response.send_sync(
            Actor::new(definition, TOKEN_PROGRAM_ACCOUNT_ID),
            &token::Message::Initialize {
                owner: receiver.account_id,
            },
        );
        if let Some(token_owner) = token_owner {
            response = transfer(
                response,
                token_owner,
                definition,
                receiver.account_id,
                amount,
            );
        }
    }
    if pending.state.owner_program.is_none() {
        let holder = Actor::new(pending.state.owner, AUTHORITY_PROGRAM_ACCOUNT_ID);
        if !grants.contains(&holder) {
            return Err(Error::Unauthorized);
        }
        response = response.send(
            SyncMessage::new(
                Actor::new(
                    crate::compute_pool_owner_role(
                        pending.state.namespace,
                        receiver.account_id,
                        receiver.program_account_id,
                    ),
                    crate::AUTHORITY_PROGRAM_ACCOUNT_ID,
                ),
                &lez_compat_core::authority::Message::BootstrapTransferOnly {
                    authority: pending.state.owner,
                },
            )
            .with_pda_seeds([crate::compute_pool_owner_role_seed(
                pending.state.namespace,
                receiver.account_id,
            )])
            .with_grants([holder]),
        );
    }
    Ok(response)
}
