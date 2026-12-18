use super::*;

pub(super) struct FixedFactoryEnv {
    pub(super) state: V03State,
    pub(super) factory: AccountId,
    pub(super) pool: AccountId,
    pub(super) launch: AccountId,
    pub(super) escrow: AccountId,
    pub(super) key: PublicAccountSecret,
    pub(super) actors: Vec<Actor>,
    pub(super) salt: [u8; 32],
    pub(super) path: curve_core::MembershipPath,
}

impl FixedFactoryEnv {
    pub(super) fn creator(&self) -> AccountId {
        public_account_id(&self.key)
    }

    pub(super) fn execute(
        &mut self,
        instruction: factory_core::Message,
        timestamp: u64,
    ) -> Result<(), lee::error::LeeError> {
        factory_execute_at(
            &mut self.state,
            self.factory,
            &self.actors,
            &self.key,
            self.salt,
            self.launch,
            self.pool,
            instruction,
            timestamp,
        )
    }

    pub(super) fn execute_events(
        &mut self,
        instruction: factory_core::Message,
        timestamp: u64,
    ) -> Result<Vec<lee_core::program::TransactionEvent>, lee::error::LeeError> {
        factory_execute_events_at(
            &mut self.state,
            self.factory,
            &self.actors,
            &self.key,
            self.salt,
            self.launch,
            self.pool,
            instruction,
            timestamp,
        )
    }

    pub(super) fn set_paused(
        &mut self,
        paused: bool,
        timestamp: u64,
    ) -> Result<Vec<lee_core::program::TransactionEvent>, lee::error::LeeError> {
        let pool = if self.actors.contains(&Actor::new(self.pool, CURVE)) {
            Actor::new(self.pool, CURVE)
        } else {
            Actor::new(self.pool, LBP)
        };
        let key = emergency_key();
        pause_at(
            &mut self.state,
            self.factory,
            pool,
            &key,
            factory_core::Message::SetPaused {
                emergency_authority: public_account_id(&key),
                paused,
            },
            timestamp,
        )
    }

    pub(super) fn buy(&mut self, amount_out: u128, max_amount_in: u128) {
        fixed_execute_at(
            &mut self.state,
            self.pool,
            &self.key,
            lbp_core::Message::BuyExactOutput {
                membership: Some(self.path.clone()),
                amount_out,
                max_amount_in,
                now: 100,
            },
            100_000,
        )
        .unwrap();
    }
}

pub(super) fn fixed_factory_env(
    end: Option<u64>,
    release: factory_core::CreatorAllocationRelease,
) -> FixedFactoryEnv {
    fixed_factory_env_with_ending(
        end,
        release,
        if end.is_some() {
            lbp_core::EndingPolicy::Either
        } else {
            lbp_core::EndingPolicy::Depletion
        },
    )
}

pub(super) fn fixed_factory_env_with_ending(
    end: Option<u64>,
    release: factory_core::CreatorAllocationRelease,
    ending_policy: lbp_core::EndingPolicy,
) -> FixedFactoryEnv {
    fixed_factory_env_with_trade_mode(end, release, ending_policy, lbp_core::TradeMode::BuyOnly)
}

pub(super) fn fixed_factory_env_with_trade_mode(
    end: Option<u64>,
    release: factory_core::CreatorAllocationRelease,
    ending_policy: lbp_core::EndingPolicy,
    trade_mode: lbp_core::TradeMode,
) -> FixedFactoryEnv {
    fixed_factory_env_with_creator_fee(end, release, ending_policy, trade_mode, 0)
}

pub(super) fn fixed_factory_env_with_creator_fee(
    end: Option<u64>,
    release: factory_core::CreatorAllocationRelease,
    ending_policy: lbp_core::EndingPolicy,
    trade_mode: lbp_core::TradeMode,
    creator_fee_bps: u16,
) -> FixedFactoryEnv {
    fixed_factory_env_with_early_close(
        end,
        release,
        ending_policy,
        trade_mode,
        creator_fee_bps,
        curve_core::EarlyClosePolicy::Disabled,
    )
}

