use super::*;

pub(super) fn fixed_config(
    state: V03State,
    fee_bps: u16,
    treasury: AccountId,
    frozen: bool,
) -> V03State {
    let config = borsh::to_vec(&(
        *b"LZNSCONF",
        3u16,
        NAMESPACE,
        fee_bps,
        treasury,
        (AccountId::new([13; 32]), frozen),
    ))
    .unwrap();
    curve_core::Config::decode(&config).unwrap();
    state.with_public_accounts([account(
        Actor::new(curve_core::compute_config_pda(NAMESPACE, CURVE), CURVE),
        config,
    )])
}

pub(super) fn fixed_state(buyer: AccountId, end: Option<u64>) -> (V03State, AccountId) {
    let salt = [24; 32];
    let factory = factory_core::compute_factory_pda(NAMESPACE, FACTORY, salt);
    let factory_seed = factory_core::compute_factory_seed(NAMESPACE, salt);
    let pool = lbp_core::compute_pool_pda(NAMESPACE, LBP, LAUNCH, COLLATERAL, factory);
    // Seeded funded state does not test the four setup stages.
    let bytes = borsh::to_vec(&(
        (None::<u128>, None::<u64>, 0u128),
        (
            curve_core::BuyPolicy::Open,
            lbp_core::TradeControl::Unrestricted,
            lbp_core::EarlyCloseControl::Disabled,
            if end.is_some() {
                lbp_core::EndingPolicy::Either
            } else {
                lbp_core::EndingPolicy::Depletion
            },
            lbp_core::TradeMode::BuyOnly,
            0u16,
            lbp_core::PoolMode::FixedPrice,
            true,
            false,
            NAMESPACE,
            CURVE,
            factory,
            FACTORY,
            *factory_seed.as_bytes(),
            LAUNCH,
            COLLATERAL,
        ),
        (
            1_000u128,
            1_000u128,
            0u128,
            lbp_core::FixedPrice {
                collateral_units: 3,
                token_units: 2,
            },
            100u64,
            end,
            lbp_core::CreatorAllocationRelease::AfterEnd,
            0u128,
            0u128,
            lbp_core::SettlementProgress::Unselected,
            None::<(bool, u8)>,
        ),
    ))
    .unwrap();
    lbp_core::PoolAccount::decode(&bytes).unwrap();
    let mut accounts = vec![
        account(Actor::new(pool, LBP), bytes),
        token_definition(LAUNCH, "Launch", 1_007),
        token_definition(COLLATERAL, "Collateral", 10_000),
    ];
    for (owner, definition, balance) in [
        (pool, LAUNCH, 1_007),
        (pool, COLLATERAL, 41),
        (buyer, LAUNCH, 0),
        (buyer, COLLATERAL, 2_000),
        (TREASURY, COLLATERAL, 0),
        (NEXT_TREASURY, COLLATERAL, 0),
    ] {
        accounts.push(token_holding(owner, definition, balance));
    }
    let state = V03State::new()
        .with_zone(TEST_ZONE)
        .with_programs_at(token_ata_programs())
        .with_programs_at(
            [
                (
                    LBP,
                    Program::new(Cow::Borrowed(launchpad_methods::LBP_ELF)).unwrap(),
                ),
                (
                    CURVE,
                    Program::new(Cow::Borrowed(launchpad_methods::CURVE_ELF)).unwrap(),
                ),
                (clock_core::clock_account_id(), programs::clock()),
            ]
            .map(|(address, program)| (address, program, true)),
        )
        .with_public_accounts(accounts);
    (
        clock_state(fixed_config(state, 333, TREASURY, false), 100_000),
        pool,
    )
}

pub(super) fn fixed_pool(state: &V03State, pool: AccountId) -> lbp_core::PoolAccount {
    lbp_core::PoolAccount::decode(state.get_account_by_id(pool).data.actor_state(LBP)).unwrap()
}

pub(super) fn weighted_state(buyer: AccountId) -> (V03State, AccountId) {
    let (state, pool) = fixed_state(buyer, Some(200));
    let mut sale = fixed_pool(&state, pool);
    sale.trade_control = lbp_core::TradeControl::Running;
    sale.ending_policy = lbp_core::EndingPolicy::Scheduled;
    sale.mode = lbp_core::PoolMode::Weighted {
        token_weight_start: lbp_core::WEIGHT_TOTAL / 2,
        token_weight_end: lbp_core::WEIGHT_TOTAL / 2,
        collateral_seed: 100,
        pricing_collateral: 100,
        checkpoint_time: 0,
        checkpoint_token_weight: 0,
    };
    sale.price = lbp_core::FixedPrice {
        collateral_units: 0,
        token_units: 0,
    };
    sale.recorded_collateral = 100;
    let state = state.with_public_accounts([
        account(Actor::new(pool, LBP), borsh::to_vec(&sale).unwrap()),
        // Include surplus. Only the recorded 100 units enter pricing.
        token_holding(pool, COLLATERAL, 141),
    ]);
    (state, pool)
}

pub(super) fn lbp_launch(env: &FixedFactoryEnv) -> factory_core::LbpLaunchState {
    factory_core::LbpLaunchState::decode(
        env.state
            .get_account_by_id(env.factory)
            .data
            .actor_state(FACTORY),
    )
    .unwrap()
}

pub(super) fn lbp_manual_message(weighted: bool, creator: AccountId) -> factory_core::Message {
    if weighted {
        factory_core::Message::WithdrawWeightedProceeds { creator }
    } else {
        factory_core::Message::WithdrawFactoryProceeds { creator, now: 300 }
    }
}

pub(super) fn lbp_allocation_message(weighted: bool, creator: AccountId) -> factory_core::Message {
    if weighted {
        factory_core::Message::ClaimWeightedAllocation { creator }
    } else {
        factory_core::Message::ClaimCreatorAllocation { creator, now: 300 }
    }
}

pub(super) fn lbp_manual_env(weighted: bool, buy: bool) -> FixedFactoryEnv {
    if weighted {
        let (state, factory, pool, launch, escrow, key, actors, salt) =
            weighted_factory_env_with_buy(buy);
        let creator = public_account_id(&key);
        let (_, path) = allowlist_for(pool, creator);
        FixedFactoryEnv {
            state: clock_state(state, 300_000),
            factory,
            pool,
            launch,
            escrow,
            key,
            actors,
            salt,
            path,
        }
    } else {
        let mut env = fixed_factory_env_with_policy(
            Some(300),
            factory_core::CreatorAllocationRelease::AfterEnd,
            curve_core::PausePolicy::AuthorityControlled,
        );
        if buy {
            env.buy(100, 156);
        }
        env.state = clock_state(env.state, 300_000);
        env
    }
}
