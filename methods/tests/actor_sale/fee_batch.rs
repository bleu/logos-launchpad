use super::*;

#[test]
fn fee_batch_collects_fixed_and_weighted_fees_into_one_treasury_holding() {
    let (state, sales @ [fixed, weighted]) = fixed_and_weighted();
    let mut state = state
        .with_public_accounts([(holding(TREASURY, COLLATERAL).account_id, Account::default())]);
    let launches = sales.map(|(launch, _)| state.get_account_by_id(launch));
    let tx = fee_transaction(&state, &sales, TREASURY);
    let events = state
        .transition_from_public_transaction(&tx, 1, 150_000)
        .unwrap();

    let payouts: Vec<_> = events
        .iter()
        .filter(|event| event.event.selector == event_selector(SaleEventV1::SELECTOR_NAME))
        .map(|event| {
            borsh::from_slice::<SaleEventV1>(&event.event.data)
                .unwrap()
                .subject
        })
        .collect();
    assert_eq!(
        payouts,
        sales.map(|(_, pool)| pool_subject(pool.account_id))
    );
    assert_eq!(
        sales.map(|(launch, _)| state.get_account_by_id(launch)),
        launches
    );
    assert_eq!(balance(&state, TREASURY, COLLATERAL), 7);
    assert_eq!(fixed_pool(&state, fixed.1.account_id).accrued_fees, 0);
    assert_eq!(fixed_pool(&state, weighted.1.account_id).accrued_fees, 0);
}

#[test]
fn fee_batch_collects_from_all_three_pricing_engines() {
    let (mut state, [fixed, weighted]) = fixed_and_weighted();
    let curve = curve_factory_env_with_fee(
        false,
        vec![],
        factory_core::GraduationPolicy::default(),
        launchpad_methods::GRADUATION_FAULT_ADAPTER_ELF,
        0,
        [26; 32],
        100,
        curve_core::EarlyClosePolicy::Disabled,
    );
    state = state.with_public_accounts(
        [
            curve.factory,
            curve.pool,
            holding(curve.pool, COLLATERAL).account_id,
        ]
        .map(|id| (id, curve.state.get_account_by_id(id))),
    );
    let curve_sale = (curve.factory, Actor::new(curve.pool, CURVE));
    let tx = fee_transaction(&state, &[fixed, weighted, curve_sale], TREASURY);
    let (diff, charge) = lee::ValidatedStateDiff::from_public_transaction_with_cycle_budget(
        &tx, &state, 1, 150_000, 10_000_000,
    )
    .unwrap();
    assert!(charge.cycles > 0);
    assert!(borsh::object_length(&tx).unwrap() <= 1_000_000);
    state.apply_state_diff(diff).unwrap();

    assert_eq!(balance(&state, TREASURY, COLLATERAL), 9);
    assert_eq!(fixed_pool(&state, fixed.1.account_id).accrued_fees, 0);
    assert_eq!(fixed_pool(&state, weighted.1.account_id).accrued_fees, 0);
    let account = state.get_account_by_id(curve.pool);
    let pool = PoolAccount::decode(account.data.actor_state(CURVE)).unwrap();
    assert_eq!(pool.pool.fees_accrued, 0);
}

#[test]
fn fee_batch_uses_the_current_treasury_for_fees_already_accrued() {
    let (mut state, sales) = fixed_and_weighted();
    let stale = fee_transaction(&state, &sales, TREASURY);
    let next_treasury = AccountId::new([29; 32]);
    let next_holding = holding(next_treasury, COLLATERAL);
    state = fixed_config(state, 100, next_treasury, true);
    assert!(
        state
            .get_account_by_id_ref(next_holding.account_id)
            .is_none()
    );

    assert!(
        state
            .transition_from_public_transaction(&stale, 1, 150_000)
            .is_err()
    );
    assert_eq!(balance(&state, TREASURY, COLLATERAL), 0);
    assert!(
        state
            .get_account_by_id_ref(next_holding.account_id)
            .is_none()
    );
    assert_eq!(fixed_pool(&state, sales[0].1.account_id).accrued_fees, 6);
    assert_eq!(fixed_pool(&state, sales[1].1.account_id).accrued_fees, 1);

    let current = fee_transaction(&state, &sales, next_treasury);
    state
        .transition_from_public_transaction(&current, 1, 150_000)
        .unwrap();
    assert_eq!(balance(&state, TREASURY, COLLATERAL), 0);
    assert_eq!(balance(&state, next_treasury, COLLATERAL), 7);
}

#[test]
fn fee_batch_accepts_zero_fees_without_paying_twice() {
    let (mut state, sales) = fixed_and_weighted();
    let singleton = fee_transaction(&state, &sales[..1], TREASURY);
    state
        .transition_from_public_transaction(&singleton, 1, 150_000)
        .unwrap();
    assert_eq!(balance(&state, TREASURY, COLLATERAL), 6);

    for _ in 0..2 {
        let batch = fee_transaction(&state, &sales, TREASURY);
        state
            .transition_from_public_transaction(&batch, 1, 150_000)
            .unwrap();
        assert_eq!(balance(&state, TREASURY, COLLATERAL), 7);
    }
}

