//! Owner lifecycle and permissionless fee collection.
use crate::{
    EndingDecision, Error, Message, PoolAccount,
    dispatch::{Pending, Query},
    pool_swap::payout,
    program_events::transferred_amount,
};
use lee_core::{
    account::{AccountId, Actor},
    program::{ReceiveInput, Response},
};
use sale_policy::{
    EarlyCloseError,
    events::{
        ClosureReasonV1, PayoutPurposeV1, SaleEventKindV1, SettlementEffectV1, SettlementStepV1,
    },
};

pub fn begin(
    input: &ReceiveInput,
    message: Message,
    factory_program_account: AccountId,
) -> Result<Response, Error> {
    let state = PoolAccount::decode(&input.pre_state)?;
    state.validate_address(input.receiver)?;
    if !state.funded {
        return Err(Error::PendingFunding);
    }
    match message {
        Message::CloseEarly => return close_early(input, state, factory_program_account),
        Message::WithdrawReserves { .. } => {
            let owner = crate::authority::owner(input, &state)?;
            Pending::new(
                state,
                message,
                owner,
                vec![Query::Namespace, Query::Vault0, Query::Vault1],
            )
        }
        Message::SetPaused { .. } => {
            let owner = crate::authority::owner(input, &state)?;
            Pending::new(state, message, owner, vec![])
        }
        Message::CollectFees => Pending::new(
            state,
            message,
            input.receiver.account_id,
            vec![Query::Namespace, Query::Vault1],
        ),
        _ => return Err(Error::InvalidMessage),
    }
    .advance(input.receiver)
}

fn close_early(
    input: &ReceiveInput,
    mut state: PoolAccount,
    factory_program_account: AccountId,
) -> Result<Response, Error> {
    if factory_program_account == AccountId::default()
        || state.owner_program.0 != factory_program_account
    {
        return Err(Error::Unauthorized);
    }
    crate::authority::owner(input, &state)?;
    let bounds = state
        .pool
        .close_for_inclusion()
        .map_err(|error| match error {
            pool::CloseError::InvalidPolicy => Error::InvalidPool,
            pool::CloseError::AlreadyClosed => Error::Closed,
        })?;
    state.early_close.exercise().map_err(|error| match error {
        EarlyCloseError::Disabled => Error::EarlyCloseDisabled,
        EarlyCloseError::AlreadyExercised => Error::Closed,
    })?;
    let event = state
        .observe_closure(input.receiver, ClosureReasonV1::Manual, bounds)
        .ok_or(Error::Closed)?;
    Ok(crate::with_time_bounds(
        Response::set_state(borsh::to_vec(&state).unwrap()),
        bounds.at_least,
        bounds.before,
    )?
    .event(event))
}

pub(crate) fn finish(mut pending: Pending, receiver: Actor) -> Result<Response, Error> {
    pending.state.validate_address(receiver)?;
    if let Message::SetPaused { paused } = pending.message {
        let bounds = pending
            .state
            .pool
            .trade_bounds()
            .map_err(|_| Error::Closed)?;
        let changed = pending
            .state
            .trade_control
            .set_paused(paused)
            .map_err(|_| Error::PauseDisabled)?;
        let response = crate::with_time_bounds(
            Response::set_state(borsh::to_vec(&pending.state).unwrap()),
            bounds.at_least,
            bounds.before,
        )?;
        return Ok(if changed {
            response.event(
                pending
                    .state
                    .event(receiver, SaleEventKindV1::PauseChanged { paused }),
            )
        } else {
            response
        });
    }
    let config = pending.config.as_ref().ok_or(Error::InvalidState)?;
    if let Message::WithdrawReserves { now } = pending.message {
        crate::pool_swap::backed(&pending)?;
        let decision = pending
            .state
            .pool
            .ending_decision()
            .map_err(|_| Error::Closed)?;
        let bounds = decision.inclusion_bounds();
        let reason = match decision {
            EndingDecision::ScheduledEnd { timestamp } => {
                ClosureReasonV1::ScheduledEnd { timestamp }
            }
            EndingDecision::Depleted => {
                pending.state.depletion_reason().ok_or(Error::InvalidPool)?
            }
            EndingDecision::Manual => pending
                .state
                .depletion_reason()
                .unwrap_or(ClosureReasonV1::Manual),
        };
        let closure = pending.state.observe_closure(receiver, reason, bounds);
        let now = bounds.at_least.map_or(now, |end| now.max(end));
        let (reserve0, reserve1) = pending
            .state
            .pool
            .withdraw_reserves(now)
            .map_err(|_| Error::Closed)?;
        let fees = pending
            .state
            .pool
            .collect_fees()
            .map_err(|_| Error::Arithmetic)?;
        let mut response = crate::with_time_bounds(
            Response::set_state(borsh::to_vec(&pending.state).unwrap()),
            bounds.at_least,
            bounds.before,
        )?;
        if let Some(event) = closure {
            response = response.event(event);
        }
        response = pay_fees(response, &pending.state, receiver, config.treasury, fees);
        let mut effects = Vec::new();
        for (definition, amount) in [
            (pending.state.token0_definition_id, reserve0),
            (pending.state.token1_definition_id, reserve1),
        ] {
            if amount != 0 {
                effects.push(SettlementEffectV1::Payout {
                    definition: *definition.value(),
                    recipient: *pending.authority.value(),
                    purpose: PayoutPurposeV1::Reserve,
                    liability_discharged: amount,
                    tokens_transferred: transferred_amount(receiver, pending.authority, amount),
                });
            }
        }
        response = response.event(pending.state.event(
            receiver,
            SaleEventKindV1::Settlement {
                step: SettlementStepV1::ReservesWithdrawn,
                route: None,
                effects,
            },
        ));
        let response = payout(
            response,
            &pending.state,
            receiver,
            pending.state.token0_definition_id,
            pending.authority,
            reserve0,
        );
        return Ok(payout(
            response,
            &pending.state,
            receiver,
            pending.state.token1_definition_id,
            pending.authority,
            reserve1,
        ));
    }
    crate::pool_swap::collateral_backed(&pending)?;
    let fees = pending
        .state
        .pool
        .collect_fees()
        .map_err(|_| Error::Arithmetic)?;
    let response = Response::set_state(borsh::to_vec(&pending.state).unwrap());
    Ok(pay_fees(
        response,
        &pending.state,
        receiver,
        config.treasury,
        fees,
    ))
}

fn pay_fees(
    mut response: Response,
    state: &PoolAccount,
    receiver: Actor,
    treasury: AccountId,
    (protocol, creator): (u128, u128),
) -> Response {
    let definition = state.token1_definition_id;
    if let Some(event) = state.fees_event(receiver, treasury, protocol) {
        response = response.event(event);
    }
    response = payout(response, state, receiver, definition, treasury, protocol);
    if creator != 0 {
        let recipient = state.creator_fee_recipient;
        response = response.event(state.event(
            receiver,
            SaleEventKindV1::CreatorFeesCollected {
                definition: *definition.value(),
                recipient: *recipient.value(),
                amount: creator,
            },
        ));
        response = payout(response, state, receiver, definition, recipient, creator);
    }
    response
}
