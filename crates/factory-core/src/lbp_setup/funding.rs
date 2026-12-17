//! LBP sale minting, pool preparation, funding, and activation.
use super::*;

pub(super) fn prepare_mint(
    receiver: Actor,
    mut state: LbpLaunchState,
    pending: Pending,
) -> Result<Response, Error> {
    let start = match &pending.command {
        Message::CreateFixedPriceLbp { inputs } => inputs.start,
        Message::CreateWeightedLbp { inputs } => SaleStart::At {
            timestamp: inputs.start_timestamp,
        },
        _ => return Err(Error::InvalidMessage),
    };
    let config = curve_core::Config::decode(&pending.values[0]).map_err(|_| Error::InvalidState)?;
    if config.namespace != state.namespace {
        return Err(Error::WrongAccount);
    }
    if !matches!(
        borsh::from_slice(&pending.values[1]),
        Ok(fungible::TokenState::Definition(_))
    ) {
        return Err(Error::InvalidDefinition);
    }
    state.pending = Some(pending);
    let response = state.response();
    let (at_least, at_most) = match start {
        SaleStart::Now { timestamp } => (
            curve_core::timestamp_millis(timestamp).map_err(|_| Error::InvalidTerms)?,
            u64::MAX,
        ),
        SaleStart::At { timestamp } => (
            0,
            curve_core::timestamp_millis(timestamp).map_err(|_| Error::InvalidTerms)?,
        ),
    };
    let response = if matches!(state.mode, LbpSetupMode::Weighted { .. }) {
        let before = at_most.checked_add(1).ok_or(Error::InvalidTerms)?;
        curve_core::with_inclusion_bounds(response, None, Some(before))
            .map_err(|_| Error::InvalidTerms)?
    } else {
        match start {
            SaleStart::Now { timestamp } => {
                curve_core::with_time_bounds(response, Some(timestamp), None)
                    .map_err(|_| Error::InvalidTerms)?
            }
            SaleStart::At { .. } => curve_core::with_inclusion_bounds(
                response,
                None,
                Some(at_most.checked_add(1).ok_or(Error::InvalidTerms)?),
            )
            .map_err(|_| Error::InvalidTerms)?,
        }
    };
    if matches!(state.mode, LbpSetupMode::FixedPrice) {
        return state.with_setup_deadline(receiver, response);
    }
    state.with_setup_deadline(
        receiver,
        lez_compat_core::clock::guard(receiver, response, at_least, at_most)
            .map_err(|_| Error::InvalidTerms)?,
    )
}

pub(super) fn request_mint(
    input: &ReceiveInput,
    mut state: LbpLaunchState,
    creator: AccountId,
    mut pending: Pending,
) -> Response {
    let seed = compute_mint_seed(state.namespace, state.launch_salt);
    let raw = AccountId::for_public_pda(&input.receiver.program_account_id, &seed);
    pending.reads.push(mint::holding_grant_request(raw, seed));
    state.pending = Some(pending);
    let holder = Actor::new(creator, AUTHORITY_PROGRAM_ACCOUNT_ID);
    let mut response = state.next();
    let request = response.sync_messages.remove(0).with_pda_seeds([seed]);
    response
        .send(
            SyncMessage::new(
                Actor::new(state.creator_role_id, AUTHORITY_PROGRAM_ACCOUNT_ID),
                &authority::Message::Bootstrap { authority: creator },
            )
            .with_pda_seeds([compute_creator_role_seed(
                state.namespace,
                state.launch_salt,
            )])
            .with_grants(input.grants.get(&holder).copied()),
        )
        .send(request)
}