pub(super) fn fixed_factory_env_with_early_close(
    end: Option<u64>,
    release: factory_core::CreatorAllocationRelease,
    ending_policy: lbp_core::EndingPolicy,
    trade_mode: lbp_core::TradeMode,
    creator_fee_bps: u16,
    early_close_policy: curve_core::EarlyClosePolicy,
) -> FixedFactoryEnv {
    let key = PublicAccountSecret::new([23; 32]);
    let creator = public_account_id(&key);
    let salt = [24; 32];
    let factory = factory_core::compute_factory_pda(NAMESPACE, FACTORY, salt);
    let launch = LAUNCH;
    let mint = factory_core::compute_mint_pda(NAMESPACE, FACTORY, salt);
    let escrow = factory_core::compute_escrow_pda(NAMESPACE, FACTORY, salt);
    let role = factory_core::compute_creator_role_pda(NAMESPACE, FACTORY, salt);
    let pool = lbp_core::compute_pool_pda(NAMESPACE, LBP, launch, COLLATERAL, factory);
    let (policy, path) = allowlist_for(pool, creator);
    let mut state = fixed_config(
        clock_state(
            V03State::new()
                .with_zone(TEST_ZONE)
                .with_programs_at(token_ata_programs())
                .with_programs_at(
                    [
                        (
                            FACTORY,
                            Program::new(Cow::Borrowed(launchpad_methods::FACTORY_ELF)).unwrap(),
                        ),
                        (
                            LBP,
                            Program::new(Cow::Borrowed(launchpad_methods::LBP_ELF)).unwrap(),
                        ),
                        (
                            CURVE,
                            Program::new(Cow::Borrowed(launchpad_methods::CURVE_ELF)).unwrap(),
                        ),
                        (
                            factory_core::AUTHORITY_PROGRAM_ACCOUNT_ID,
                            Program::new(Cow::Borrowed(lez_compat_methods::COMPAT_AUTHORITY_ELF))
                                .unwrap(),
                        ),
                        (clock_core::clock_account_id(), programs::clock()),
                    ]
                    .map(|(address, program)| (address, program, true)),
                )
                .with_public_accounts(creator_inventory(creator, 1_000))
                .with_public_accounts([
                    token_definition(COLLATERAL, "Collateral", 10_000),
                    token_holding(creator, COLLATERAL, 1_000),
                ]),
            100_000,
        ),
        333,
        TREASURY,
        false,
    );
    let mut actors = vec![
        Actor::new(factory, FACTORY),
        Actor::new(pool, LBP),
        Actor::new(role, factory_core::AUTHORITY_PROGRAM_ACCOUNT_ID),
        Actor::new(creator, factory_core::AUTHORITY_PROGRAM_ACCOUNT_ID),
        Actor::new(curve_core::compute_config_pda(NAMESPACE, CURVE), CURVE),
        ata_actor(ATA_PROGRAM_ACCOUNT_ID),
        token_actor(launch),
        token_actor(COLLATERAL),
        clock_core::clock_actor(),
    ];
    for owner in [factory, mint, escrow, pool, creator, role] {
        actors.extend([
            Actor::new(owner, FACTORY),
            Actor::new(owner, LBP),
            ata_actor(owner),
            holding(owner, launch),
            holding(owner, COLLATERAL),
        ]);
    }
    let transaction = factory_transaction(
        &state,
        factory,
        &actors,
        &key,
        salt,
        launch,
        pool,
        factory_core::Message::CreateFixedPriceLbp {
            inputs: factory_core::FixedPriceInputs {
                per_block_token_limit: None,
                buy_policy: policy.clone(),
                early_close_policy,
                ending_policy,
                trade_mode,
                creator_fee_bps,
                creator_fee_recipient: CREATOR_FEE_RECIPIENT,
                namespace: NAMESPACE,
                launch_salt: salt,
                token_definition_id: launch,
                uri: "https://example.test/fixed".into(),
                sale_inventory: 800,
                creator_allocation: 200,
                price: lbp_core::FixedPrice {
                    collateral_units: 3,
                    token_units: 2,
                },
                start: factory_core::SaleStart::Now { timestamp: 100 },
                end_timestamp: end,
                allocation_release: release,
                namespace_program_id: CURVE,
                lbp_program_id: LBP,
                collateral_definition_id: COLLATERAL,
                creator,
                now: 100,
            },
        },
    );
    let nonce = state.get_account_by_id(creator).nonce;
    let (diff, charge) = lee::ValidatedStateDiff::from_public_transaction_with_cycle_budget(
        &transaction,
        &state,
        1,
        100_000,
        10_000_000,
    )
    .unwrap();
    state.apply_state_diff(diff).unwrap();
    let stored = factory_core::LbpLaunchState::decode(
        state.get_account_by_id(factory).data.actor_state(FACTORY),
    )
    .unwrap();
    assert_eq!(
        stored.creation_stage,
        factory_core::LbpCreationStage::Complete
    );
    assert_eq!(stored.buy_policy, policy);
    assert_eq!(stored.token_definition_id, LAUNCH);
    assert_eq!(stored.deposit, 1_000);
    assert_eq!(stored.total_supply, LAUNCH_SUPPLY);
    assert_eq!(stored.ending_policy, ending_policy);
    assert_eq!(stored.early_close_policy, early_close_policy);
    assert_eq!(stored.creator_fee_bps, creator_fee_bps);
    assert_eq!(stored.creator_fee_recipient, CREATOR_FEE_RECIPIENT);
    let sale = fixed_pool(&state, pool);
    assert!(sale.funded);
    assert_eq!(sale.creator_fee_recipient, CREATOR_FEE_RECIPIENT);
    assert_eq!(
        sale.early_close,
        lbp_core::EarlyCloseControl::new(early_close_policy)
    );
    assert_eq!(sale.factory_owner, factory);
    assert_eq!(sale.factory_program_id, FACTORY);
    assert_eq!(
        sale.factory_seed,
        *factory_core::compute_factory_seed(NAMESPACE, salt).as_bytes()
    );
    assert_eq!(sale.price.collateral_units, 3);
    assert_eq!(sale.price.token_units, 2);
    assert_eq!(sale.recorded_collateral, 0);
    assert_eq!(balance(&state, pool, COLLATERAL), 0);
    assert_eq!(balance(&state, pool, launch), 800);
    assert_eq!(balance(&state, mint, launch), 0);
    assert_eq!(token_supply(&state, launch), LAUNCH_SUPPLY);
    let released = release == factory_core::CreatorAllocationRelease::AfterSetup;
    if released {
        assert_eq!(balance(&state, creator, launch), 200);
    } else {
        assert_eq!(balance(&state, creator, launch), 0);
    }
    assert_eq!(
        balance(&state, escrow, launch),
        if released { 0 } else { 200 }
    );
    assert_eq!(state.get_account_by_id(creator).nonce.0, nonce.0 + 1);
    eprintln!(
        "single public fixed-price setup: {} cycles, {} signed transaction bytes",
        charge.cycles,
        borsh::object_length(&transaction).unwrap()
    );
    if creator_fee_bps != 0 {
        actors.push(holding(CREATOR_FEE_RECIPIENT, COLLATERAL));
    }
    for treasury in [TREASURY, NEXT_TREASURY] {
        actors.push(holding(treasury, COLLATERAL));
        state = state.with_public_accounts([token_holding(treasury, COLLATERAL, 0)]);
    }
    FixedFactoryEnv {
        state,
        factory,
        pool,
        launch,
        escrow,
        key,
        actors,
        salt,
        path,
    }
}

pub(super) fn fixed_settlement_env(end: Option<u64>) -> FixedFactoryEnv {
    let mut env = fixed_factory_env(end, factory_core::CreatorAllocationRelease::AfterEnd);
    env.buy(100, 156);
    for (definition, amount) in [(COLLATERAL, 41), (env.launch, 7)] {
        transfer_tokens(&mut env.state, &env.key, definition, env.pool, amount);
    }
    env
}