#[test]
fn fee_batch_rejects_a_pool_with_different_sale_terms() {
    let (state, sales) = fixed_and_weighted();
    let pool_actor = sales[1].1;
    let mut pool = fixed_pool(&state, pool_actor.account_id);
    pool.price.collateral_units += 1;
    let mut state =
        state.with_public_accounts([account(pool_actor, borsh::to_vec(&pool).unwrap())]);
    let tx = fee_transaction(&state, &sales, TREASURY);
    let error = state
        .transition_from_public_transaction(&tx, 1, 150_000)
        .unwrap_err();

    assert!(
        error
            .to_string()
            .contains("factory operation failed: InvalidState"),
        "{error}"
    );
    assert_eq!(balance(&state, TREASURY, COLLATERAL), 0);
    assert_eq!(fixed_pool(&state, sales[0].1.account_id).accrued_fees, 6);
}

#[test]
fn fee_batch_rejects_a_duplicate_launch() {
    let (mut state, [fixed, weighted]) = fixed_and_weighted();
    let tx = fee_transaction(&state, &[fixed, weighted, fixed], TREASURY);
    let result = state.transition_from_public_transaction(&tx, 1, 150_000);

    assert!(
        result
            .unwrap_err()
            .to_string()
            .contains("DuplicateFeeCollectionSale")
    );
    assert_eq!(balance(&state, TREASURY, COLLATERAL), 0);
}

#[test]
fn fee_batch_rejects_more_than_the_sale_limit() {
    let (mut state, [fixed, weighted]) = fixed_and_weighted();
    let mut sales = vec![fixed, weighted];
    for byte in 30..30 + factory_core::MAX_FEE_COLLECTION_SALES - 1 {
        sales.push((AccountId::new([byte as u8; 32]), fixed.1));
    }
    let tx = fee_transaction(&state, &sales, TREASURY);
    let result = state.transition_from_public_transaction(&tx, 1, 150_000);

    assert!(
        result
            .unwrap_err()
            .to_string()
            .contains("TooManyFeeCollectionSales")
    );
    assert_eq!(balance(&state, TREASURY, COLLATERAL), 0);
}

#[test]
fn fee_batch_rolls_back_an_earlier_payout_if_a_later_vault_is_underfunded() {
    let (state, [fixed, weighted]) = fixed_and_weighted();
    let mut state =
        state.with_public_accounts([token_holding(weighted.1.account_id, COLLATERAL, 0)]);
    let tracked = [
        fixed.0,
        weighted.0,
        fixed.1.account_id,
        weighted.1.account_id,
        holding(fixed.1.account_id, COLLATERAL).account_id,
        holding(TREASURY, COLLATERAL).account_id,
    ];
    let before = tracked.map(|id| state.get_account_by_id(id));
    let tx = fee_transaction(&state, &[fixed, weighted], TREASURY);
    let result = state.transition_from_public_transaction(&tx, 1, 150_000);

    let error = result.unwrap_err().to_string();
    assert!(error.contains("Underfunded"), "{error}");
    assert_eq!(tracked.map(|id| state.get_account_by_id(id)), before);
}

fn fee_payer_key() -> PublicAccountSecret {
    PublicAccountSecret::new([42; 32])
}

fn fixed_and_weighted() -> (V03State, [(AccountId, Actor); 2]) {
    let mut fixed = fixed_factory_env(Some(300), factory_core::CreatorAllocationRelease::AfterEnd);
    fixed.buy(100, 156);
    let (weighted, launch, pool, ..) = weighted_factory_env_with_salt(
        true,
        None,
        lbp_core::TradeMode::BuyOnly,
        0,
        factory_core::GraduationPolicy::default(),
        0,
        [25; 32],
        curve_core::EarlyClosePolicy::Disabled,
    );
    let payer = public_account_id(&fee_payer_key());
    let state = fixed.state.with_public_accounts(
        [launch, pool, holding(pool, COLLATERAL).account_id]
            .map(|id| (id, weighted.get_account_by_id(id)))
            .into_iter()
            .chain([(payer, Account::default())]),
    );
    (
        state,
        [
            (fixed.factory, Actor::new(fixed.pool, LBP)),
            (launch, Actor::new(pool, LBP)),
        ],
    )
}

fn fee_transaction(
    state: &V03State,
    sales: &[(AccountId, Actor)],
    treasury: AccountId,
) -> PublicTransaction {
    let payer_key = fee_payer_key();
    let payer = public_account_id(&payer_key);
    let root = Actor::new(sales[0].0, FACTORY);
    let mut actors = vec![
        Actor::new(curve_core::compute_config_pda(NAMESPACE, CURVE), CURVE),
        holding(treasury, COLLATERAL),
        ata_actor(ATA_PROGRAM_ACCOUNT_ID),
        token_actor(COLLATERAL),
    ];
    for &(sale, pool) in sales {
        for actor in [
            Actor::new(sale, FACTORY),
            pool,
            ata_actor(pool.account_id),
            holding(pool.account_id, COLLATERAL),
        ] {
            if !actors.contains(&actor) {
                actors.push(actor);
            }
        }
    }
    let mut message = Message::try_new(
        root,
        declarations(actors, &[]),
        BTreeMap::from([(payer, state.get_account_by_id(payer).nonce)]),
        factory_core::Message::CollectFees {
            namespace: NAMESPACE,
            namespace_program: CURVE,
            sales: sales.iter().map(|&(sale, _)| sale).collect(),
        },
    )
    .unwrap();
    message
        .admission_evidence
        .push(holding_evidence(treasury, COLLATERAL));
    let witnesses = test_witnesses(&message, &[&payer_key]);
    PublicTransaction::new(message, witnesses)
}
