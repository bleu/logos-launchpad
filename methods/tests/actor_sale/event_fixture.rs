use super::*;

pub(super) fn event_selector(name: &str) -> [u8; 8] {
    use risc0_zkvm::sha::{Impl, Sha256 as _};
    Impl::hash_bytes(name.as_bytes()).as_bytes()[..8]
        .try_into()
        .unwrap()
}

pub(super) fn pool_subject(pool: AccountId) -> EventSubjectV1 {
    EventSubjectV1::Pool {
        pool: *pool.value(),
    }
}

pub(super) fn launch_subject(factory: AccountId, pool: AccountId) -> EventSubjectV1 {
    EventSubjectV1::Launch {
        factory: *factory.value(),
        pool: *pool.value(),
    }
}

pub(super) fn sale_events(
    events: &[TransactionEvent],
    program: AccountId,
    subject: EventSubjectV1,
) -> Vec<SaleEventV1> {
    events
        .iter()
        .filter(|event| {
            event.account_id == program
                && event.event.selector == event_selector(SaleEventV1::SELECTOR_NAME)
        })
        .map(|event| borsh::from_slice::<SaleEventV1>(&event.event.data).unwrap())
        .filter(|event| event.subject == subject)
        .inspect(|event| {
            assert_eq!(event.version, SaleEventV1::VERSION);
            assert_eq!(event.namespace, *NAMESPACE.value());
        })
        .collect()
}

pub(super) fn sale_event_kinds(
    events: &[TransactionEvent],
    program: AccountId,
    subject: EventSubjectV1,
) -> Vec<SaleEventKindV1> {
    sale_events(events, program, subject)
        .into_iter()
        .map(|event| event.kind)
        .collect()
}

fn expected_lbp_settlement_events(
    initial: &lbp_core::PoolAccount,
    creator: AccountId,
    treasury: AccountId,
    adapter: Option<AccountId>,
) -> Vec<SaleEventKindV1> {
    let mut events = vec![];
    if !initial.closure_observed {
        let (reason, bounds) = if matches!(
            initial.ending_policy,
            lbp_core::EndingPolicy::Depletion | lbp_core::EndingPolicy::Either
        ) && initial.remaining_inventory == 0
        {
            (
                ClosureReasonV1::Depleted {
                    definition: *initial.token_definition_id.value(),
                },
                EventTimeBoundsV1 {
                    at_least: None,
                    before: None,
                },
            )
        } else {
            let end = initial.end_timestamp.unwrap();
            (
                ClosureReasonV1::ScheduledEnd { timestamp: end },
                EventTimeBoundsV1 {
                    at_least: Some(end),
                    before: None,
                },
            )
        };
        events.push(SaleEventKindV1::Closed {
            reason,
            inclusion_bounds: bounds,
        });
    }
    if initial.accrued_fees != 0 {
        events.push(SaleEventKindV1::FeesCollected {
            definition: *COLLATERAL.value(),
            treasury: *treasury.value(),
            liability_discharged: initial.accrued_fees,
            tokens_transferred: if treasury
                == lbp_core::compute_pool_pda(
                    initial.namespace,
                    LBP,
                    initial.token_definition_id,
                    COLLATERAL,
                    initial.factory_owner,
                ) {
                0
            } else {
                initial.accrued_fees
            },
        });
    }
    if initial.accrued_creator_fees != 0 {
        events.push(SaleEventKindV1::CreatorFeesCollected {
            definition: COLLATERAL.to_bytes(),
            recipient: initial.creator_fee_recipient.to_bytes(),
            amount: initial.accrued_creator_fees,
        });
    }
    let route = if adapter.is_some() {
        SettlementRouteV1::Graduation
    } else {
        SettlementRouteV1::Manual
    };
    let adapter_launch = if adapter.is_some() {
        initial.remaining_inventory * u128::from(initial.graduation_policy.launch_bps) / 10_000
    } else {
        0
    };
    let adapter_collateral = if adapter.is_some() {
        initial.recorded_collateral * u128::from(initial.graduation_policy.collateral_bps) / 10_000
    } else {
        0
    };
    for (definition, amount, recipient, purpose) in [
        (
            initial.token_definition_id,
            initial.remaining_inventory - adapter_launch,
            creator,
            PayoutPurposeV1::CreatorLaunch,
        ),
        (
            COLLATERAL,
            initial.recorded_collateral - adapter_collateral,
            creator,
            PayoutPurposeV1::CreatorProceeds,
        ),
        (
            initial.token_definition_id,
            adapter_launch,
            adapter.unwrap_or(creator),
            PayoutPurposeV1::AdapterLaunch,
        ),
        (
            COLLATERAL,
            adapter_collateral,
            adapter.unwrap_or(creator),
            PayoutPurposeV1::AdapterCollateral,
        ),
    ] {
        if amount != 0 {
            events.push(SaleEventKindV1::Settlement {
                step: SettlementStepV1::Payout,
                route: Some(route),
                effects: vec![SettlementEffectV1::Payout {
                    definition: *definition.value(),
                    recipient: *recipient.value(),
                    purpose,
                    liability_discharged: amount,
                    tokens_transferred: amount,
                }],
            });
        }
    }
    events.push(SaleEventKindV1::Settlement {
        step: SettlementStepV1::Completed,
        route: Some(route),
        effects: vec![],
    });
    events
}

