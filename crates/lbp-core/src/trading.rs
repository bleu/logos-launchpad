use crate::QuoteRequest;
use crate::quote::quote_trade;
use crate::{Error, Message, PoolAccount, PoolMode, compute_pool_pda_seed};
use borsh::{BorshDeserialize, BorshSerialize};
use curve_core::Config;
use curve_core::events::{SaleEventKindV1, SettlementStepV1, TradeFormV1};
use curve_core::token_custody::{
    ata_actor, holding_address, holding_balance, token, token_actor, transfer, transfer_from_pda,
    transfer_to_holding,
};
use lee_core::{
    account::{AccountId, Actor},
    program::{ReceiveInput, Response, StateReply, SyncMessage},
};

#[cfg(not(test))]
use curve_core::PRIVATE_PAYMENT_PROGRAM_ACCOUNT_ID;
#[cfg(test)]
const PRIVATE_PAYMENT_PROGRAM_ACCOUNT_ID: AccountId = AccountId::new([189; 32]);

const TRADE_COMMIT: [u8; 8] = *b"LZLBPSWP";
const TRADE_READY: u8 = 6;

#[derive(BorshSerialize, BorshDeserialize)]
struct Pending {
    tag: [u8; 8],
    state: PoolAccount,
    message: Message,
    buyer: AccountId,
    step: u8,
    // One reply per weighted trade, in Unix seconds. Never persisted in the final pool state.
    pricing_time: Option<u64>,
    allocation_block: Option<u64>,
    config: Option<Config>,
    balances: [u128; 3],
}
impl Pending {
    fn holding(&self, receiver: Actor) -> (AccountId, AccountId) {
        match self.step {
            1 => (receiver.account_id, self.state.collateral_definition_id),
            2 => (receiver.account_id, self.state.token_definition_id),
            _ => (
                self.buyer,
                if is_sell(&self.state, &self.message) {
                    self.state.token_definition_id
                } else {
                    self.state.collateral_definition_id
                },
            ),
        }
    }
    fn expected(&self, receiver: Actor) -> Actor {
        if self.step == 4 {
            return crate::pricing_clock::actor();
        }
        if self.step == 0 {
            return Actor::new(
                curve_core::compute_config_pda(
                    self.state.namespace,
                    self.state.namespace_program_id,
                ),
                self.state.namespace_program_id,
            );
        }
        let (owner, definition) = self.holding(receiver);
        token_actor(holding_address(owner, definition))
    }
    fn advance(mut self, receiver: Actor) -> Result<Response, Error> {
        if self.step == 3
            && let Message::PrivateTrade { payment, .. } = self.message
        {
            // Restore pre-payment vault balances before checking reserves and fees.
            let vault = usize::from(is_sell(&self.state, &self.message));
            self.balances[vault] = self.balances[vault]
                .checked_sub(payment)
                .ok_or(Error::Underfunded)?;
            self.balances[2] = payment;
            self.step = 4;
        }
        if self.step == 4
            && self.pricing_time.is_none()
            && matches!(self.state.mode, PoolMode::Weighted { .. })
        {
            return Ok(
                Response::set_state(borsh::to_vec(&self).unwrap()).send_sync(
                    crate::pricing_clock::actor(),
                    &crate::pricing_clock::request(),
                ),
            );
        }
        if self.step == 4
            && self.state.block_allocation.limit.is_some()
            && !is_sell(&self.state, &self.message)
            && !matches!(self.message, Message::CollectFees)
            && self.allocation_block.is_none()
        {
            let mut pending = self;
            pending.step = 5;
            return Ok(
                Response::set_state(borsh::to_vec(&pending).unwrap()).send_sync(
                    crate::pricing_clock::actor(),
                    &clock_core::Message::ReadBlockId { granularity: 1 },
                ),
            );
        }
        if self.step == 4 {
            return Ok(self.ready());
        }
        if (self.step == 2 && matches!(self.message, Message::CollectFees))
            || (self.step == 3
                && matches!(
                    self.message,
                    Message::SettleFixedPrice { .. }
                        | Message::SettleWeighted { .. }
                        | Message::Settle { .. }
                ))
        {
            return self.finish(receiver, None);
        }
        let expected = self.expected(receiver);
        let response = Response::set_state(borsh::to_vec(&self).unwrap());
        Ok(if self.step == 0 {
            response.send_sync(
                expected,
                &curve_core::Message::ReadNamespace {
                    namespace: self.state.namespace,
                },
            )
        } else {
            response.send_sync(expected, &token::Message::ReadState)
        })
    }
    fn ready(mut self) -> Response {
        self.step = TRADE_READY;
        Response::set_state(borsh::to_vec(&self).unwrap())
    }