pub(super) fn prepare(
    factory: Actor,
    mut state: LbpLaunchState,
    values: &[Vec<u8>],
) -> Result<Response, Error> {
    validate_allocated_custody(&state, values)?;
    state.pending = None;
    state.creation_stage = LbpCreationStage::PoolPrepared;
    let prepare = match state.mode {
        LbpSetupMode::FixedPrice => lbp_core::Message::PrepareFixedPrice {
            inputs: lbp_core::FixedPricePoolInputs {
                per_block_token_limit: state.per_block_token_limit,
                buy_policy: state.buy_policy.clone(),
                pause_policy: state.pause_policy,
                early_close_policy: state.early_close_policy,
                ending_policy: state.ending_policy,
                trade_mode: state.trade_mode,
                creator_fee_bps: state.creator_fee_bps,
                creator_fee_recipient: state.creator_fee_recipient,
                graduation_adapter: state.adapter(factory),
                graduation_policy: state.graduation_policy,
                namespace: state.namespace,
                namespace_program_id: state.namespace_program_id,
                factory_program_id: factory.program_account_id,
                factory_seed: *compute_factory_seed(state.namespace, state.launch_salt).as_bytes(),
                token_definition_id: state.token_definition_id,
                collateral_definition_id: state.collateral_definition_id,
                sale_inventory: state.sale_inventory,
                creator_allocation: state.creator_allocation,
                price: state.price,
                start_timestamp: state.start_timestamp,
                end_timestamp: state.end_timestamp,
                creator_allocation_release: state.allocation_release,
            },
        },
        LbpSetupMode::Weighted {
            collateral_seed,
            token_weight_start,
            token_weight_end,
        } => lbp_core::Message::PrepareWeighted {
            inputs: lbp_core::WeightedPoolInputs {
                per_block_token_limit: state.per_block_token_limit,
                buy_policy: state.buy_policy.clone(),
                pause_policy: state.pause_policy,
                early_close_policy: state.early_close_policy,
                ending_policy: state.ending_policy,
                trade_mode: state.trade_mode,
                creator_fee_bps: state.creator_fee_bps,
                creator_fee_recipient: state.creator_fee_recipient,
                graduation_adapter: state.adapter(factory),
                graduation_policy: state.graduation_policy,
                namespace: state.namespace,
                namespace_program_id: state.namespace_program_id,
                factory_program_id: factory.program_account_id,
                factory_seed: *compute_factory_seed(state.namespace, state.launch_salt).as_bytes(),
                token_definition_id: state.token_definition_id,
                collateral_definition_id: state.collateral_definition_id,
                sale_inventory: state.sale_inventory,
                creator_allocation: state.creator_allocation,
                collateral_seed,
                token_weight_start,
                token_weight_end,
                start_timestamp: state.start_timestamp,
                end_timestamp: state.end_timestamp.ok_or(Error::InvalidState)?,
                creator_allocation_release: state.allocation_release,
            },
        },
    };
    state.with_setup_deadline(
        factory,
        state
            .response()
            .send_sync(Actor::new(state.pool_id, state.lbp_program_id), &prepare),
    )
}

