use crate::fixture::{
    CURVE, FACTORY, FactoryFixture, SALT, balance, declare, declare_mentions, execute_at,
    factory_fixture_with_supply, guest, holding, id, invocation_evidence, key, transfer_tokens,
};
use factory_core::{
    CreationStage, GraduationPolicy, LbpCreationStage, LbpLaunchState, Message as FactoryMessage,
};
use launchpad_client::{
    CreateSaleRequest, ExactInputTradeTerms, FactorySale, LbpSale, PublicInvocation,
    build_create_fixed_price_invocation, build_create_sale_invocation,
    build_create_weighted_invocation, build_weighted_buy_with_collateral_invocation,
};
use lee::{
    AccountId, PublicTransaction, V03State,
    public_transaction::Message,
    test_utils::{TestSigner, witness_for_zone},
};
use lee_core::signing_key::signature_program_id;
use std::collections::BTreeMap;

#[path = "atomic_creation/upstream_token.rs"]
pub(crate) mod upstream_token;

const LBP: AccountId = AccountId::new([14; 32]);
const CYCLE_BUDGET: u64 = 10_000_000;

fn signed_create<I: borsh::BorshSerialize>(
    state: &V03State,
    signer: &TestSigner,
    call: &PublicInvocation<I>,
) -> PublicTransaction {
    let creator = id(signer);
    assert_eq!(call.required_signers().collect::<Vec<_>>(), [creator]);
    let mentions = call.account_mentions();
    let evidence = invocation_evidence(state, &mentions);
    let nonce = state.get_account_by_id(creator).nonce;
    let message = Message::new(
        call.destination,
        call.message_bytes().unwrap(),
        declare_mentions(&mentions),
        BTreeMap::from([(creator, nonce)]),
        Some(lee::FeeDeclaration::new(
            creator,
            CYCLE_BUDGET,
            0,
            100_000_000,
        )),
        evidence,
    );
    let witnesses = witness_for_zone(&message, &state.zone(), &[signer]);
    PublicTransaction::new(message, witnesses)
}

fn meter_create(
    state: &V03State,
    transaction: &PublicTransaction,
    timestamp_ms: u64,
) -> (lee::ExecutionCharge, lee::ValidatedStateDiff) {
    let (charge, diff) = lee::ValidatedStateDiff::from_public_transaction_metered(
        transaction,
        state,
        1,
        timestamp_ms,
        CYCLE_BUDGET,
    );
    (
        charge,
        diff.expect("signed creation must return an applicable diff"),
    )
}

fn execute_create<I: borsh::BorshSerialize>(
    state: &mut V03State,
    signer: &TestSigner,
    call: &PublicInvocation<I>,
    timestamp_ms: u64,
) -> u64 {
    let creator = id(signer);
    let nonce = state.get_account_by_id(creator).nonce;
    let transaction = signed_create(state, signer, call);
    let (charge, diff) = meter_create(state, &transaction, timestamp_ms);
    assert!(
        charge.revert.is_none(),
        "create reverted: {:?}",
        charge.revert
    );
    state.apply_state_diff(diff).unwrap();
    assert_eq!(state.get_account_by_id(creator).nonce.0, nonce.0 + 1);
    charge.cycles
}

fn assert_create_reverts(
    state: &mut V03State,
    signer: &TestSigner,
    call: &PublicInvocation<FactoryMessage>,
    timestamp_ms: u64,
    reason: &str,
) {
    let transaction = signed_create(state, signer, call);
    let (charge, diff) = meter_create(state, &transaction, timestamp_ms);
    assert!(
        matches!(&charge.revert, Some(message) if message.contains(reason)),
        "expected {reason}, got {:?}",
        charge.revert
    );
    let creator = id(signer);
    let mut signer_account = state.get_account_by_id(creator);
    signer_account.nonce.0 += 1;
    let next_key = signer.key_state(signer_account.nonce);
    let signer_account = signer_account.with_actor_state(signature_program_id(), next_key.encode());
    let expected = state
        .clone()
        .with_public_accounts([(creator, signer_account)]);
    assert!(state.apply_state_diff(diff).unwrap().is_empty());
    assert!(
        *state == expected,
        "reverted creation changed more than the signer's nonce and key"
    );
}

fn lbp_sale(fixture: &FactoryFixture) -> LbpSale {
    LbpSale {
        namespace: fixture.namespace,
        namespace_program_id: CURVE,
        factory_program_id: FACTORY,
        lbp_program_id: LBP,
        launch_salt: SALT,
        token_definition: fixture.definition,
        collateral_definition: fixture.collateral,
    }
}