pub(super) fn assert_lbp_settlement_events(
    events: &[TransactionEvent],
    pool: AccountId,
    initial: &lbp_core::PoolAccount,
    creator: AccountId,
    treasury: AccountId,
    adapter: Option<AccountId>,
) {
    let decoded = sale_events(events, LBP, pool_subject(pool));
    let engine = if matches!(initial.mode, lbp_core::PoolMode::Weighted { .. }) {
        PricingEngineV1::Weighted
    } else {
        PricingEngineV1::FixedPrice
    };
    assert!(decoded.iter().all(|event| event.engine == engine));
    assert_eq!(
        decoded
            .into_iter()
            .map(|event| event.kind)
            .collect::<Vec<_>>(),
        expected_lbp_settlement_events(initial, creator, treasury, adapter)
    );
}

pub(super) fn assert_lbp_graduated_event(
    events: &[TransactionEvent],
    env: &FixedFactoryEnv,
    weighted: bool,
    initial: &lbp_core::PoolAccount,
) {
    let launch_tokens =
        initial.remaining_inventory * u128::from(initial.graduation_policy.launch_bps) / 10_000;
    let collateral =
        initial.recorded_collateral * u128::from(initial.graduation_policy.collateral_bps) / 10_000;
    let decoded = sale_events(events, FACTORY, launch_subject(env.factory, env.pool));
    assert!(decoded.iter().all(|event| event.engine
        == if weighted {
            PricingEngineV1::Weighted
        } else {
            PricingEngineV1::FixedPrice
        }));
    assert_eq!(
        decoded
            .into_iter()
            .map(|event| event.kind)
            .collect::<Vec<_>>(),
        vec![SaleEventKindV1::Graduated {
            adapter_program: *LBP_HOOK_PROGRAM.value(),
            adapter_custody: *lbp_adapter(env).account_id.value(),
            launch_tokens,
            collateral,
        }]
    );
    let relevant: Vec<_> = events
        .iter()
        .filter(|event| event.event.selector == event_selector(SaleEventV1::SELECTOR_NAME))
        .collect();
    assert_eq!(relevant.last().unwrap().account_id, FACTORY);
    assert!(matches!(
        borsh::from_slice::<SaleEventV1>(&relevant.last().unwrap().event.data)
            .unwrap()
            .kind,
        SaleEventKindV1::Graduated { .. }
    ));
}

pub(super) fn curve_event_env(end: Option<u64>) -> FixedFactoryEnv {
    let ending_policy = if end.is_some() {
        curve_core::EndingPolicy::Either
    } else {
        curve_core::EndingPolicy::Depletion
    };
    curve_event_env_with_terms(ending_policy, end, 0)
}

pub(super) fn curve_event_env_with_terms(
    ending_policy: curve_core::EndingPolicy,
    end_timestamp: Option<u64>,
    creator_fee_bps: u16,
) -> FixedFactoryEnv {
    let mut env = curve_factory_fixture([24; 32]);
    let creator = env.creator();
    let create = factory_core::Message::CreateFactoryPool {
        buy_policy: curve_core::BuyPolicy::Open,
        pause_policy: curve_core::PausePolicy::AuthorityControlled,
        early_close_policy: curve_core::EarlyClosePolicy::Disabled,
        ending_policy,
        trade_mode: 1,
        creator_fee_bps,
        creator_fee_recipient: CREATOR_FEE_RECIPIENT,
        per_block_token_limit: None,
        graduation_hook_program_id: None,
        graduation_hook_configuration: vec![],
        namespace: NAMESPACE,
        launch_salt: env.salt,
        name: "Curve".into(),
        uri: "https://example.test/curve".into(),
        sale_reserve: 4_000,
        graduation_reserve: 0,
        graduation_policy: factory_core::GraduationPolicy::default(),
        creator_allocation: 0,
        virtual_token_reserve: 10_000,
        virtual_collateral_reserve: 1_000,
        end_timestamp,
        curve_program_id: CURVE,
        collateral_definition_id: COLLATERAL,
        creator,
        now: 0,
    };
    env.execute(create, 0).unwrap();
    if creator_fee_bps != 0 {
        env.actors.push(holding(CREATOR_FEE_RECIPIENT, COLLATERAL));
    }
    env.state = fixed_config(env.state, 1_000, TREASURY, false).with_public_accounts([
        token_holding(creator, env.launch, 0),
        token_holding(creator, COLLATERAL, 2_000),
    ]);
    env
}

