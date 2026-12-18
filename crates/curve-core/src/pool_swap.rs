//! Curve pricing stays in the pure pool crate.
use crate::{
    Error, Message, PoolAccount,
    dispatch::{Pending, Query, TRADE_COMMIT},
    token_custody::{ata_actor, transfer, transfer_from_pda, transfer_to_holding},
};
use lee_core::{
    account::{AccountId, Actor},
    program::{ReceiveInput, Response, SyncMessage},
};
use pool::{ExactInputSwap, ExactOutputSell, ExactOutputSwap, TokenSide};
use sale_policy::events::{SaleEventKindV1, TradeFormV1};

pub fn begin(input: &ReceiveInput, message: Message) -> Result<Response, Error> {
    let state = PoolAccount::decode(&input.pre_state)?;
    state.validate_address(input.receiver)?;
    if state.early_close.is_exercised() {
        return Err(Error::Closed);
    }
    if state.trade_control.is_paused() {
        return Err(Error::Paused);
    }
    let sender = input.from.ok_or(Error::Unauthorized)?;
    let private = matches!(message, Message::PrivateTrade { .. });
    if private {
        // Only the pinned guest pays the vault before this call. A surplus is not proof of payment.
        if crate::PRIVATE_PAYMENT_PROGRAM_ACCOUNT_ID == AccountId::default()
            || sender.program_account_id != crate::PRIVATE_PAYMENT_PROGRAM_ACCOUNT_ID
        {
            return Err(Error::Unauthorized);
        }
    } else if sender.program_account_id != input.receiver.program_account_id
        || matches!(state.buy_policy, crate::BuyPolicy::Allowlist(_))
            && sender.account_id == input.receiver.account_id
    {
        return Err(Error::Unauthorized);
    }
    let (token_in, membership) = match &message {
        Message::SwapExactInput {
            token_in,
            membership,
            ..
        }
        | Message::SwapExactOutput {
            token_in,
            membership,
            ..
        } => (*token_in, membership.as_ref()),
        Message::PrivateTrade {
            token_in,
            payment,
            min_output,
            exact_output,
            output,
            change,
            ..
        } => {
            if *token_in != state.token1_definition_id && *token_in != state.token0_definition_id {
                return Err(Error::InvalidToken);
            }
            if *payment == 0
                || exact_output.is_some_and(|amount| amount < *min_output)
                || *output == AccountId::default()
                || *change == AccountId::default()
                || output == change
            {
                return Err(Error::InvalidMessage);
            }
            if *token_in == state.token1_definition_id && state.buy_policy != crate::BuyPolicy::Open
            {
                return Err(Error::Unauthorized);
            }
            (*token_in, None)
        }
        Message::SellExactOutput { .. } => (state.token0_definition_id, None),
        _ => return Err(Error::InvalidMessage),
    };
    if !private && token_in == state.token1_definition_id {
        state
            .buy_policy
            .admit(sender.account_id.value(), membership)
            .map_err(|_| Error::Unauthorized)?;
    }
    let mut queries = vec![Query::Namespace, Query::Vault0, Query::Vault1];
    if token_in == state.token1_definition_id && state.block_allocation.limit.is_some() {
        queries.push(Query::AllocationBlock);
    }
    queries.push(Query::TradeCommit);
    // The read subtree finishes before this self-call.
    let mut commit = SyncMessage::new(input.receiver, &TRADE_COMMIT);
    let authority = if private {
        AccountId::default()
    } else {
        commit = commit.with_grants(input.grants.get(&ata_actor(sender.account_id)).copied());
        sender.account_id
    };
    Ok(Pending::new(state, message, authority, queries)
        .advance(input.receiver)?
        .send(commit))
}
pub(crate) fn backed(pending: &Pending) -> Result<(), Error> {
    if pending.balances[0] < pending.state.pool.real_reserve0 {
        return Err(Error::Underfunded);
    }
    collateral_backed(pending)
}
pub(crate) fn collateral_backed(pending: &Pending) -> Result<(), Error> {
    let collateral = pending
        .state
        .pool
        .real_reserve1
        .checked_add(pending.state.pool.fees_accrued)
        .and_then(|total| total.checked_add(pending.state.pool.creator_fees_accrued))
        .ok_or(Error::Arithmetic)?;
    if pending.balances[1] < collateral {
        return Err(Error::Underfunded);
    }
    Ok(())
}
pub(crate) fn payout(
    response: Response,
    state: &PoolAccount,
    receiver: Actor,
    definition: lee_core::account::AccountId,
    recipient: lee_core::account::AccountId,
    amount: u128,
) -> Response {
    if recipient == receiver.account_id {
        return response;
    }
    transfer_from_pda(
        response,
        receiver.account_id,
        crate::compute_pool_pda_seed(
            state.namespace,
            state.token0_definition_id,
            state.token1_definition_id,
            state.owner,
        ),
        definition,
        recipient,
        amount,
    )
}
pub(crate) fn finish(mut pending: Pending, input: &ReceiveInput) -> Result<Response, Error> {
    let receiver = input.receiver;
    pending.state.validate_address(receiver)?;
    if pending.state.early_close.is_exercised() {
        return Err(Error::Closed);
    }
    if pending.state.trade_control.is_paused() {
        return Err(Error::Paused);
    }
    let config = pending.config.as_ref().ok_or(Error::InvalidState)?;
    if config.emergency.is_frozen {
        return Err(Error::Frozen);
    }
    if !pending.state.funded {
        return Err(Error::PendingFunding);
    }
    let (token_in, now, form) = match pending.message {
        Message::PrivateTrade {
            token_in,
            exact_output: None,
            now,
            ..
        }
        | Message::SwapExactInput { token_in, now, .. } => (token_in, now, TradeFormV1::ExactInput),
        Message::PrivateTrade {
            token_in,
            exact_output: Some(_),
            now,
            ..
        }
        | Message::SwapExactOutput { token_in, now, .. } => {
            (token_in, now, TradeFormV1::ExactOutput)
        }
        Message::SellExactOutput { now, .. } => (
            pending.state.token0_definition_id,
            now,
            TradeFormV1::ExactOutput,
        ),
        _ => return Err(Error::InvalidMessage),
    };
    let (side, token_out, input_index) = if token_in == pending.state.token0_definition_id {
        (TokenSide::Token0, pending.state.token1_definition_id, 0)
    } else if token_in == pending.state.token1_definition_id {
        (TokenSide::Token1, pending.state.token0_definition_id, 1)
    } else {
        return Err(Error::InvalidToken);
    };
    if pending
        .state
        .allowed_input_token
        .is_some_and(|allowed| allowed != side)
    {
        return Err(Error::Restricted);
    }
    if let Message::PrivateTrade { payment, .. } = pending.message {
        let vault = &mut pending.balances[input_index];
        *vault = vault.checked_sub(payment).ok_or(Error::Underfunded)?;
    }
    backed(&pending)?;
    let bounds = pending
        .state
        .pool
        .trade_bounds()
        .map_err(|_| Error::InvalidPool)?;
    let outcome = match pending.message {
        Message::PrivateTrade {
            payment: amount_in,
            min_output: min_amount_out,
            exact_output: None,
            ..
        }
        | Message::SwapExactInput {
            amount_in,
            min_amount_out,
            ..
        } => pending.state.pool.swap_exact_input(ExactInputSwap {
            token_in: side,
            amount_in,
            min_amount_out,
            pool_fee_bps: 0,
            protocol_fee_bps: config.protocol_fee_bps,
            now,
        }),
        Message::PrivateTrade {
            payment: max_amount_in,
            exact_output: Some(amount_out),
            ..
        }
        | Message::SellExactOutput {
            amount_out,
            max_amount_in,
            ..
        } if side == TokenSide::Token0 => pending.state.pool.sell_exact_output(ExactOutputSell {
            amount_out,
            max_amount_in,
            protocol_fee_bps: config.protocol_fee_bps,
            now,
        }),
        Message::PrivateTrade {
            payment: max_amount_in,
            exact_output: Some(amount_out),
            ..
        }
        | Message::SwapExactOutput {
            amount_out,
            max_amount_in,
            ..
        } => pending.state.pool.swap_exact_output(ExactOutputSwap {
            token_in: side,
            amount_out,
            max_amount_in,
            pool_fee_bps: 0,
            protocol_fee_bps: config.protocol_fee_bps,
            now,
        }),
        _ => return Err(Error::InvalidMessage),
    }
    .map_err(|_| Error::InvalidPool)?;
    let inclusion = if side == TokenSide::Token1 && pending.state.block_allocation.limit.is_some() {
        let block = pending.allocation_block.ok_or(Error::InvalidState)?;
        pending
            .state
            .block_allocation
            .record(block, outcome.amount_out)
            .map_err(|error| match error {
                sale_policy::block_allocation::Error::BlockAllocationExceeded => {
                    Error::BlockAllocationExceeded
                }
                _ => Error::InvalidState,
            })?;
        let start = block.checked_add(1).ok_or(Error::Arithmetic)?;
        let end = start.checked_add(1).ok_or(Error::Arithmetic)?;
        Some(start..end)
    } else {
        None
    };
    let closure = if pending.state.pool.lifecycle == pool::PoolLifecycle::Closed {
        let reason = pending.state.depletion_reason().ok_or(Error::InvalidPool)?;
        pending.state.observe_closure(receiver, reason, bounds)
    } else {
        None
    };
    let mut response = crate::with_time_bounds(
        Response::set_state(borsh::to_vec(&pending.state).unwrap()),
        bounds.at_least,
        bounds.before,
    )?;
    if let Some(inclusion) = inclusion {
        response = response
            .try_block_window(inclusion)
            .map_err(|_| Error::InvalidState)?;
    }
    let creator_fee_bps = crate::CreatorFeeRate::new(pending.state.pool.creator_fee_bps)
        .map_err(|_| Error::InvalidPool)?
        .effective_bps(config.protocol_fee_bps);
    let event = if let Message::PrivateTrade {
        payment,
        output,
        change,
        ..
    } = pending.message
    {
        let refund = payment
            .checked_sub(outcome.amount_in)
            .ok_or(Error::Arithmetic)?;
        let seed = crate::compute_pool_pda_seed(
            pending.state.namespace,
            pending.state.token0_definition_id,
            pending.state.token1_definition_id,
            pending.state.owner,
        );
        for (definition, to, amount) in [
            (token_out, output, outcome.amount_out),
            (token_in, change, refund),
        ] {
            if amount != 0 {
                response = response.send(
                    transfer_to_holding(receiver.account_id, definition, to, amount)
                        .with_pda_seeds([seed]),
                );
            }
        }
        SaleEventKindV1::PrivateTrade {
            form,
            token_in: *token_in.value(),
            token_out: *token_out.value(),
            amount_in: outcome.amount_in,
            pricing_input: outcome.effective_amount_in,
            gross_output: outcome.raw_amount_out,
            amount_out: outcome.amount_out,
            fee_definition: *pending.state.token1_definition_id.value(),
            fee_amount: outcome.protocol_fee,
            fee_bps: config.protocol_fee_bps,
            creator_fee: outcome.creator_fee,
            creator_fee_bps,
            pricing_time: None,
            payment,
            change: refund,
        }
    } else {
        SaleEventKindV1::Trade {
            trader: *pending.authority.value(),
            form,
            token_in: *token_in.value(),
            token_out: *token_out.value(),
            amount_in: outcome.amount_in,
            pricing_input: outcome.effective_amount_in,
            gross_output: outcome.raw_amount_out,
            amount_out: outcome.amount_out,
            fee_definition: *pending.state.token1_definition_id.value(),
            fee_amount: outcome.protocol_fee,
            fee_bps: config.protocol_fee_bps,
            creator_fee: outcome.creator_fee,
            creator_fee_bps,
            pricing_time: None,
        }
    };
    response = response.event(pending.state.event(receiver, event));
    if let Some(event) = closure {
        response = response.event(event);
    }
    if matches!(pending.message, Message::PrivateTrade { .. }) {
        return Ok(response);
    }
    let token_owner = ata_actor(pending.authority);
    if !input.grants.contains(&token_owner) {
        return Err(Error::Unauthorized);
    }
    if outcome.amount_in != 0 && pending.authority != receiver.account_id {
        // The vault read requires the input credit destination.
        response = response.send(
            transfer(
                pending.authority,
                token_in,
                receiver.account_id,
                outcome.amount_in,
            )
            .with_grants([token_owner]),
        );
    }
    Ok(payout(
        response,
        &pending.state,
        receiver,
        token_out,
        pending.authority,
        outcome.amount_out,
    ))
}