fn lbp_pool(fixture: &FactoryFixture) -> AccountId {
    lbp_core::compute_pool_pda(
        fixture.namespace,
        LBP,
        fixture.definition,
        fixture.collateral,
        fixture.factory,
    )
}

fn curve_request() -> CreateSaleRequest {
    CreateSaleRequest {
        buy_policy: curve_core::BuyPolicy::Open,
        pause_policy: curve_core::PausePolicy::Disabled,
        early_close_policy: curve_core::EarlyClosePolicy::Disabled,
        ending_policy: curve_core::EndingPolicy::Either,
        trade_mode: factory_core::TradeMode::BuyAndSell,
        sell_fee_bps: 777,
        per_block_token_limit: None,
        graduation_hook: None,
        uri: "https://example.test/curve".into(),
        sale_reserve: 800,
        graduation_reserve: 100,
        graduation_policy: GraduationPolicy::default(),
        creator_allocation: 200,
        virtual_token_reserve: 2_000,
        virtual_collateral_reserve: 100,
        end_timestamp: Some(4),
        now: 1,
    }
}

#[test]
#[ignore = "requires fresh application, Role Authority, Token/ATA and clock ELFs"]
fn sdk_curve_create_funds_the_canonical_sale() {
    let mut fixture = factory_fixture_with_supply(1_200);
    let signer = key(48);
    let creator = id(&signer);
    let sale = fixture.sale();
    let request = curve_request();
    let call = build_create_sale_invocation(sale, creator, request.clone()).unwrap();
    let cycles = execute_create(
        &mut fixture.state,
        &signer,
        &call,
        fixture.inclusion_timestamp_ms,
    );
    let state = &fixture.state;
    let launch = factory_core::FactoryState::decode(
        state
            .get_account_by_id(fixture.factory)
            .data
            .actor_state(FACTORY),
    )
    .unwrap();
    assert_eq!(launch.creation_stage, CreationStage::Active);
    assert_eq!(launch.token_definition_id, fixture.definition);
    assert_eq!(launch.total_supply, 1_200);
    assert_eq!(launch.mint_authority, None);
    assert_eq!(launch.deposit, 1_100);
    assert_eq!(balance(state, creator, fixture.definition), 100);
    let pool = curve_core::PoolAccount::decode(
        state
            .get_account_by_id(fixture.pool)
            .data
            .actor_state(CURVE),
    )
    .unwrap();
    assert!(pool.funded);
    assert_eq!(pool.owner, fixture.factory);
    assert_eq!(
        pool.owner_program,
        (
            FACTORY,
            *factory_core::compute_factory_seed(sale.namespace, SALT).as_bytes()
        )
    );
    assert_eq!(balance(state, fixture.pool, fixture.definition), 800);
    assert!(
        launchpad_client::next_creation_invocation(sale, creator, request, Some(&launch))
            .unwrap()
            .is_none()
    );
    eprintln!("SDK public curve create: {cycles} cycles");
}

#[test]
#[ignore = "requires fresh application, Role Authority, Token/ATA and clock ELFs"]
fn signed_curve_creation_with_a_short_deposit_rolls_back_and_can_retry() {
    let mut fixture = factory_fixture_with_supply(1_100);
    let signer = key(48);
    let holder = key(49);
    let creator = id(&signer);
    let definition = fixture.definition;
    let call = build_create_sale_invocation(fixture.sale(), creator, curve_request()).unwrap();
    transfer_tokens(&mut fixture.state, &signer, id(&holder), definition, 1);
    assert_create_reverts(
        &mut fixture.state,
        &signer,
        &call,
        fixture.inclusion_timestamp_ms,
        "insufficient balance",
    );
    assert_eq!(balance(&fixture.state, creator, definition), 1_099);
    assert!(
        fixture
            .state
            .get_account_by_id_ref(fixture.factory)
            .is_none()
    );
    transfer_tokens(&mut fixture.state, &holder, creator, definition, 1);
    execute_create(
        &mut fixture.state,
        &signer,
        &call,
        fixture.inclusion_timestamp_ms,
    );
    assert_eq!(balance(&fixture.state, creator, definition), 0);
    assert_eq!(balance(&fixture.state, fixture.pool, definition), 800);
}