    fn finish(mut self, receiver: Actor, token_grant: Option<Actor>) -> Result<Response, Error> {
        self.state.validate_policies()?;
        let config = self.config.as_ref().ok_or(Error::InvalidState)?;
        let liabilities = self.state.collateral_liability()?;
        if self.balances[0] < liabilities {
            return Err(Error::Underfunded);
        }
        if !self.state.settlement_progress.is_complete()
            && let PoolMode::Weighted {
                collateral_seed,
                pricing_collateral,
                ..
            } = self.state.mode
            && (pricing_collateral != self.state.recorded_collateral
                || pricing_collateral < collateral_seed)
        {
            return Err(Error::InvalidState);
        }
        if matches!(self.message, Message::CollectFees) {
            let fees = std::mem::take(&mut self.state.accrued_fees);
            let creator_fees = std::mem::take(&mut self.state.accrued_creator_fees);
            return Ok(fee_payouts(
                self.state.response(),
                &self.state,
                receiver,
                config.treasury,
                fees,
                creator_fees,
            ));
        }
        if let Message::SettleFixedPrice { creator, .. } = self.message {
            if self.state.mode != PoolMode::FixedPrice {
                return Err(Error::InvalidMessage);
            }
            let expiry = self.state.close_time_bound()?;
            return settlement_payout(
                self.state,
                receiver,
                creator,
                config.treasury,
                self.balances,
                expiry,
            );
        }
        if let Message::SettleWeighted { creator } = self.message {
            crate::weighted_lifecycle::end(&self.state)?;
            let expiry = self.state.close_time_bound()?;
            return settlement_payout(
                self.state,
                receiver,
                creator,
                config.treasury,
                self.balances,
                expiry,
            );
        }
        if let Message::Settle { creator } = self.message {
            let expiry = self.state.close_time_bound()?;
            return crate::lbp_settlement::apply(
                self.state,
                receiver,
                creator,
                config.treasury,
                self.balances,
                expiry,
            );
        }
        if self.state.early_close.is_exercised() {
            return Err(Error::Closed);
        }
        if config.emergency.is_frozen {
            return Err(Error::Frozen);
        }
        if self.state.trade_control.is_paused() {
            return Err(Error::Paused);
        }
        validate_trade_window(&self.state, &self.message)?;
        let sell = is_sell(&self.state, &self.message);
        let request = quote_request(&self.message, sell)?;
        let pricing_time = match self.message {
            Message::BuyExactInput { now, .. }
            | Message::BuyExactOutput { now, .. }
            | Message::SellExactInput { now, .. }
            | Message::SellExactOutput { now, .. } => now,
            Message::PrivateTrade { now, .. } if self.state.mode == PoolMode::FixedPrice => now,
            _ => self.pricing_time.ok_or(Error::InvalidState)?,
        };
        let quote = quote_trade(&self.state, request, config.protocol_fee_bps, pricing_time)?;
        let amount_in = quote.amount_in;
        let amount_out = quote.amount_out;
        if self.balances[2] < amount_in {
            return Err(Error::Underfunded);
        }
        if (sell || matches!(self.state.mode, PoolMode::Weighted { .. }))
            && self.balances[1] < self.state.remaining_inventory
        {
            return Err(Error::Underfunded);
        }
        if !sell && self.balances[1] < amount_out {
            return Err(Error::Underfunded);
        }
        let next = crate::quote::accounting(&self.state, &quote, sell)?;
        let vault = if sell {
            self.balances[1]
                .checked_add(amount_in)
                .ok_or(Error::Arithmetic)?;
            self.balances[0]
                .checked_sub(amount_out)
                .ok_or(Error::Underfunded)?
        } else {
            self.balances[0]
                .checked_add(amount_in)
                .ok_or(Error::Arithmetic)?
        };
        if vault < next.liability {
            return Err(Error::Underfunded);
        }
        let weights = if matches!(self.state.mode, PoolMode::Weighted { .. }) {
            Some(crate::weighted_lifecycle::weights_at(
                &self.state,
                pricing_time,
            )?)
        } else {
            None
        };
        let bounds = self.state.trade_bounds()?;
        if !sell && self.state.block_allocation.limit.is_some() {
            self.state.block_allocation.record(
                self.allocation_block.ok_or(Error::InvalidState)?,
                amount_out,
            )?;
        }
        // Save trade records only after all math, coverage and fit checks pass.
        self.state.recorded_collateral = next.recorded;
        self.state.accrued_fees = next.fees;
        self.state.accrued_creator_fees = next.creator_fees;
        self.state.remaining_inventory = next.inventory;
        if let PoolMode::Weighted {
            pricing_collateral, ..
        } = &mut self.state.mode
        {
            *pricing_collateral = next.recorded;
        }
        // Record an observer checkpoint when the trusted timestamp changes.
        let checkpoint_event = if let (
            PoolMode::Weighted {
                checkpoint_time, ..
            },
            Some(pt),
        ) = (self.state.mode, self.pricing_time)
        {
            if pt != checkpoint_time {
                crate::weighted_lifecycle::record_checkpoint(
                    &mut self.state,
                    pt,
                    weights.ok_or(Error::InvalidState)?.1,
                )
            } else {
                None
            }
        } else {
            None
        };
        let closure_event = if matches!(
            self.state.ending_policy,
            crate::EndingPolicy::Depletion | crate::EndingPolicy::Either
        ) && self.state.remaining_inventory == 0
        {
            self.state.observe_closure(receiver)?
        } else {
            None
        };
        let response =
            curve_core::with_time_bounds(self.state.response(), bounds.at_least, bounds.before)
                .map_err(|_| match self.state.mode {
                    PoolMode::FixedPrice => Error::InvalidTerms,
                    PoolMode::Weighted { .. } => Error::Arithmetic,
                })?;
        let response = if let Some(block) = self.allocation_block {
            let inclusion = block.checked_add(1).ok_or(Error::Arithmetic)?;
            let next = inclusion.checked_add(1).ok_or(Error::Arithmetic)?;
            response
                .try_block_window(inclusion..next)
                .map_err(|_| Error::InvalidState)?
        } else {
            response
        };
        let response = if let Some(event) = checkpoint_event {
            response.event(event)
        } else {
            response
        };
        let (token_in, token_out) = if sell {
            (
                self.state.token_definition_id,
                self.state.collateral_definition_id,
            )
        } else {
            (
                self.state.collateral_definition_id,
                self.state.token_definition_id,
            )
        };
        let form = match request {
            QuoteRequest::BuyExactOutput { .. } | QuoteRequest::SellExactOutput { .. } => {
                TradeFormV1::ExactOutput
            }
            _ => TradeFormV1::ExactInput,
        };
        let pricing_input = if sell {
            amount_in
        } else {
            quote.net_collateral
        };
        let gross_output = if sell {
            quote.gross_collateral
        } else {
            amount_out
        };
        let mut response = response;
        let event = if let Message::PrivateTrade {
            payment,
            output,
            change,
            ..
        } = self.message
        {
            let refund = payment.checked_sub(amount_in).ok_or(Error::Arithmetic)?;
            let seed = compute_pool_pda_seed(
                self.state.namespace,
                self.state.token_definition_id,
                self.state.collateral_definition_id,
                self.state.factory_owner,
            );
            for (definition, to, amount) in
                [(token_out, output, amount_out), (token_in, change, refund)]
            {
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
                amount_in,
                pricing_input,
                gross_output,
                amount_out,
                fee_definition: *self.state.collateral_definition_id.value(),
                fee_amount: quote.protocol_fee,
                fee_bps: config.protocol_fee_bps,
                creator_fee: quote.creator_fee,
                creator_fee_bps: quote.creator_fee_bps,
                pricing_time: self.pricing_time,
                payment,
                change: refund,
            }
        } else {
            let token_owner = ata_actor(self.buyer);
            if token_grant != Some(token_owner) {
                return Err(Error::Unauthorized);
            }
            response = response.send(
                transfer(self.buyer, token_in, receiver.account_id, amount_in)
                    .with_grants(token_grant),
            );
            response = payout(
                response,
                &self.state,
                receiver,
                token_out,
                self.buyer,
                amount_out,
            );
            SaleEventKindV1::Trade {
                trader: *self.buyer.value(),
                form,
                token_in: *token_in.value(),
                token_out: *token_out.value(),
                amount_in,
                pricing_input,
                gross_output,
                amount_out,
                fee_definition: *self.state.collateral_definition_id.value(),
                fee_amount: quote.protocol_fee,
                fee_bps: config.protocol_fee_bps,
                creator_fee: quote.creator_fee,
                creator_fee_bps: quote.creator_fee_bps,
                pricing_time: self.pricing_time,
            }
        };
        response = response.event(self.state.event(receiver, event));
        if let Some(event) = closure_event {
            response = response.event(event);
        }
        Ok(response)
    }
}

