//! Creator allocation and manual settlement for curve sales.
use super::*;

fn curve_payouts(
    state: &FactoryState,
    factory: Actor,
    mut response: Response,
    creator: AccountId,
    amounts: SettlementAmounts,
) -> Response {
    let mut effects = vec![];
    for (definition, amount, purpose) in [
        (
            state.token_definition_id,
            amounts.launch_tokens,
            PayoutPurposeV1::CreatorLaunch,
        ),
        (
            state.collateral_definition_id,
            amounts.collateral,
            PayoutPurposeV1::CreatorProceeds,
        ),
    ] {
        if amount != 0 {
            if creator != factory.account_id {
                response = transfer_from_pda(
                    response,
                    factory.account_id,
                    compute_factory_seed(state.namespace, state.launch_salt),
                    definition,
                    creator,
                    amount,
                );
            }
            effects.push(SettlementEffectV1::Payout {
                definition: *definition.value(),
                recipient: *creator.value(),
                purpose,
                liability_discharged: amount,
                tokens_transferred: if creator == factory.account_id {
                    0
                } else {
                    amount
                },
            });
        }
    }
    response.event(state.event(
        factory.account_id,
        SaleEventKindV1::Settlement {
            step: SettlementStepV1::Payout,
            route: Some(SettlementRouteV1::Manual),
            effects,
        },
    ))
}

pub(crate) fn begin_claim(input: &ReceiveInput, command: Message) -> Result<Response, Error> {
    let mut state = FactoryState::decode(&input.pre_state)?;
    state.validate(input.receiver)?;
    if state.creation_stage != CreationStage::Active {
        return Err(Error::CreationPending);
    }
    if state.creator_allocation_claimed {
        return Err(Error::AlreadyClaimed);
    }
    let Message::ClaimCreatorAllocation { creator, .. } = command else {
        return Err(Error::InvalidMessage);
    };
    let mut reads = vec![Read::new(
        Actor::new(state.pool_id, state.curve_program_id),
        &curve_core::Message::ReadState,
    )];
    if state.creator_allocation != 0 {
        reads.push(ata_read(state.creator_escrow_id, state.token_definition_id));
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

pub(crate) fn begin_settlement(input: &ReceiveInput, command: Message) -> Result<Response, Error> {
    let mut state = FactoryState::decode(&input.pre_state)?;
    state.validate(input.receiver)?;
    if state.creation_stage != CreationStage::Active {
        return Err(Error::CreationPending);
    }
    let Message::WithdrawFactoryProceeds { creator, .. } = command else {
        return Err(Error::InvalidMessage);
    };
    if creator == AccountId::default() {
        return Err(Error::Unauthorized);
    }
    state.settlement_stage.progress().ensure_available()?;
    state.pending = Some(Pending {
        command,
        proof: true,
        reads: vec![
            Read::new(
                Actor::new(state.pool_id, state.curve_program_id),
                &curve_core::Message::ReadState,
            ),
            ata_read(input.receiver.account_id, state.token_definition_id),
            ata_read(input.receiver.account_id, state.collateral_definition_id),
        ],
        values: vec![],
    });
    let response = state.response().send(create_holding(
        input.receiver.account_id,
        state.collateral_definition_id,
    ));
    Ok(response.send(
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

pub(super) fn finish_claim(
    input: &ReceiveInput,
    mut state: FactoryState,
    creator: AccountId,
    values: &[Vec<u8>],
) -> Result<Response, Error> {
    let saved = curve_core::PoolAccount::decode(&values[0]).map_err(|_| Error::InvalidState)?;
    validate_pool(&state, input.receiver, &saved)?;
    if !saved.funded {
        return Err(Error::CreationPending);
    }
    let expiry = saved
        .pool
        .ending_decision()
        .map_err(|_| Error::NotClosed)?
        .inclusion_bounds()
        .at_least;
    if state.creator_allocation != 0
        && ata_balance(&values[1], state.token_definition_id)? < state.creator_allocation
    {
        return Err(Error::InvalidCustody);
    }
    state.creator_allocation_claimed = true;
    let response = curve_core::with_time_bounds(state.response(), expiry, None)
        .map_err(|_| Error::InvalidTerms)?;
    let response = if creator == state.creator_escrow_id {
        response
    } else {
        transfer_from_pda(
            response,
            state.creator_escrow_id,
            compute_escrow_seed(state.namespace, state.launch_salt),
            state.token_definition_id,
            creator,
            state.creator_allocation,
        )
    };
    Ok(state.allocation_event(response, input.receiver.account_id, creator))
}

pub(super) fn finish_payout(
    input: &ReceiveInput,
    mut state: FactoryState,
    creator: AccountId,
    now: u64,
    values: &[Vec<u8>],
) -> Result<Response, Error> {
    let saved = curve_core::PoolAccount::decode(&values[0]).map_err(|_| Error::InvalidState)?;
    validate_pool(&state, input.receiver, &saved)?;
    if !saved.funded {
        return Err(Error::CreationPending);
    }
    let expiry = saved
        .pool
        .ending_decision()
        .map_err(|_| Error::NotClosed)?
        .inclusion_bounds()
        .at_least;
    let launch_balance = ata_balance(&values[1], state.token_definition_id)?;
    let collateral_balance = ata_balance(&values[2], state.collateral_definition_id)?;
    let (unsold, collateral_due) = match state.settlement_stage {
        SettlementStage::Unstarted => {
            state.settlement_stage = SettlementStage::Ready;
            return Ok(curve_core::with_time_bounds(state.response(), expiry, None)
                .map_err(|_| Error::InvalidTerms)?
                .event(state.event(
                    input.receiver.account_id,
                    SaleEventKindV1::Settlement {
                        step: SettlementStepV1::Prepared,
                        route: None,
                        effects: vec![],
                    },
                )));
        }
        SettlementStage::Ready => {
            state.settlement_stage = SettlementStage::Withdrawn {
                unsold: saved.pool.real_reserve0,
                collateral_due: saved.pool.real_reserve1,
            };
            return Ok(curve_core::with_time_bounds(state.response(), expiry, None)
                .map_err(|_| Error::InvalidTerms)?
                .send_sync(
                    Actor::new(state.pool_id, state.curve_program_id),
                    &curve_core::Message::WithdrawReserves { now },
                ));
        }
        SettlementStage::Withdrawn {
            unsold,
            collateral_due,
        } => (unsold, collateral_due),
        SettlementStage::Complete => return Err(Error::AlreadySettled),
    };
    if saved.pool.real_reserve0 != 0
        || saved.pool.real_reserve1 != 0
        || launch_balance < unsold
        || collateral_balance < collateral_due
    {
        return Err(Error::InvalidCustody);
    }
    let eligible = SettlementAmounts {
        launch_tokens: unsold,
        collateral: collateral_due,
    };
    state.settlement_stage = SettlementStage::Complete;
    let response = curve_core::with_time_bounds(state.response(), expiry, None)
        .map_err(|_| Error::InvalidTerms)?;
    Ok(
        curve_payouts(&state, input.receiver, response, creator, eligible).event(state.event(
            input.receiver.account_id,
            SaleEventKindV1::Settlement {
                step: SettlementStepV1::Completed,
                route: Some(SettlementRouteV1::Manual),
                effects: vec![],
            },
        )),
    )
}