#[test]
#[ignore = "requires fresh application, Role Authority, Token/ATA and clock ELFs"]
fn signed_curve_creation_rejects_manual_ending() {
    let mut fixture = factory_fixture_with_supply(1_200);
    let signer = key(48);
    let mut call =
        build_create_sale_invocation(fixture.sale(), id(&signer), curve_request()).unwrap();
    let FactoryMessage::CreateFactoryPool {
        ending_policy,
        end_timestamp,
        ..
    } = &mut call.instruction
    else {
        unreachable!();
    };
    *ending_policy = curve_core::EndingPolicy::Manual;
    *end_timestamp = None;
    assert_create_reverts(
        &mut fixture.state,
        &signer,
        &call,
        fixture.inclusion_timestamp_ms,
        "InvalidTerms",
    );
}

fn lbp_fixture() -> FactoryFixture {
    let mut fixture = factory_fixture_with_supply(1_200);
    fixture.state = fixture
        .state
        .with_programs_at([(LBP, guest("LAUNCHPAD_LBP_ELF"), true)]);
    fixture
}

fn fixed_create(sale: LbpSale, creator: AccountId) -> PublicInvocation<FactoryMessage> {
    build_create_fixed_price_invocation(
        sale.factory_program_id,
        factory_core::FixedPriceInputs {
            per_block_token_limit: None,
            buy_policy: curve_core::BuyPolicy::Open,
            pause_policy: curve_core::PausePolicy::Disabled,
            early_close_policy: curve_core::EarlyClosePolicy::Disabled,
            ending_policy: lbp_core::EndingPolicy::Either,
            trade_mode: lbp_core::TradeMode::BuyOnly,
            sell_fee_bps: 0,
            graduation_hook: None,
            graduation_policy: GraduationPolicy::default(),
            namespace: sale.namespace,
            launch_salt: sale.launch_salt,
            token_definition_id: sale.token_definition,
            uri: "https://example.test/fixed".into(),
            sale_inventory: 800,
            graduation_reserve: 100,
            creator_allocation: 200,
            price: lbp_core::FixedPrice {
                collateral_units: 3,
                token_units: 2,
            },
            start: factory_core::SaleStart::Now { timestamp: 1 },
            end_timestamp: Some(4),
            allocation_release: factory_core::CreatorAllocationRelease::AfterSetup,
            namespace_program_id: sale.namespace_program_id,
            lbp_program_id: sale.lbp_program_id,
            collateral_definition_id: sale.collateral_definition,
            creator,
            now: 1,
        },
    )
}

fn weighted_create(
    sale: LbpSale,
    creator: AccountId,
    collateral_seed: u128,
) -> PublicInvocation<FactoryMessage> {
    build_create_weighted_invocation(
        sale.factory_program_id,
        factory_core::WeightedInputs {
            per_block_token_limit: None,
            buy_policy: curve_core::BuyPolicy::Open,
            pause_policy: curve_core::PausePolicy::Disabled,
            early_close_policy: curve_core::EarlyClosePolicy::Disabled,
            ending_policy: lbp_core::EndingPolicy::Scheduled,
            trade_mode: lbp_core::TradeMode::BuyOnly,
            sell_fee_bps: 0,
            graduation_hook: None,
            graduation_policy: GraduationPolicy::default(),
            namespace: sale.namespace,
            launch_salt: sale.launch_salt,
            token_definition_id: sale.token_definition,
            uri: "https://example.test/weighted".into(),
            sale_inventory: 800,
            graduation_reserve: 100,
            creator_allocation: 200,
            collateral_seed,
            token_weight_start: lbp_core::WEIGHT_TOTAL * 4 / 5,
            token_weight_end: lbp_core::WEIGHT_TOTAL / 2,
            start_timestamp: 2,
            end_timestamp: 4,
            allocation_release: factory_core::CreatorAllocationRelease::AfterSetup,
            namespace_program_id: sale.namespace_program_id,
            lbp_program_id: sale.lbp_program_id,
            collateral_definition_id: sale.collateral_definition,
            creator,
        },
    )
}

