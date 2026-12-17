//! Bonding-curve sale mint, allocation, pool preparation and funding.
use super::*;
use curve_core::token_custody::transfer as ata_transfer;

pub(super) const MINT_COMMIT: [u8; 8] = *b"LZCVMINT";

pub(crate) fn create(input: &ReceiveInput, command: Message) -> Result<Response, Error> {
    let Message::CreateFactoryPool {
        buy_policy,
        pause_policy,
        early_close_policy,
        ending_policy,
        trade_mode,
        creator_fee_bps,
        creator_fee_recipient,
        per_block_token_limit,
        graduation_hook_program_id,
        graduation_hook_configuration,
        namespace,
        launch_salt,
        name,
        uri,
        sale_reserve,
        graduation_reserve,
        graduation_policy,
        creator_allocation,
        virtual_token_reserve,
        virtual_collateral_reserve,
        end_timestamp,
        curve_program_id,
        collateral_definition_id,
        creator,
        now,
    } = command.clone()
    else {
        return Err(Error::InvalidMessage);
    };
    if input.receiver.account_id
        != compute_factory_pda(namespace, input.receiver.program_account_id, launch_salt)
    {
        return Err(Error::WrongAccount);
    }
    if !input.pre_state.is_empty() {
        return Err(Error::AlreadyInitialized);
    }
    if namespace == AccountId::default()
        || creator == AccountId::default()
        || name.is_empty()
        || name.len() > fungible::MAX_NAME_LEN
        || uri.is_empty()
        || graduation_hook_program_id.is_none() && !graduation_hook_configuration.is_empty()
    {
        return Err(Error::InvalidTerms);
    }
    curve_core::BlockAllocation::new(per_block_token_limit).map_err(|_| Error::InvalidTerms)?;
    validate_curve_policies(ending_policy, end_timestamp)?;
    graduation_policy.validate(graduation_hook_program_id.is_some())?;
    let total_supply = total_supply(sale_reserve, graduation_reserve, creator_allocation)
        .map_err(|_| Error::InvalidTerms)?;
    validate_curve_parameters(
        sale_reserve,
        virtual_token_reserve,
        virtual_collateral_reserve,
    )
    .map_err(|_| Error::InvalidTerms)?;
    let token_definition_id =
        compute_definition_pda(namespace, input.receiver.program_account_id, launch_salt);
    if collateral_definition_id == token_definition_id {
        return Err(Error::InvalidTerms);
    }
    let state = FactoryState {
        buy_policy,
        pause_policy,
        early_close_policy,
        ending_policy,
        trade_mode: TradeMode::try_from(trade_mode).map_err(|_| Error::InvalidTerms)?,
        creator_fee_bps,
        creator_fee_recipient,
        per_block_token_limit,
        graduation_hook: graduation_hook_program_id.map(|program_id| GraduationHook {
            program_id,
            configuration: graduation_hook_configuration,
        }),
        creation_stage: CreationStage::Minted,
        settlement_stage: SettlementStage::Unstarted,
        end_timestamp,
        namespace,
        launch_salt,
        token_definition_id,
        collateral_definition_id,
        sale_reserve,
        graduation_reserve,
        graduation_policy,
        creator_allocation,
        total_supply,
        virtual_token_reserve,
        virtual_collateral_reserve,
        curve_program_id,
        creator_role_id: compute_curve_creator_role_pda(
            namespace,
            input.receiver.program_account_id,
            launch_salt,
        ),
        name,
        uri,
        creator_escrow_id: compute_escrow_pda(
            namespace,
            input.receiver.program_account_id,
            launch_salt,
        ),
        pool_id: curve_core::compute_pool_pda(
            namespace,
            curve_program_id,
            token_definition_id,
            collateral_definition_id,
            input.receiver.account_id,
        ),
        creator_allocation_claimed: false,
        pending: Some(Pending {
            command,
            proof: false,
            reads: vec![
                Read::new(
                    Actor::new(
                        curve_core::compute_config_pda(namespace, curve_program_id),
                        curve_program_id,
                    ),
                    &curve_core::Message::ReadNamespace { namespace },
                ),
                token_read(collateral_definition_id),
            ],
            values: vec![],
        }),
    };
    validate_creator_fee(creator_fee_bps, creator_fee_recipient, state.pool_id)?;
    state
        .buy_policy
        .validate_binding(state.namespace.value(), state.pool_id.value())
        .map_err(|_| Error::InvalidTerms)?;
    let response = state.next().event(state.event(
        input.receiver.account_id,
        SaleEventKindV1::Created {
            creator: *creator.value(),
            creator_role: *state.creator_role_id.value(),
            token_definition: *state.token_definition_id.value(),
            collateral_definition: *state.collateral_definition_id.value(),
            graduation_reserve: state.graduation_reserve,
            sale_inventory: state.sale_reserve,
            creator_allocation: state.creator_allocation,
            graduation_policy: state.graduation_policy,
            collateral_seed: 0,
            start_timestamp: None,
            end_timestamp: state.end_timestamp,
            policies: EventPoliciesV1 {
                ending: state.ending_policy,
                pause: state.pause_policy,
                creator_fee_bps: state.creator_fee_bps,
                creator_fee_recipient: *state.creator_fee_recipient.value(),
            },
        },
    ));
    let advance = Message::ContinueCreation { creator, now };
    let grant = input
        .grants
        .get(&Actor::new(creator, AUTHORITY_PROGRAM_ACCOUNT_ID))
        .copied();
    let stage = SyncMessage::new(input.receiver, &advance).with_grants(grant);
    Ok(response
        .send(SyncMessage::new(input.receiver, &MINT_COMMIT).with_grants(grant))
        .send(stage.clone())
        .send(stage.clone())
        .send(stage))
}