fn is_sell(state: &PoolAccount, message: &Message) -> bool {
    if let Message::PrivateTrade { token_in, .. } = message {
        return *token_in == state.token_definition_id;
    }
    matches!(
        message,
        Message::SellExactInput { .. }
            | Message::SellWeightedExactInput { .. }
            | Message::SellExactOutput { .. }
            | Message::SellWeightedExactOutput { .. }
    )
}

fn quote_request(message: &Message, sell: bool) -> Result<QuoteRequest, Error> {
    match *message {
        Message::PrivateTrade {
            payment,
            min_output,
            exact_output,
            ..
        } => Ok(match (sell, exact_output) {
            (false, None) => QuoteRequest::BuyExactInput {
                collateral_in: payment,
                min_tokens_out: min_output,
            },
            (false, Some(tokens_out)) => QuoteRequest::BuyExactOutput {
                tokens_out,
                max_collateral_in: payment,
            },
            (true, None) => QuoteRequest::SellExactInput {
                tokens_in: payment,
                min_collateral_out: min_output,
            },
            (true, Some(collateral_out)) => QuoteRequest::SellExactOutput {
                collateral_out,
                max_tokens_in: payment,
            },
        }),
        Message::BuyExactInput {
            amount_in,
            min_amount_out,
            ..
        }
        | Message::BuyWeightedExactInput {
            amount_in,
            min_amount_out,
            ..
        } => Ok(QuoteRequest::BuyExactInput {
            collateral_in: amount_in,
            min_tokens_out: min_amount_out,
        }),
        Message::BuyExactOutput {
            amount_out,
            max_amount_in,
            ..
        }
        | Message::BuyWeightedExactOutput {
            amount_out,
            max_amount_in,
            ..
        } => Ok(QuoteRequest::BuyExactOutput {
            tokens_out: amount_out,
            max_collateral_in: max_amount_in,
        }),
        Message::SellExactInput {
            amount_in,
            min_amount_out,
            ..
        }
        | Message::SellWeightedExactInput {
            amount_in,
            min_amount_out,
        } => Ok(QuoteRequest::SellExactInput {
            tokens_in: amount_in,
            min_collateral_out: min_amount_out,
        }),
        Message::SellExactOutput {
            amount_out,
            max_amount_in,
            ..
        }
        | Message::SellWeightedExactOutput {
            amount_out,
            max_amount_in,
        } => Ok(QuoteRequest::SellExactOutput {
            collateral_out: amount_out,
            max_tokens_in: max_amount_in,
        }),
        _ => Err(Error::InvalidMessage),
    }
}