fn assert_lbp_funded(
    fixture: &FactoryFixture,
    creator: AccountId,
    seed: u128,
    creator_collateral_left: u128,
    surplus: u128,
) {
    let state = &fixture.state;
    let launch = LbpLaunchState::decode(
        state
            .get_account_by_id(fixture.factory)
            .data
            .actor_state(FACTORY),
    )
    .unwrap();
    assert_eq!(launch.creation_stage, LbpCreationStage::Complete);
    assert_eq!(launch.token_definition_id, fixture.definition);
    assert_eq!(launch.total_supply, 1_200);
    assert_eq!(launch.deposit, 1_100);
    let pool = lbp_pool(fixture);
    assert_eq!(launch.pool_id, pool);
    let saved =
        lbp_core::PoolAccount::decode(state.get_account_by_id(pool).data.actor_state(LBP)).unwrap();
    assert!(saved.funded);
    assert_eq!(saved.factory_owner, fixture.factory);
    assert_eq!(saved.factory_program_id, FACTORY);
    assert_eq!(saved.remaining_inventory, 800);
    assert_eq!(saved.recorded_collateral, seed);
    if seed == 0 {
        assert_eq!(saved.mode, lbp_core::PoolMode::FixedPrice);
    } else {
        assert!(matches!(
            saved.mode,
            lbp_core::PoolMode::Weighted {
                collateral_seed,
                pricing_collateral,
                ..
            } if collateral_seed == seed && pricing_collateral == seed
        ));
    }
    assert_eq!(balance(state, pool, fixture.collateral), seed + surplus);
    assert_eq!(
        balance(state, creator, fixture.collateral),
        creator_collateral_left
    );
    assert_eq!(balance(state, pool, fixture.definition), 800);
    assert_eq!(balance(state, creator, fixture.definition), 300);
    let mint = factory_core::compute_mint_pda(fixture.namespace, FACTORY, SALT);
    assert_eq!(balance(state, mint, fixture.definition), 100);
    let escrow = factory_core::compute_escrow_pda(fixture.namespace, FACTORY, SALT);
    assert_eq!(balance(state, escrow, fixture.definition), 0);
}

#[test]
#[ignore = "requires fresh application, Role Authority, Token/ATA and clock ELFs"]
fn sdk_lbp_creates_fund_inventory_and_weighted_seed() {
    let signer = key(48);
    let creator = id(&signer);
    let mut fixture = lbp_fixture();
    let before = fixture.state.clone();
    for (call, seed, creator_collateral_left) in [
        (fixed_create(lbp_sale(&fixture), creator), 0, 1_000),
        (weighted_create(lbp_sale(&fixture), creator, 100), 100, 900),
    ] {
        fixture.state = before.clone();
        let cycles = execute_create(
            &mut fixture.state,
            &signer,
            &call,
            fixture.inclusion_timestamp_ms,
        );
        assert_lbp_funded(&fixture, creator, seed, creator_collateral_left, 0);
        eprintln!("SDK public LBP create (seed={seed}): {cycles} cycles");
    }
}

#[test]
#[ignore = "requires fresh application, Role Authority, Token/ATA and clock ELFs"]
fn sdk_weighted_create_and_first_buy_keep_preexisting_collateral_as_surplus() {
    let mut fixture = lbp_fixture();
    let creator = key(48);
    let buyer = key(49);
    let pool = lbp_pool(&fixture);
    let sale = lbp_sale(&fixture);
    let collateral = fixture.collateral;
    transfer_tokens(&mut fixture.state, &buyer, pool, collateral, 17);
    let create = weighted_create(sale, id(&creator), 100);
    execute_create(&mut fixture.state, &creator, &create, 1_000);
    assert_lbp_funded(&fixture, id(&creator), 100, 900, 17);

    let clock = clock_core::clock_actor();
    execute_at(
        &mut fixture.state,
        clock,
        declare(&[clock], &[]),
        clock_core::Message::Tick {
            timestamp: 2_000,
            block_id: 2,
        },
        &[],
        2_000,
    )
    .unwrap();
    let buyer_holding = holding(id(&buyer), fixture.definition);
    assert!(
        fixture
            .state
            .get_account_by_id_ref(buyer_holding.account_id)
            .is_none()
    );
    let buy = build_weighted_buy_with_collateral_invocation(
        sale,
        id(&buyer),
        ExactInputTradeTerms {
            amount_in: 100,
            min_amount_out: 127,
        },
        None,
    );
    execute_create(&mut fixture.state, &buyer, &buy, 2_000);
    assert_eq!(balance(&fixture.state, id(&buyer), fixture.definition), 127);
    assert_eq!(balance(&fixture.state, id(&buyer), collateral), 883);
    assert_eq!(balance(&fixture.state, pool, fixture.definition), 673);
    assert_eq!(balance(&fixture.state, pool, collateral), 217);
    let saved =
        lbp_core::PoolAccount::decode(fixture.state.get_account_by_id(pool).data.actor_state(LBP))
            .unwrap();
    assert_eq!(saved.remaining_inventory, 673);
    assert_eq!(saved.recorded_collateral, 200);
    assert!(matches!(
        saved.mode,
        lbp_core::PoolMode::Weighted {
            pricing_collateral: 200,
            ..
        }
    ));
}