pub(crate) fn begin(input: &ReceiveInput, command: Message) -> Result<Response, Error> {
    let mut state = FactoryState::decode(&input.pre_state)?;
    state.validate(input.receiver)?;
    let Message::ContinueCreation { creator, .. } = command else {
        return Err(Error::InvalidMessage);
    };
    if state.creation_stage == CreationStage::Active {
        return Err(Error::StaleStage);
    }
    let mint = compute_mint_pda(
        state.namespace,
        input.receiver.program_account_id,
        state.launch_salt,
    );
    state.pending = Some(Pending {
        command,
        proof: true,
        reads: vec![
            token_read(state.token_definition_id),
            ata_read(mint, state.token_definition_id),
            ata_read(input.receiver.account_id, state.token_definition_id),
            ata_read(state.creator_escrow_id, state.token_definition_id),
        ],
        values: vec![],
    });
    if state.creation_stage == CreationStage::Minted {
        state.pending.as_mut().unwrap().reads.push(token_read(mint));
    } else if state.creation_stage == CreationStage::PoolPrepared {
        state.pending.as_mut().unwrap().reads.extend([
            Read::new(
                Actor::new(state.pool_id, state.curve_program_id),
                &curve_core::Message::ReadState,
            ),
            ata_read(state.pool_id, state.token_definition_id),
        ]);
    }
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

pub(super) fn holding_grant(factory: Actor, state: &FactoryState) -> Read {
    let seed = compute_mint_seed(state.namespace, state.launch_salt);
    let raw = AccountId::for_public_pda(&factory.program_account_id, &seed);
    mint::holding_grant_request(raw, seed)
}

pub(super) fn request_mint(
    input: &ReceiveInput,
    mut state: FactoryState,
    creator: AccountId,
    mut pending: Pending,
) -> Result<Response, Error> {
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
    let grant = holding_grant(input.receiver, &state);
    let seed = compute_mint_seed(state.namespace, state.launch_salt);
    let mut request = SyncMessage::new(grant.actor, &()).with_pda_seeds([seed]);
    request.message = grant.message.clone();
    pending.reads.push(grant);
    state.pending = Some(pending);
    Ok(state
        .response()
        .send(
            SyncMessage::new(
                Actor::new(state.creator_role_id, AUTHORITY_PROGRAM_ACCOUNT_ID),
                &authority::Message::BootstrapTransferOnly { authority: creator },
            )
            .with_pda_seeds([compute_curve_creator_role_seed(
                state.namespace,
                state.launch_salt,
            )])
            .with_grants(
                input
                    .grants
                    .get(&Actor::new(creator, AUTHORITY_PROGRAM_ACCOUNT_ID))
                    .copied(),
            ),
        )
        .send(request))
}

pub(super) fn issue_mint(input: &ReceiveInput, state: FactoryState) -> Result<Response, Error> {
    if state.creation_stage != CreationStage::Minted {
        return Err(Error::StaleStage);
    }
    Ok(mint::issue(
        input,
        state.response(),
        state.namespace,
        state.launch_salt,
        state.name,
        state.total_supply,
    )?
    .send(create_holding(
        input.receiver.account_id,
        state.token_definition_id,
    ))
    .send(create_holding(
        state.creator_escrow_id,
        state.token_definition_id,
    )))
}

pub(super) fn finish_stage(
    input: &ReceiveInput,
    mut state: FactoryState,
    now: u64,
    values: &[Vec<u8>],
) -> Result<Response, Error> {
    let definition = state.token_definition_id;
    if !matches!(
        borsh::from_slice(&values[0]),
        Ok(fungible::TokenState::Definition(saved)) if saved.name == state.name
            && saved.total_supply == state.total_supply && saved.authority.is_none()
    ) {
        return Err(Error::InvalidDefinition);
    }
    let mint_balance = ata_balance(&values[1], definition)?;
    let inventory = ata_balance(&values[2], definition)?;
    let escrow = ata_balance(&values[3], definition)?;
    if matches!(
        state.creation_stage,
        CreationStage::Allocated | CreationStage::PoolPrepared
    ) && (mint_balance != state.graduation_reserve
        || inventory != state.sale_reserve
        || escrow != state.creator_allocation)
    {
        return Err(Error::InvalidCustody);
    }
    if state.creation_stage == CreationStage::PoolPrepared {
        let saved = curve_core::PoolAccount::decode(&values[4]).map_err(|_| Error::InvalidState)?;
        validate_pool(&state, input.receiver, &saved)?;
        if saved.early_close != curve_core::EarlyCloseControl::new(state.early_close_policy) {
            return Err(Error::InvalidState);
        }
        if saved.funded
            || saved.pool.k != saved.pool.initial_k
            || saved.pool.virtual_reserve0 != state.virtual_token_reserve
            || saved.pool.virtual_reserve1 != state.virtual_collateral_reserve
            || saved.pool.real_reserve0 != state.sale_reserve
            || saved.pool.creator_fees_accrued != 0
            || saved.pool.fees_accrued != 0
            || saved.pool.real_reserve1 != 0
            || ata_balance(&values[5], definition)? != 0
        {
            return Err(Error::InvalidCustody);
        }
        state.creation_stage = CreationStage::Active;
        let fund = ata_transfer(
            input.receiver.account_id,
            definition,
            state.pool_id,
            state.sale_reserve,
        )
        .with_pda_seeds([compute_factory_seed(state.namespace, state.launch_salt)]);
        return Ok(state.response().send(fund).send_sync(
            Actor::new(state.pool_id, state.curve_program_id),
            &curve_core::Message::ActivatePool { now },
        ));
    }
    if state.creation_stage == CreationStage::Allocated {
        state.creation_stage = CreationStage::PoolPrepared;
        let factory_seed = compute_factory_seed(state.namespace, state.launch_salt);
        return Ok(state.response().send(
            SyncMessage::new(
                Actor::new(input.receiver.account_id, state.curve_program_id),
                &curve_core::Message::CreatePool {
                    buy_policy: state.buy_policy.clone(),
                    pause_policy: state.pause_policy,
                    early_close_policy: state.early_close_policy,
                    ending_policy: state.ending_policy,
                    creator_fee_bps: state.creator_fee_bps,
                    creator_fee_recipient: state.creator_fee_recipient,
                    per_block_token_limit: state.per_block_token_limit,
                    namespace: state.namespace,
                    token0_definition_id: state.token_definition_id,
                    token1_definition_id: state.collateral_definition_id,
                    allowed_input_token: match state.trade_mode {
                        TradeMode::BuyOnly => Some(1),
                        TradeMode::BuyAndSell => None,
                    },
                    token0_amount: state.sale_reserve,
                    token1_amount: 0,
                    virtual_reserve0: state.virtual_token_reserve,
                    virtual_reserve1: state.virtual_collateral_reserve,
                    close_timestamp: state.end_timestamp,
                    close_on_depletion: match state.ending_policy {
                        EndingPolicy::Scheduled => None,
                        _ => Some(0),
                    },
                    factory_seed: *factory_seed.as_bytes(),
                },
            )
            .with_pda_seeds([factory_seed]),
        ));
    }
    if state.creation_stage != CreationStage::Minted {
        return Err(Error::StaleStage);
    }
    if mint_balance != state.total_supply
        || inventory != 0
        || escrow != 0
        || ata_balance(&values[4], definition)? != 0
    {
        return Err(Error::InvalidCustody);
    }
    state.creation_stage = CreationStage::Allocated;
    let seed = compute_mint_seed(state.namespace, state.launch_salt);
    let mint = AccountId::for_public_pda(&input.receiver.program_account_id, &seed);
    let mut response = state.response();
    for (recipient, amount) in [
        (input.receiver.account_id, state.sale_reserve),
        (state.creator_escrow_id, state.creator_allocation),
    ] {
        if amount != 0 {
            response = response
                .send(ata_transfer(mint, definition, recipient, amount).with_pda_seeds([seed]));
        }
    }
    Ok(response)
}