// ---------------------------------------------------------------------------
// Public entry points
// ---------------------------------------------------------------------------

pub(super) fn execute(
    input: &ReceiveInput,
    pool: AccountId,
    instruction: &Message,
) -> Result<Response, Error> {
    if !input.is_authorized()
        || !matches!(
            *instruction,
            Message::BuyExactInput { .. }
                | Message::BuyExactOutput { .. }
                | Message::BuyWeightedExactInput { .. }
                | Message::BuyWeightedExactOutput { .. }
                | Message::SellExactInput { .. }
                | Message::SellWeightedExactInput { .. }
                | Message::SellExactOutput { .. }
                | Message::SellWeightedExactOutput { .. }
        )
    {
        return Err(Error::Unauthorized);
    }
    let token_owner = ata_actor(input.receiver.account_id);
    Ok(Response::keep_state().send(
        SyncMessage::new(
            Actor::new(pool, input.receiver.program_account_id),
            instruction,
        )
        .with_grants(input.grants.get(&token_owner).copied()),
    ))
}

pub(super) fn begin(input: &ReceiveInput, message: Message) -> Result<Response, Error> {
    let state = PoolAccount::decode(&input.pre_state)?;
    state.validate_address(input.receiver)?;
    if !state.funded {
        return Err(Error::PendingFunding);
    }
    let trade = !matches!(
        message,
        Message::CollectFees
            | Message::SettleFixedPrice { .. }
            | Message::SettleWeighted { .. }
            | Message::Settle { .. }
    );
    if trade {
        if state.early_close.is_exercised() {
            return Err(Error::Closed);
        }
        if state.trade_control.is_paused() {
            return Err(Error::Paused);
        }
        validate_trade_window(&state, &message)?;
    }
    let buyer = if let Message::Settle { creator } = message {
        if input.from != Some(Actor::new(state.factory_owner, state.factory_program_id)) {
            return Err(Error::Unauthorized);
        }
        crate::lbp_settlement::validate_creator(creator)?;
        state
            .settlement_progress
            .ensure_available()
            .map_err(|_| Error::InvalidState)?;
        creator
    } else if let Message::SettleFixedPrice { creator, .. } = message {
        if state.mode != PoolMode::FixedPrice {
            return Err(Error::InvalidMessage);
        }
        if input.from != Some(Actor::new(state.factory_owner, state.factory_program_id))
            || creator == AccountId::default()
        {
            return Err(Error::Unauthorized);
        }
        if state.settlement_progress.is_complete() {
            return Ok(state.response());
        }
        creator
    } else if let Message::SettleWeighted { creator } = message {
        crate::weighted_lifecycle::authorize(&state, input)?;
        if creator == AccountId::default() {
            return Err(Error::Unauthorized);
        }
        if state.settlement_progress.is_complete() {
            return curve_core::with_time_bounds(state.response(), state.close_time_bound()?, None)
                .map_err(|_| Error::InvalidTerms);
        }
        creator
    } else if let Message::PrivateTrade {
        token_in,
        payment,
        min_output,
        exact_output,
        output,
        change,
        ..
    } = message
    {
        let sender = input.from.ok_or(Error::Unauthorized)?;
        if PRIVATE_PAYMENT_PROGRAM_ACCOUNT_ID == AccountId::default()
            || sender.program_account_id != PRIVATE_PAYMENT_PROGRAM_ACCOUNT_ID
            || (token_in == state.collateral_definition_id
                && state.buy_policy != crate::BuyPolicy::Open)
        {
            return Err(Error::Unauthorized);
        }
        if token_in != state.collateral_definition_id && token_in != state.token_definition_id {
            return Err(Error::InvalidDefinition);
        }
        if payment == 0
            || exact_output.is_some_and(|amount| amount < min_output)
            || output == AccountId::default()
            || change == AccountId::default()
            || output == change
        {
            return Err(Error::InvalidMessage);
        }
        AccountId::default()
    } else if matches!(message, Message::CollectFees) {
        AccountId::default()
    } else {
        let sender = input.from.ok_or(Error::Unauthorized)?;
        if sender.program_account_id != input.receiver.program_account_id
            || sender.account_id == input.receiver.account_id
        {
            return Err(Error::Unauthorized);
        }
        match &message {
            Message::BuyExactInput { membership, .. }
            | Message::BuyExactOutput { membership, .. }
            | Message::BuyWeightedExactInput { membership, .. }
            | Message::BuyWeightedExactOutput { membership, .. } => state
                .buy_policy
                .admit(sender.account_id.value(), membership.as_ref())
                .map_err(|_| Error::Unauthorized)?,
            _ => {}
        }
        sender.account_id
    };
    let private = matches!(message, Message::PrivateTrade { .. });
    let mut response = Pending {
        tag: *b"LZLBPEND",
        state,
        message,
        buyer,
        step: 0,
        pricing_time: None,
        allocation_block: None,
        config: None,
        balances: [0; 3],
    }
    .advance(input.receiver)?;
    if trade {
        // The read subtree finishes before this self-call.
        let mut commit = SyncMessage::new(input.receiver, &TRADE_COMMIT);
        if !private {
            commit = commit.with_grants(input.grants.get(&ata_actor(buyer)).copied());
        }
        response = response.send(commit);
    }
    Ok(response)
}
pub(super) fn resume(input: &ReceiveInput) -> Option<Result<Response, Error>> {
    if !input.pre_state.starts_with(b"LZLBPEND") {
        return None;
    }
    Some((|| {
        let mut pending: Pending =
            borsh::from_slice(&input.pre_state).map_err(|_| Error::InvalidState)?;
        pending.state.validate_address(input.receiver)?;
        if pending.step == 4 {
            pending.pricing_time = Some(crate::pricing_clock::read(input)?);
            return pending.advance(input.receiver);
        }
        if pending.step == 5 {
            if input.from != Some(crate::pricing_clock::actor()) {
                return Err(Error::Unauthorized);
            }
            let clock_core::Reply::BlockId(block) =
                borsh::from_slice(&input.message).map_err(|_| Error::InvalidMessage)?
            else {
                return Err(Error::InvalidMessage);
            };
            pending.allocation_block = Some(block);
            return Ok(pending.ready());
        }
        if pending.step == TRADE_READY {
            if input.from != Some(input.receiver) {
                return Err(Error::Unauthorized);
            }
            if input.message != TRADE_COMMIT {
                return Err(Error::InvalidMessage);
            }
            let token_owner = ata_actor(pending.buyer);
            return pending.finish(input.receiver, input.grants.get(&token_owner).copied());
        }
        if pending.step > 3 {
            return Err(Error::InvalidState);
        }
        let expected = pending.expected(input.receiver);
        if input.from != Some(expected) {
            return Err(Error::Unauthorized);
        }
        let reply: StateReply =
            borsh::from_slice(&input.message).map_err(|_| Error::InvalidMessage)?;
        if pending.step == 0 {
            let config = Config::decode(&reply.state).map_err(|_| Error::InvalidState)?;
            if config.namespace != pending.state.namespace {
                return Err(Error::WrongAccount);
            }
            if config.treasury == AccountId::default() {
                return Err(Error::InvalidState);
            }
            pending.config = Some(config);
        } else {
            let (_, definition) = pending.holding(input.receiver);
            let balance =
                holding_balance(&reply.state, definition).ok_or(Error::InvalidDefinition)?;
            pending.balances[usize::from(pending.step - 1)] = balance;
        }
        pending.step += 1;
        pending.advance(input.receiver)
    })())
}

