//! LBP controls, creator allocation and manual settlement.
use super::*;

pub(crate) fn begin_payout(input: &ReceiveInput, command: Message) -> Result<Response, Error> {
    let mut state = LbpLaunchState::decode(&input.pre_state)?;
    state.validate_factory(input.receiver)?;
    let weighted = matches!(
        command,
        Message::SetWeightedPaused { .. }
            | Message::WithdrawWeightedProceeds { .. }
            | Message::ClaimWeightedAllocation { .. }
    );
    if !matches!(
        command,
        Message::SetPaused { .. } | Message::CloseSale { .. }
    ) && matches!(state.mode, LbpSetupMode::Weighted { .. }) != weighted
    {
        return Err(Error::InvalidState);
    }
    if state.creation_stage != LbpCreationStage::Complete {
        return Err(Error::CreationPending);
    }
    let creator = match command {
        Message::SetPaused {
            emergency_authority,
            ..
        }
        | Message::SetWeightedPaused {
            emergency_authority,
            ..
        } => {
            state.pending = Some(Pending::pause(
                input,
                command,
                state.namespace,
                state.namespace_program_id,
                emergency_authority,
            )?);
            return Ok(state.next());
        }
        Message::WithdrawFactoryProceeds { creator, .. }
        | Message::ClaimCreatorAllocation { creator, .. }
        | Message::CloseSale { creator }
        | Message::WithdrawWeightedProceeds { creator }
        | Message::ClaimWeightedAllocation { creator } => creator,
        _ => return Err(Error::InvalidMessage),
    };
    let mut reads = vec![];
    if matches!(
        command,
        Message::ClaimCreatorAllocation { .. }
            | Message::ClaimWeightedAllocation { .. }
            | Message::WithdrawFactoryProceeds { .. }
            | Message::WithdrawWeightedProceeds { .. }
    ) {
        reads.push(Read::new(
            Actor::new(state.pool_id, state.lbp_program_id),
            &lbp_core::Message::ReadState,
        ));
        if matches!(
            command,
            Message::ClaimCreatorAllocation { .. } | Message::ClaimWeightedAllocation { .. }
        ) && state.creator_allocation != 0
        {
            reads.push(ata_read(state.creator_escrow_id, state.token_definition_id));
        }
    }
    state.pending = Some(Pending {
        command,
        proof: true,
        reads,
        values: vec![],
    });
    Ok(state.response().send(
        SyncMessage::new(
            Actor::new(creator, AUTHORITY_PROGRAM_ACCOUNT_ID),
            &authority::Message::Check {
                role: state.creator_role_id,
                callback: input.receiver,
            },
        )
        .with_lent_grant(input),
    ))
}

pub(super) fn resume_authorized(
    mut state: LbpLaunchState,
    mut pending: Pending,
) -> Result<Response, Error> {
    match pending.command {
        Message::SetPaused { paused, .. } => Ok(forward_control(
            &state,
            &lbp_core::Message::SetPaused { paused },
        )),
        Message::CloseSale { .. } => Ok(forward_control(&state, &lbp_core::Message::CloseEarly)),
        Message::SetWeightedPaused { paused, .. } => Ok(forward_control(
            &state,
            &lbp_core::Message::SetWeightedPaused { paused },
        )),
        Message::ClaimCreatorAllocation { .. } | Message::ClaimWeightedAllocation { .. }
            if state.creator_allocation_released
                && state.allocation_release == CreatorAllocationRelease::AfterSetup =>
        {
            Ok(state.response())
        }
        _ => {
            pending.proof = false;
            state.pending = Some(pending);
            Ok(state.next())
        }
    }
}

fn forward_control(state: &LbpLaunchState, message: &lbp_core::Message) -> Response {
    state.response().send(
        SyncMessage::new(Actor::new(state.pool_id, state.lbp_program_id), message)
            .with_pda_seeds([compute_factory_seed(state.namespace, state.launch_salt)]),
    )
}