pub(super) fn curve_execute_events_at(
    state: &mut V03State,
    pool: AccountId,
    key: &PublicAccountSecret,
    instruction: CurveMessage,
    timestamp: u64,
) -> Result<Vec<TransactionEvent>, lee::error::LeeError> {
    let trader = public_account_id(key);
    let saved = PoolAccount::decode(state.get_account_by_id(pool).data.actor_state(CURVE)).unwrap();
    let launch = saved.token0_definition_id;
    let collect = matches!(instruction, CurveMessage::CollectFees);
    let mut actors = vec![
        Actor::new(trader, CURVE),
        Actor::new(pool, CURVE),
        ata_actor(ATA_PROGRAM_ACCOUNT_ID),
        token_actor(launch),
        token_actor(COLLATERAL),
        Actor::new(curve_core::compute_config_pda(NAMESPACE, CURVE), CURVE),
        clock_core::clock_actor(),
    ];
    for account in [trader, pool, TREASURY, NEXT_TREASURY] {
        actors.extend([
            ata_actor(account),
            holding(account, launch),
            holding(account, COLLATERAL),
        ]);
    }
    if collect && saved.pool.creator_fees_accrued != 0 {
        actors.push(holding(saved.creator_fee_recipient, COLLATERAL));
    }
    let nonces = if collect {
        BTreeMap::new()
    } else {
        BTreeMap::from([(trader, state.get_account_by_id(trader).nonce)])
    };
    let trade_grants = [Actor::new(trader, CURVE), ata_actor(trader)];
    let instruction = if collect {
        instruction
    } else {
        CurveMessage::Execute {
            pool,
            instruction: Box::new(instruction),
        }
    };
    let mut message = Message::try_new(
        Actor::new(if collect { pool } else { trader }, CURVE),
        declarations(actors, if collect { &[] } else { &trade_grants }),
        nonces,
        instruction,
    )
    .unwrap();
    message.admission_evidence = vec![lee::PublicAccountEvidence::Pda {
        program: CURVE,
        seed: curve_core::compute_pool_pda_seed(NAMESPACE, launch, COLLATERAL, saved.owner),
    }];
    for account in [trader, pool, TREASURY, NEXT_TREASURY] {
        for definition in [launch, COLLATERAL] {
            message
                .admission_evidence
                .push(holding_evidence(account, definition));
        }
    }
    if collect && saved.pool.creator_fees_accrued != 0 {
        message
            .admission_evidence
            .push(holding_evidence(saved.creator_fee_recipient, COLLATERAL));
    }
    let keys = [key];
    let witnesses = test_witnesses(&message, if collect { &[] } else { &keys });
    state.transition_from_public_transaction(
        &PublicTransaction::new(message, witnesses),
        1,
        timestamp,
    )
}

pub(super) fn assert_capped_buy(events: &[TransactionEvent], program: AccountId, pool: AccountId) {
    assert!(matches!(
        sale_event_kinds(events, program, pool_subject(pool)).as_slice(),
        [SaleEventKindV1::Trade {
            amount_in: 20_000,
            pricing_input: 2,
            fee_bps: 9_223,
            fee_amount: 18_446,
            creator_fee_bps: 776,
            creator_fee: 1_552,
            ..
        }]
    ));
}

pub(super) fn assert_fee_collection(
    state: &V03State,
    events: &[TransactionEvent],
    program: AccountId,
    pool: AccountId,
    protocol: u128,
    creator: u128,
) {
    assert_eq!(balance(state, TREASURY, COLLATERAL), protocol);
    assert_eq!(balance(state, CREATOR_FEE_RECIPIENT, COLLATERAL), creator);
    assert_eq!(
        sale_event_kinds(events, program, pool_subject(pool)),
        vec![
            SaleEventKindV1::FeesCollected {
                definition: COLLATERAL.to_bytes(),
                treasury: TREASURY.to_bytes(),
                liability_discharged: protocol,
                tokens_transferred: protocol,
            },
            SaleEventKindV1::CreatorFeesCollected {
                definition: COLLATERAL.to_bytes(),
                recipient: CREATOR_FEE_RECIPIENT.to_bytes(),
                amount: creator,
            }
        ]
    );
}