// ---------------------------------------------------------------------------
// Helpers
// ---------------------------------------------------------------------------

fn fee_payouts(
    mut response: Response,
    state: &PoolAccount,
    receiver: Actor,
    treasury: AccountId,
    fees: u128,
    creator_fees: u128,
) -> Response {
    let definition = state.collateral_definition_id;
    if let Some(event) = state.fee_event(receiver, treasury, fees) {
        response = payout(
            response.event(event),
            state,
            receiver,
            definition,
            treasury,
            fees,
        );
    }
    if creator_fees != 0 {
        let recipient = state.creator_fee_recipient;
        let event = state.event(
            receiver,
            SaleEventKindV1::CreatorFeesCollected {
                definition: *definition.value(),
                recipient: *recipient.value(),
                amount: creator_fees,
            },
        );
        response = payout(
            response.event(event),
            state,
            receiver,
            definition,
            recipient,
            creator_fees,
        );
    }
    response
}

fn payout(
    response: Response,
    state: &PoolAccount,
    receiver: Actor,
    definition: AccountId,
    recipient: AccountId,
    amount: u128,
) -> Response {
    if amount == 0 || recipient == receiver.account_id {
        return response;
    }
    transfer_from_pda(
        response,
        receiver.account_id,
        compute_pool_pda_seed(
            state.namespace,
            state.token_definition_id,
            state.collateral_definition_id,
            state.factory_owner,
        ),
        definition,
        recipient,
        amount,
    )
}