pub(super) fn finish_allocation(
    input: &ReceiveInput,
    mut state: LbpLaunchState,
    creator: AccountId,
    values: &[Vec<u8>],
) -> Result<Response, Error> {
    let pool = lbp_core::PoolAccount::decode(&values[0]).map_err(|_| Error::InvalidState)?;
    state.validate_pool_binding(input.receiver, &pool)?;
    let expiry = pool.close_time_bound().map_err(|error| match error {
        lbp_core::Error::NotClosed => Error::NotClosed,
        _ => Error::InvalidTerms,
    })?;
    if state.creator_allocation_released {
        return curve_core::with_time_bounds(state.response(), expiry, None)
            .map_err(|_| Error::InvalidTerms);
    }
    if state.creator_allocation != 0
        && ata_balance(&values[1], state.token_definition_id)? < state.creator_allocation
    {
        return Err(Error::InvalidCustody);
    }
    state.creator_allocation_released = true;
    let response = curve_core::with_time_bounds(state.response(), expiry, None)
        .map_err(|_| Error::InvalidTerms)?;
    if creator == state.creator_escrow_id {
        return Ok(response);
    }
    Ok(state.allocation_event(
        transfer_from_pda(
            response,
            state.creator_escrow_id,
            compute_escrow_seed(state.namespace, state.launch_salt),
            state.token_definition_id,
            creator,
            state.creator_allocation,
        ),
        input.receiver.account_id,
        creator,
    ))
}

fn payout_mode_matches(saved: LbpSetupMode, pool: lbp_core::PoolMode) -> bool {
    match (saved, pool) {
        (LbpSetupMode::FixedPrice, lbp_core::PoolMode::FixedPrice) => true,
        (
            LbpSetupMode::Weighted {
                collateral_seed: a,
                token_weight_start: b,
                token_weight_end: c,
            },
            lbp_core::PoolMode::Weighted {
                collateral_seed: x,
                token_weight_start: y,
                token_weight_end: z,
                ..
            },
        ) => (a, b, c) == (x, y, z),
        _ => false,
    }
}

impl LbpLaunchState {
    pub fn validate_factory(&self, factory: Actor) -> Result<(), Error> {
        self.validate_terms()?;
        if factory.account_id
            != compute_factory_pda(self.namespace, factory.program_account_id, self.launch_salt)
            || self.token_definition_id == AccountId::default()
            || self.token_definition_id == self.collateral_definition_id
            || self.creator_role_id
                != compute_creator_role_pda(
                    self.namespace,
                    factory.program_account_id,
                    self.launch_salt,
                )
            || self.creator_escrow_id
                != compute_escrow_pda(self.namespace, factory.program_account_id, self.launch_salt)
            || self.pool_id
                != lbp_core::compute_pool_pda(
                    self.namespace,
                    self.lbp_program_id,
                    self.token_definition_id,
                    self.collateral_definition_id,
                    factory.account_id,
                )
        {
            return Err(Error::WrongAccount);
        }
        Ok(())
    }

    fn validate_settlement_pool(
        &self,
        factory: Actor,
        pool: &lbp_core::PoolAccount,
    ) -> Result<(), Error> {
        self.validate_pool_binding(factory, pool)?;
        if pool.settlement_progress != self.settlement_progress {
            return Err(Error::InvalidState);
        }
        Ok(())
    }

    pub(in crate::lbp_setup) fn validate_pool_binding(
        &self,
        factory: Actor,
        pool: &lbp_core::PoolAccount,
    ) -> Result<(), Error> {
        self.validate_factory(factory)?;
        if pool.ending_policy != self.ending_policy
            || pool.trade_mode != self.trade_mode
            || pool.block_allocation.limit != self.per_block_token_limit
            || pool.creator_fee_recipient != self.creator_fee_recipient
            || pool.creator_fee_bps != self.creator_fee_bps
        {
            return Err(Error::InvalidCustody);
        }
        if pool.buy_policy != self.buy_policy
            || pool.early_close.policy() != self.early_close_policy
            || !payout_mode_matches(self.mode, pool.mode)
            || pool.namespace != self.namespace
            || pool.namespace_program_id != self.namespace_program_id
            || pool.factory_owner != factory.account_id
            || pool.factory_program_id != factory.program_account_id
            || pool.factory_seed
                != *compute_factory_seed(self.namespace, self.launch_salt).as_bytes()
            || pool.token_definition_id != self.token_definition_id
            || pool.collateral_definition_id != self.collateral_definition_id
            || pool.sale_inventory != self.sale_inventory
            || pool.creator_allocation != self.creator_allocation
            || pool.price != self.price
            || pool.start_timestamp != self.start_timestamp
            || pool.end_timestamp != self.end_timestamp
            || pool.creator_allocation_release != self.allocation_release
        {
            return Err(Error::InvalidState);
        }
        if !pool.funded {
            return Err(Error::CreationPending);
        }
        Ok(())
    }
}

