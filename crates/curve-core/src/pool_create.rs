//! Factory preparation and activation of curve pools.
use crate::{
    EndingPolicy, Error, Message, PoolAccount,
    dispatch::{Pending, Query},
    token_custody::create_holding,
};
use lee_core::{
    account::{AccountId, Actor},
    program::{PdaSeed, ReceiveInput, Response, SyncMessage},
};
use pool::{Pool, PoolCreateParams, TokenSide};
use sale_policy::events::{ClosureReasonV1, SaleEventKindV1};

pub(crate) fn side(side: Option<u8>) -> Result<Option<TokenSide>, Error> {
    match side {
        None => Ok(None),
        Some(0) => Ok(Some(TokenSide::Token0)),
        Some(1) => Ok(Some(TokenSide::Token1)),
        _ => Err(Error::InvalidPool),
    }
}

pub fn begin(
    input: &ReceiveInput,
    message: Message,
    factory_program_account: AccountId,
) -> Result<Response, Error> {
    let Message::CreatePool {
        ref buy_policy,
        pause_policy,
        early_close_policy,
        ending_policy,
        creator_fee_bps,
        creator_fee_recipient,
        per_block_token_limit,
        namespace,
        token0_definition_id,
        token1_definition_id,
        allowed_input_token,
        token0_amount,
        token1_amount,
        virtual_reserve0,
        virtual_reserve1,
        close_timestamp,
        close_on_depletion,
        factory_seed,
    } = message
    else {
        return Err(Error::InvalidMessage);
    };
    if !input.pre_state.is_empty() {
        return Err(Error::AlreadyInitialized);
    }
    if factory_program_account == AccountId::default() {
        return Err(Error::Unauthorized);
    }
    let curve = input.receiver.program_account_id;
    let owner = AccountId::for_public_pda(&factory_program_account, &PdaSeed::new(factory_seed));
    let relay = Actor::new(owner, curve);
    if input.receiver == relay {
        if input.from != Some(Actor::new(owner, factory_program_account)) || !input.is_authorized()
        {
            return Err(Error::Unauthorized);
        }
        let pool_seed = crate::compute_pool_pda_seed(
            namespace,
            token0_definition_id,
            token1_definition_id,
            owner,
        );
        let pool = Actor::new(AccountId::for_public_pda(&curve, &pool_seed), curve);
        return Ok(Response::keep_state()
            .send(SyncMessage::new(pool, &message).with_pda_seeds([pool_seed])));
    }
    if input.from != Some(relay) {
        return Err(Error::Unauthorized);
    }
    if token0_definition_id == token1_definition_id || ending_policy == EndingPolicy::Manual {
        return Err(Error::InvalidPool);
    }
    close_timestamp.map(crate::timestamp_millis).transpose()?;
    let pool = Pool::create(PoolCreateParams {
        token0_amount,
        token1_amount,
        virtual_reserve0,
        virtual_reserve1,
        ending_policy,
        creator_fee_bps,
        close_timestamp,
        close_on_depletion: side(close_on_depletion)?,
    })
    .map_err(|_| Error::InvalidPool)?;
    let state = PoolAccount {
        buy_policy: buy_policy.clone(),
        trade_control: crate::TradeControl::new(pause_policy),
        early_close: crate::EarlyCloseControl::new(early_close_policy),
        allowed_input_token: side(allowed_input_token)?,
        funded: false,
        closure_observed: false,
        namespace,
        token0_definition_id,
        token1_definition_id,
        owner,
        owner_program: (factory_program_account, factory_seed),
        creator_fee_recipient,
        pool,
        block_allocation: sale_policy::block_allocation::BlockAllocation::new(
            per_block_token_limit,
        )
        .map_err(|_| Error::InvalidPool)?,
    };
    Pending::new(
        state,
        message,
        owner,
        vec![Query::Namespace, Query::Definition0, Query::Definition1],
    )
    .advance(input.receiver)
}

pub fn activate(input: &ReceiveInput, message: Message) -> Result<Response, Error> {
    let state = PoolAccount::decode(&input.pre_state)?;
    state.validate_address(input.receiver)?;
    if state.funded {
        return Err(Error::AlreadyInitialized);
    }
    let owner = crate::authority::owner(input, &state)?;
    Pending::new(
        state,
        message,
        owner,
        vec![Query::Namespace, Query::Vault0, Query::Vault1],
    )
    .advance(input.receiver)
}

pub(crate) fn finish(mut pending: Pending, receiver: Actor) -> Result<Response, Error> {
    if let Message::ActivatePool { now } = pending.message {
        crate::pool_swap::backed(&pending)?;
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
        return Ok(response);
    }
    let Message::CreatePool {
        pause_policy,
        early_close_policy,
        ending_policy,
        creator_fee_bps,
        creator_fee_recipient,
        per_block_token_limit,
        close_timestamp,
        close_on_depletion,
        ..
    } = pending.message
    else {
        return Err(Error::InvalidMessage);
    };
    if pending.state.trade_control.policy() != pause_policy
        || pending.state.early_close != crate::EarlyCloseControl::new(early_close_policy)
        || pending.state.pool.ending_policy != ending_policy
        || pending.state.pool.creator_fee_bps != creator_fee_bps
        || pending.state.creator_fee_recipient != creator_fee_recipient
        || pending.state.block_allocation.limit != per_block_token_limit
        || pending.state.pool.close_timestamp != close_timestamp
        || pending.state.pool.close_on_depletion != side(close_on_depletion)?
    {
        return Err(Error::InvalidPool);
    }
    let mut response =
        Response::set_state(borsh::to_vec(&pending.state).unwrap()).event(pending.state.event(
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
    for definition in [
        pending.state.token0_definition_id,
        pending.state.token1_definition_id,
    ] {
        response = response.send(create_holding(receiver.account_id, definition));
    }
    Ok(response)
}