/// Validate admission bounds. Weighted pricing time arrives later in a clock reply.
fn validate_trade_window(state: &PoolAccount, message: &Message) -> Result<(), Error> {
    if is_sell(state, message) && state.trade_mode != crate::TradeMode::BuyAndSell {
        return Err(Error::TradeDirectionUnsupported);
    }
    match (state.mode, message) {
        (
            PoolMode::FixedPrice,
            Message::BuyExactInput { now, .. }
            | Message::BuyExactOutput { now, .. }
            | Message::SellExactInput { now, .. }
            | Message::SellExactOutput { now, .. }
            | Message::PrivateTrade { now, .. },
        ) => {
            if *now < state.start_timestamp || state.end_timestamp.is_some_and(|end| *now >= end) {
                return Err(Error::Closed);
            }
            let _ = curve_core::with_time_bounds(
                Response::keep_state(),
                Some(state.start_timestamp),
                state.end_timestamp,
            )
            .map_err(|_| Error::InvalidTerms)?;
            Ok(())
        }
        (
            PoolMode::Weighted { .. },
            Message::BuyWeightedExactInput { .. }
            | Message::BuyWeightedExactOutput { .. }
            | Message::SellWeightedExactInput { .. }
            | Message::SellWeightedExactOutput { .. }
            | Message::PrivateTrade { .. },
        ) => {
            let _ = curve_core::with_time_bounds(
                Response::keep_state(),
                Some(state.start_timestamp),
                state.end_timestamp,
            )
            .map_err(|_| Error::Arithmetic)?;
            Ok(())
        }
        _ => Err(Error::InvalidMessage),
    }
}