pub(super) fn settlement_ready(
    input: &ReceiveInput,
    mut state: LbpLaunchState,
    pending: Pending,
) -> Result<Response, Error> {
    let pool =
        lbp_core::PoolAccount::decode(&pending.values[0]).map_err(|_| Error::InvalidState)?;
    state.validate_settlement_pool(input.receiver, &pool)?;
    let expiry = pool.close_time_bound().map_err(|error| match error {
        lbp_core::Error::NotClosed => Error::NotClosed,
        _ => Error::InvalidTerms,
    })?;
    let creator = match pending.command {
        Message::WithdrawFactoryProceeds { creator, .. }
        | Message::WithdrawWeightedProceeds { creator } => creator,
        _ => return Err(Error::InvalidMessage),
    };
    if state.settlement_progress.is_complete() {
        return curve_core::with_time_bounds(state.response(), expiry, None)
            .map_err(|_| Error::InvalidTerms);
    }
    if creator == AccountId::default() {
        return Err(Error::Unauthorized);
    }
    let mut progress = state.settlement_progress;
    progress.finish_manual()?;
    let pool_actor = Actor::new(state.pool_id, state.lbp_program_id);
    let receipt = SettlementReceipt {
        factory: input.receiver,
        pool: pool_actor,
        creator,
        eligible: SettlementAmounts {
            launch_tokens: pool.remaining_inventory,
            collateral: pool.recorded_collateral,
        },
        progress,
    };
    state.settlement_pending = Some(LbpSettlementPhase::PoolApplied { receipt });
    let response = state
        .response()
        .send_sync(pool_actor, &lbp_core::Message::Settle { creator });
    curve_core::with_time_bounds(response, expiry, None).map_err(|_| Error::InvalidTerms)
}

pub(super) fn resume_settlement(
    input: &ReceiveInput,
    mut state: LbpLaunchState,
) -> Result<Response, Error> {
    state.validate_factory(input.receiver)?;
    if state.pending.is_some() {
        return Err(Error::InvalidState);
    }
    let phase = state.settlement_pending.take().ok_or(Error::InvalidState)?;
    match phase {
        LbpSettlementPhase::PoolApplied { receipt: expected } => {
            if input.from != Some(expected.pool) {
                return Err(Error::Unauthorized);
            }
            let SettlementReply::Applied { receipt } =
                borsh::from_slice(&input.message).map_err(|_| Error::InvalidMessage)?
            else {
                return Err(Error::InvalidMessage);
            };
            if receipt != expected {
                return Err(Error::InvalidState);
            }
            let receipt_hash = receipt.hash();
            state.settlement_pending = Some(LbpSettlementPhase::PoolCompleted {
                receipt_hash,
                progress: receipt.progress,
            });
            Ok(state.response().send_sync(
                receipt.pool,
                &lbp_core::Message::FinalizeSettlement { receipt_hash },
            ))
        }
        LbpSettlementPhase::PoolCompleted {
            receipt_hash,
            progress,
        } => {
            if input.from != Some(Actor::new(state.pool_id, state.lbp_program_id)) {
                return Err(Error::Unauthorized);
            }
            let SettlementReply::Completed {
                receipt_hash: received_hash,
                progress: received_progress,
            } = borsh::from_slice(&input.message).map_err(|_| Error::InvalidMessage)?
            else {
                return Err(Error::InvalidMessage);
            };
            if received_hash != receipt_hash || received_progress != progress {
                return Err(Error::InvalidState);
            }
            state.settlement_progress = progress;
            Ok(state.response())
        }
    }
}
