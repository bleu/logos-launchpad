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
        TokenState::decode(&pending.values[1])?,
        TokenState::Definition {
            kind: TokenKind::Fungible,
            ..
        }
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

pub(super) fn finish_mint(
    input: &ReceiveInput,
    state: LbpLaunchState,
    creator: AccountId,
) -> Response {
    let holder = Actor::new(creator, AUTHORITY_PROGRAM_ACCOUNT_ID);
    state
        .response()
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
        .send(
            SyncMessage::new(
                Actor::new(state.token_definition_id, TOKEN_PROGRAM_ACCOUNT_ID),
                &token::Message::Create {
                    name: state.name.clone(),
                    kind: TokenKind::Fungible,
                    supply: state.total_supply,
                    recipient: compute_mint_pda(
                        state.namespace,
                        input.receiver.program_account_id,
                        state.launch_salt,
                    ),
                    metadata: Some(token::Metadata {
                        standard: token::MetadataStandard::Simple,
                        uri: state.uri.clone(),
                        creators: String::new(),
                    }),
                },
            )
            .with_pda_seeds([compute_definition_seed(state.namespace, state.launch_salt)]),
        )
}

pub(super) fn prepare(
    factory: Actor,
    mut state: LbpLaunchState,
    mint: AccountId,
    values: &[Vec<u8>],
) -> Result<Response, Error> {
    validate_allocated_custody(factory, &state, mint, values)?;
    state.pending = None;
    state.creation_stage = LbpCreationStage::PoolPrepared;
    let prepare = match state.mode {
        LbpSetupMode::FixedPrice => lbp_core::Message::PrepareFixedPrice {
            inputs: lbp_core::FixedPricePoolInputs {
                per_block_token_limit: state.per_block_token_limit,
                buy_policy: state.buy_policy.clone(),
                pause_policy: state.pause_policy,
                ending_policy: state.ending_policy,
                trade_mode: state.trade_mode,
                sell_fee_bps: state.sell_fee_bps,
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
                ending_policy: state.ending_policy,
                trade_mode: state.trade_mode,
                sell_fee_bps: state.sell_fee_bps,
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
    mint: AccountId,
    creator: AccountId,
    values: &[Vec<u8>],
) -> Result<(), Error> {
    validate_allocated_custody(factory, state, mint, values)?;
    let pool = lbp_core::PoolAccount::decode(&values[4]).map_err(|_| Error::InvalidState)?;
    if pool.graduation_policy != state.graduation_policy
        || pool.graduation_adapter != state.adapter(factory)
        || pool.ending_policy != state.ending_policy
        || pool.trade_mode != state.trade_mode
        || pool.block_allocation.limit != state.per_block_token_limit
        || pool.sell_fee_bps != state.sell_fee_bps
    {
        return Err(Error::InvalidCustody);
    }
    if pool.buy_policy != state.buy_policy
        || pool.trade_control.policy() != state.pause_policy
        || pool.funded
        || pool.settlement_progress != SettlementProgress::Unselected
        || pool.mode != state.mode.pool_mode()
        || pool.remaining_inventory != state.sale_inventory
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
    if balance(&values[5], state.pool_id, state.token_definition_id)? != 0 {
        return Err(Error::InvalidCustody);
    }
    let pool_collateral = balance(&values[6], state.pool_id, state.collateral_definition_id)?;
    if let LbpSetupMode::Weighted {
        collateral_seed, ..
    } = state.mode
    {
        if balance(&values[7], creator, state.collateral_definition_id)? < collateral_seed {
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
    let response = transfer(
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
        response.send(
            SyncMessage::new(
                Actor::new(creator, TOKEN_PROGRAM_ACCOUNT_ID),
                &token::Message::Transfer {
                    definition: state.collateral_definition_id,
                    recipient: state.pool_id,
                    amount: collateral_seed,
                },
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
            transfer(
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

fn validate_allocated_custody(
    factory: Actor,
    state: &LbpLaunchState,
    mint: AccountId,
    values: &[Vec<u8>],
) -> Result<(), Error> {
    if balance(&values[1], mint, state.token_definition_id)? != state.graduation_reserve
        || balance(&values[2], factory.account_id, state.token_definition_id)?
            != state.sale_inventory
        || balance(
            &values[3],
            state.creator_escrow_id,
            state.token_definition_id,
        )? != state.creator_allocation
    {
        return Err(Error::InvalidCustody);
    }
    Ok(())
}