/// Shared token effects only. Each mechanism supplies its own closing bound.
fn settlement_payout(
    mut state: PoolAccount,
    receiver: Actor,
    creator: AccountId,
    treasury: AccountId,
    balances: [u128; 3],
    expiry: Option<u64>,
) -> Result<Response, Error> {
    let plan = crate::lbp_settlement::plan(&state)?;
    if balances[1] < plan.eligible.launch_tokens {
        return Err(Error::Underfunded);
    }
    let closure_event = state.observe_closure(receiver)?;
    state.settlement_progress = plan.progress;
    state.accrued_fees = 0;
    state.accrued_creator_fees = 0;
    state.recorded_collateral = 0;
    let response = curve_core::with_time_bounds(state.response(), expiry, None)
        .map_err(|_| Error::InvalidTerms)?;
    let response = if let Some(event) = closure_event {
        response.event(event)
    } else {
        response
    };
    Ok(
        custody_effects(response, &state, receiver, creator, treasury, &plan).event(state.event(
            receiver,
            SaleEventKindV1::Settlement {
                step: SettlementStepV1::Completed,
                route: Some(curve_core::events::SettlementRouteV1::Manual),
                effects: vec![],
            },
        )),
    )
}

pub(super) fn custody_effects(
    response: Response,
    state: &PoolAccount,
    receiver: Actor,
    creator: AccountId,
    treasury: AccountId,
    plan: &crate::lbp_settlement::CustodyPlan,
) -> Response {
    let response = fee_payouts(
        response,
        state,
        receiver,
        treasury,
        plan.fees,
        plan.creator_fees,
    );
    let response = payout(
        response,
        state,
        receiver,
        state.token_definition_id,
        creator,
        plan.eligible.launch_tokens,
    );
    let response = payout(
        response,
        state,
        receiver,
        state.collateral_definition_id,
        creator,
        plan.eligible.collateral,
    );
    crate::events::custody_events(response, state, receiver, creator, plan)
}

#[cfg(test)]
mod private_tests;
#[cfg(test)]
mod tests;