#[test]
#[ignore = "requires fresh application, Role Authority, Token/ATA and clock ELFs"]
fn sdk_creation_rejects_the_same_factory_elf_at_an_unpinned_address() {
    let alternate_factory = AccountId::new([8; 32]);
    let mut fixture = lbp_fixture();
    fixture.state =
        fixture
            .state
            .with_programs_at([(alternate_factory, guest("LAUNCHPAD_FACTORY_ELF"), true)]);
    let signer = key(48);
    let creator = id(&signer);
    let alternate_lbp = LbpSale {
        factory_program_id: alternate_factory,
        ..lbp_sale(&fixture)
    };
    let alternate = FactorySale {
        factory_program_id: alternate_factory,
        ..fixture.sale()
    };
    for (call, reason) in [
        (
            build_create_sale_invocation(alternate, creator, curve_request()).unwrap(),
            "curve operation failed: Unauthorized",
        ),
        (
            fixed_create(alternate_lbp, creator),
            "LBP operation failed: Unauthorized",
        ),
        (
            weighted_create(alternate_lbp, creator, 100),
            "LBP operation failed: Unauthorized",
        ),
    ] {
        assert_create_reverts(
            &mut fixture.state,
            &signer,
            &call,
            fixture.inclusion_timestamp_ms,
            reason,
        );
    }
}

#[test]
#[ignore = "requires fresh application, Role Authority, Token/ATA and clock ELFs"]
fn sdk_lbp_creation_outside_inclusion_window_rolls_back() {
    let signer = key(48);
    let creator = id(&signer);
    let fixture = lbp_fixture();
    for (call, rejected_ms, accepted_ms) in [
        (fixed_create(lbp_sale(&fixture), creator), 4_000, 3_999),
        (
            weighted_create(lbp_sale(&fixture), creator, 100),
            2_001,
            2_000,
        ),
    ] {
        let mut state = fixture.state.clone();
        assert_create_reverts(
            &mut state,
            &signer,
            &call,
            rejected_ms,
            &lee::error::LeeError::OutOfValidityWindow.to_string(),
        );
        execute_create(&mut state, &signer, &call, accepted_ms);
    }
}

#[test]
#[ignore = "requires fresh application, Role Authority, Token/ATA and clock ELFs"]
fn sdk_lbp_creation_with_wrong_factory_binding_rolls_back() {
    let signer = key(48);
    let creator = id(&signer);
    let mut fixture = lbp_fixture();
    for mut call in [
        fixed_create(lbp_sale(&fixture), creator),
        weighted_create(lbp_sale(&fixture), creator, 100),
    ] {
        let salt = match &mut call.instruction {
            FactoryMessage::CreateFixedPriceLbp { inputs } => &mut inputs.launch_salt,
            FactoryMessage::CreateWeightedLbp { inputs } => &mut inputs.launch_salt,
            _ => unreachable!(),
        };
        // Keep the builder's destination and PDA evidence bound to the original salt.
        salt[0] ^= 1;
        assert_create_reverts(
            &mut fixture.state,
            &signer,
            &call,
            fixture.inclusion_timestamp_ms,
            "WrongAccount",
        );
    }
}

#[test]
#[ignore = "requires fresh application, Role Authority, Token/ATA and clock ELFs"]
fn sdk_weighted_creation_without_full_creator_seed_rolls_back_and_can_retry() {
    let signer = key(48);
    let creator = id(&signer);
    let mut fixture = lbp_fixture();
    assert_eq!(balance(&fixture.state, creator, fixture.collateral), 1_000);
    let call = weighted_create(lbp_sale(&fixture), creator, 1_001);
    assert_create_reverts(
        &mut fixture.state,
        &signer,
        &call,
        fixture.inclusion_timestamp_ms,
        "InvalidCustody",
    );

    transfer_tokens(&mut fixture.state, &key(49), creator, fixture.collateral, 1);
    execute_create(
        &mut fixture.state,
        &signer,
        &call,
        fixture.inclusion_timestamp_ms,
    );
    assert_lbp_funded(&fixture, creator, 1_001, 0, 0);
}