pub(super) fn validate_completion(
    factory: Actor,
    state: &LbpLaunchState,
    values: &[Vec<u8>],
) -> Result<(), Error> {
    validate_allocated_custody(state, values)?;
    let pool = lbp_core::PoolAccount::decode(&values[4]).map_err(|_| Error::InvalidState)?;
    if pool.graduation_policy != state.graduation_policy
        || pool.graduation_adapter != state.adapter(factory)
        || pool.ending_policy != state.ending_policy
        || pool.trade_mode != state.trade_mode
        || pool.block_allocation.limit != state.per_block_token_limit
        || pool.creator_fee_recipient != state.creator_fee_recipient
        || pool.creator_fee_bps != state.creator_fee_bps
    {
        return Err(Error::InvalidCustody);
    }
    if pool.buy_policy != state.buy_policy
        || pool.trade_control.policy() != state.pause_policy
        || pool.early_close != curve_core::EarlyCloseControl::new(state.early_close_policy)
        || pool.funded
        || pool.settlement_progress != SettlementProgress::Unselected
        || pool.mode != state.mode.pool_mode()
        || pool.remaining_inventory != state.sale_inventory
        || pool.accrued_creator_fees != 0
        || pool.accrued_fees != 0
        || pool.recorded_collateral != 0
        || pool.namespace != state.namespace
        || pool.namespace_program_id != state.namespace_program_id
        || pool.factory_owner != factory.account_id
        || pool.factory_program_id != factory.program_account_id
        || pool.factory_seed != *compute_factory_seed(state.namespace, state.launch_salt).as_bytes()
        || pool.token_definition_id != state.token_definition_id
        || pool.collateral_definition_id != state.collateral_definition_id
        || pool.sale_inventory != state.sale_inventory
        || pool.creator_allocation != state.creator_allocation
        || pool.price != state.price
        || pool.start_timestamp != state.start_timestamp
        || pool.end_timestamp != state.end_timestamp
        || pool.creator_allocation_release != state.allocation_release
    {
        return Err(Error::InvalidState);
    }
    if ata_balance(&values[5], state.token_definition_id)? != 0 {
        return Err(Error::InvalidCustody);
    }
    let pool_collateral = ata_balance(&values[6], state.collateral_definition_id)?;
    if let LbpSetupMode::Weighted {
        collateral_seed, ..
    } = state.mode
    {
        if ata_balance(&values[7], state.collateral_definition_id)? < collateral_seed {
            return Err(Error::InvalidCustody);
        }
        pool_collateral
            .checked_add(collateral_seed)
            .ok_or(Error::Overflow)?;
    }
    Ok(())
}

pub(super) fn complete(
    input: &ReceiveInput,
    mut state: LbpLaunchState,
    creator: AccountId,
) -> Result<Response, Error> {
    let factory = input.receiver;
    state.pending = None;
    state.creation_stage = LbpCreationStage::Complete;
    state.creator_allocation_released =
        state.allocation_release == CreatorAllocationRelease::AfterSetup;
    let response = transfer_from_pda(
        state.response(),
        factory.account_id,
        compute_factory_seed(state.namespace, state.launch_salt),
        state.token_definition_id,
        state.pool_id,
        state.sale_inventory,
    );
    let response = if let LbpSetupMode::Weighted {
        collateral_seed, ..
    } = state.mode
    {
        response
            .send(create_holding(
                state.pool_id,
                state.collateral_definition_id,
            ))
            .send(
                curve_core::token_custody::transfer(
                    creator,
                    state.collateral_definition_id,
                    state.pool_id,
                    collateral_seed,
                )
                .with_lent_grant(input),
            )
    } else {
        response
    };
    let activation = match state.mode {
        LbpSetupMode::FixedPrice => lbp_core::Message::ActivateFixedPrice,
        LbpSetupMode::Weighted { .. } => lbp_core::Message::ActivateWeighted,
    };
    let response = response.send_sync(Actor::new(state.pool_id, state.lbp_program_id), &activation);
    let response = if state.creator_allocation_released {
        state.allocation_event(
            transfer_from_pda(
                response,
                state.creator_escrow_id,
                compute_escrow_seed(state.namespace, state.launch_salt),
                state.token_definition_id,
                creator,
                state.creator_allocation,
            ),
            factory.account_id,
            creator,
        )
    } else {
        response
    };
    match state.mode {
        LbpSetupMode::FixedPrice => state.with_setup_deadline(factory, response),
        LbpSetupMode::Weighted { .. } => Ok(response),
    }
}

fn validate_allocated_custody(state: &LbpLaunchState, values: &[Vec<u8>]) -> Result<(), Error> {
    if ata_balance(&values[1], state.token_definition_id)? != state.graduation_reserve
        || ata_balance(&values[2], state.token_definition_id)? != state.sale_inventory
        || ata_balance(&values[3], state.token_definition_id)? != state.creator_allocation
    {
        return Err(Error::InvalidCustody);
    }
    Ok(())
}
