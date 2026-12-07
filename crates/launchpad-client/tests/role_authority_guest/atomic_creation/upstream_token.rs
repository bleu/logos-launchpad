use super::{LBP, execute_create, fixed_create, meter_create, signed_create};
use crate::fixture::{
    AUTHORITY, CURVE, FACTORY, SALT, TREASURY, ZONE, account, declare, execute,
    execute_with_evidence, guest, id, key,
};
use curve_core::token_custody::{
    ATA_PROGRAM_ACCOUNT_ID as ATA, TOKEN_PROGRAM_ACCOUNT_ID as TOKEN, ata, token,
};
use factory_core::{LbpCreationStage, LbpLaunchState};
use launchpad_client::{
    ExactInputTradeTerms, LbpSale, PublicInvocation,
    build_fixed_price_buy_with_collateral_invocation,
};
use lee::{
    AccountId, Actor, PublicAccountEvidence, PublicTransaction, V03State,
    test_utils::{TestSigner, witness_for_zone},
};
use lee_core::execution_state::Authority;

const INCLUSION_TIMESTAMP_MS: u64 = 1_000;
const COLLATERAL_SUPPLY: u128 = 1_000;

#[test]
#[ignore = "requires fresh application and upstream Token/ATA ELFs and the pinned clock ELF"]
fn sdk_fixed_create_funds_canonical_holdings_with_upstream_token_and_ata() {
    let namespace_signer = key(62);
    let creator_signer = key(63);
    let namespace = id(&namespace_signer);
    let creator = id(&creator_signer);
    let mut state = upstream_fixture(&namespace_signer);
    let collateral = create_collateral(&mut state, &creator_signer);

    let call = fixed_create(namespace, FACTORY, creator, collateral);
    let cycles = execute_create(&mut state, &creator_signer, &call, INCLUSION_TIMESTAMP_MS);

    let factory = factory_core::compute_factory_pda(namespace, FACTORY, SALT);
    let definition = factory_core::compute_definition_pda(namespace, FACTORY, SALT);
    let raw_mint = factory_core::compute_mint_pda(namespace, FACTORY, SALT);
    let escrow = factory_core::compute_escrow_pda(namespace, FACTORY, SALT);
    let pool = lbp_core::compute_pool_pda(namespace, LBP, definition, collateral, factory);
    let launch =
        LbpLaunchState::decode(state.get_account_by_id(factory).data.actor_state(FACTORY)).unwrap();
    assert_eq!(launch.creation_stage, LbpCreationStage::Complete);
    assert_eq!(launch.token_definition_id, definition);
    assert_eq!(launch.pool_id, pool);
    assert_eq!(launch.uri, "https://example.test/fixed");
    assert!(launch.creator_allocation_released);

    let token::TokenState::Definition(token) = token_state(&state, definition) else {
        panic!("expected the launch token definition");
    };
    assert_eq!(token.total_supply, 1_100);
    assert_eq!(token.authority, None);
    assert_eq!(holding_balance(&state, raw_mint, definition), 0);
    assert_eq!(ata_balance(&state, raw_mint, definition), 100);
    assert_eq!(ata_balance(&state, creator, definition), 200);
    assert_eq!(ata_balance(&state, escrow, definition), 0);
    assert_eq!(ata_balance(&state, pool, definition), 800);
    assert_eq!(ata_balance(&state, creator, collateral), COLLATERAL_SUPPLY);

    let saved_pool =
        lbp_core::PoolAccount::decode(state.get_account_by_id(pool).data.actor_state(LBP)).unwrap();
    assert!(saved_pool.funded);
    assert_eq!(saved_pool.mode, lbp_core::PoolMode::FixedPrice);
    assert_eq!(saved_pool.factory_owner, factory);
    assert_eq!(saved_pool.remaining_inventory, 800);
    assert_eq!(saved_pool.recorded_collateral, 0);
    eprintln!("SDK public fixed-price create with upstream Token/ATA: {cycles} cycles");
}

#[test]
#[ignore = "requires fresh application, fault Token, Token/ATA, and clock ELFs"]
fn sdk_fixed_creation_reverts_when_the_mint_grant_reply_is_missing() {
    let namespace_signer = key(62);
    let creator_signer = key(63);
    let namespace = id(&namespace_signer);
    let creator = id(&creator_signer);
    let mut state = upstream_fixture(&namespace_signer);
    let collateral = create_collateral(&mut state, &creator_signer);
    let mut state =
        state.with_programs_at([(TOKEN, guest("LAUNCHPAD_DISTRIBUTION_FAULT_TOKEN_ELF"), true)]);
    let call = fixed_create(namespace, FACTORY, creator, collateral);
    let observed = |state: &V03State| {
        call.actors
            .iter()
            .filter(|actor| actor.account_id != creator)
            .map(|actor| state.get_account_by_id_ref(actor.account_id).cloned())
            .collect::<Vec<_>>()
    };
    let before = observed(&state);
    let tx = signed_create(&state, &creator_signer, &call);
    let (charge, diff) = meter_create(&state, &tx, INCLUSION_TIMESTAMP_MS);
    assert!(charge.revert.is_some());
    assert!(state.apply_state_diff(diff).unwrap().is_empty());
    assert_eq!(observed(&state), before);
    assert_eq!(state.publications_from(0).count(), 0);

    let mut state = state.with_programs_at([(TOKEN, guest("LAUNCHPAD_UPSTREAM_TOKEN_ELF"), true)]);
    execute_create(&mut state, &creator_signer, &call, INCLUSION_TIMESTAMP_MS);
    let factory = factory_core::compute_factory_pda(namespace, FACTORY, SALT);
    let saved =
        LbpLaunchState::decode(state.get_account_by_id(factory).data.actor_state(FACTORY)).unwrap();
    assert_eq!(saved.creation_stage, LbpCreationStage::Complete);
}

#[test]
#[ignore = "requires fresh application and upstream Token/ATA ELFs and the pinned clock ELF"]
fn sdk_first_fixed_buy_creates_buyer_ata_and_credits_both_holdings() {
    let (mut state, buyer, sale) = fixed_buy_fixture();
    let definition = factory_core::compute_definition_pda(sale.namespace, FACTORY, SALT);
    let buyer_ata = ata_address(id(&buyer), definition);
    assert!(state.get_account_by_id_ref(buyer_ata).is_none());

    let call = fixed_buy(sale, id(&buyer));
    execute_create(&mut state, &buyer, &call, INCLUSION_TIMESTAMP_MS);

    assert_fixed_buy(&state, id(&buyer), sale);
}

#[test]
#[ignore = "requires fresh application and upstream Token/ATA ELFs and the pinned clock ELF"]
fn sdk_fixed_buy_requires_the_credit_destination_and_spend_grant() {
    let (mut state, buyer, sale) = fixed_buy_fixture();
    let (_, _, definition) = fixed_addresses(sale);
    let destination = ata_address(id(&buyer), definition);
    let mut call = fixed_buy(sale, id(&buyer));
    call.actors
        .retain(|actor| *actor != Actor::new(destination, TOKEN));
    let tx = signed_create(&state, &buyer, &call);
    assert_rejected_buy(&mut state, sale, id(&buyer), &tx);

    let call = fixed_buy(sale, id(&buyer));
    let mut message = signed_create(&state, &buyer, &call).message().clone();
    message
        .public_context
        .actors
        .insert(Actor::new(id(&buyer), ATA), Authority::None);
    let witnesses = witness_for_zone(&message, &state.zone(), &[&buyer]);
    let tx = PublicTransaction::new(message, witnesses);
    assert_rejected_buy(&mut state, sale, id(&buyer), &tx);
    assert!(state.get_account_by_id_ref(destination).is_none());
}

#[test]
#[ignore = "requires fresh application and upstream Token/ATA ELFs and the pinned clock ELF"]
fn sdk_fixed_buy_rolls_back_when_token_credit_overflows() {
    let (state, buyer, sale) = fixed_buy_fixture();
    let (_, _, definition) = fixed_addresses(sale);
    let buyer_id = id(&buyer);
    let recipient = Actor::new(ata_address(buyer_id, definition), TOKEN);
    let holding = |balance| {
        token::TokenState::Holding(token::TokenHolding {
            definition_id: definition,
            balance,
        })
        .encode()
    };
    // The impossible balance makes only the credit fail, after the Token debit.
    let mut state = state.with_public_accounts([account(recipient, holding(u128::MAX))]);
    let call = fixed_buy(sale, buyer_id);
    let tx = signed_create(&state, &buyer, &call);
    let reason = assert_rejected_buy(&mut state, sale, buyer_id, &tx);
    assert!(reason.contains("balance overflow"), "{reason}");

    let mut state = state.with_public_accounts([account(recipient, holding(0))]);
    execute_create(&mut state, &buyer, &call, INCLUSION_TIMESTAMP_MS);
    assert_fixed_buy(&state, buyer_id, sale);
}

fn assert_rejected_buy(
    state: &mut V03State,
    sale: LbpSale,
    buyer: AccountId,
    tx: &PublicTransaction,
) -> String {
    let (factory, pool, definition) = fixed_addresses(sale);
    let observed = [
        factory,
        pool,
        definition,
        ata_address(buyer, sale.collateral_definition),
        ata_address(buyer, definition),
        ata_address(pool, sale.collateral_definition),
        ata_address(pool, definition),
    ];
    let before = observed.map(|id| state.get_account_by_id_ref(id).cloned());
    let (charge, diff) = meter_create(state, tx, INCLUSION_TIMESTAMP_MS);
    let reason = charge.revert.expect("expected a reverted buy");
    assert!(state.apply_state_diff(diff).unwrap().is_empty());
    assert_eq!(
        observed.map(|id| state.get_account_by_id_ref(id).cloned()),
        before
    );
    assert_eq!(state.publications_from(0).count(), 0);
    reason
}

fn fixed_buy_fixture() -> (V03State, TestSigner, LbpSale) {
    let namespace_signer = key(62);
    let creator_signer = key(63);
    let buyer_signer = key(66);
    let namespace = id(&namespace_signer);
    let mut state = upstream_fixture(&namespace_signer);
    let collateral = create_collateral(&mut state, &buyer_signer);
    let call = fixed_create(namespace, FACTORY, id(&creator_signer), collateral);
    execute_create(&mut state, &creator_signer, &call, INCLUSION_TIMESTAMP_MS);
    let sale = LbpSale {
        namespace,
        namespace_program_id: CURVE,
        factory_program_id: FACTORY,
        lbp_program_id: LBP,
        launch_salt: SALT,
        collateral_definition: collateral,
    };
    (state, buyer_signer, sale)
}

fn fixed_buy(sale: LbpSale, buyer: AccountId) -> PublicInvocation<lbp_core::Message> {
    build_fixed_price_buy_with_collateral_invocation(
        sale,
        buyer,
        ExactInputTradeTerms {
            amount_in: 400,
            min_amount_out: 260,
        },
        None,
        1,
    )
}

fn fixed_addresses(sale: LbpSale) -> (AccountId, AccountId, AccountId) {
    let factory = factory_core::compute_factory_pda(sale.namespace, FACTORY, SALT);
    let definition = factory_core::compute_definition_pda(sale.namespace, FACTORY, SALT);
    let pool = lbp_core::compute_pool_pda(
        sale.namespace,
        LBP,
        definition,
        sale.collateral_definition,
        factory,
    );
    (factory, pool, definition)
}

fn assert_fixed_buy(state: &V03State, buyer: AccountId, sale: LbpSale) {
    let (_, pool, definition) = fixed_addresses(sale);
    assert_eq!(ata_balance(state, buyer, definition), 260);
    assert_eq!(ata_balance(state, buyer, sale.collateral_definition), 600);
    assert_eq!(ata_balance(state, pool, definition), 540);
    assert_eq!(ata_balance(state, pool, sale.collateral_definition), 400);
    let saved =
        lbp_core::PoolAccount::decode(state.get_account_by_id(pool).data.actor_state(LBP)).unwrap();
    assert_eq!(saved.remaining_inventory, 540);
    assert_eq!(saved.recorded_collateral, 390);
    assert_eq!(saved.accrued_fees, 10);
    assert_eq!(state.publications_from(0).count(), 0);
}

fn upstream_fixture(namespace: &TestSigner) -> V03State {
    let namespace_id = id(namespace);
    let namespace_curve = Actor::new(namespace_id, CURVE);
    let namespace_authority = Actor::new(namespace_id, AUTHORITY);
    let clock = clock_core::clock_actor();
    let mut state = V03State::new()
        .with_zone(ZONE)
        .with_programs_at(
            [
                (CURVE, guest("LAUNCHPAD_CURVE_ELF")),
                (FACTORY, guest("LAUNCHPAD_FACTORY_ELF")),
                (LBP, guest("LAUNCHPAD_LBP_ELF")),
                (AUTHORITY, guest("LAUNCHPAD_AUTHORITY_ELF")),
                (clock.program_account_id, guest("LAUNCHPAD_CLOCK_ELF")),
                (TOKEN, guest("LAUNCHPAD_UPSTREAM_TOKEN_ELF")),
                (ATA, guest("LAUNCHPAD_ATA_ELF")),
            ]
            .map(|(address, program)| (address, program, true)),
        )
        .with_public_accounts([account(
            clock,
            clock_core::ClockAccountData {
                block_id: 1,
                timestamp: INCLUSION_TIMESTAMP_MS,
            }
            .to_bytes(),
        )]);
    execute(
        &mut state,
        namespace_curve,
        declare(
            &[
                Actor::new(curve_core::compute_config_pda(namespace_id, CURVE), CURVE),
                Actor::new(
                    curve_core::compute_admin_role(namespace_id, CURVE),
                    AUTHORITY,
                ),
            ],
            &[namespace_curve, namespace_authority],
        ),
        curve_core::Message::InitializeNamespace {
            namespace: namespace_id,
            protocol_fee_bps: 250,
            treasury: TREASURY,
        },
        &[namespace],
    )
    .expect("initialize the namespace with the Curve and Role Authority guests");
    state
}

fn create_collateral(state: &mut V03State, owner: &TestSigner) -> AccountId {
    issue_collateral(state, &[(id(owner), COLLATERAL_SUPPLY)])
}

pub(crate) fn issue_collateral(state: &mut V03State, funding: &[(AccountId, u128)]) -> AccountId {
    let definition_signer = key(64);
    let initial_holding_signer = key(65);
    let definition_id = id(&definition_signer);
    let initial_holding = Actor::new(id(&initial_holding_signer), TOKEN);
    let definition = Actor::new(definition_id, TOKEN);
    execute(
        state,
        definition,
        declare(&[], &[definition, initial_holding]),
        token::Message::NewDefinition {
            name: "Collateral".into(),
            total_supply: funding.iter().map(|(_, amount)| *amount).sum(),
            mint_authority: None,
            holding: initial_holding.account_id,
        },
        &[&definition_signer, &initial_holding_signer],
    )
    .expect("create fresh collateral with the Token guest");

    let receiver = Actor::new(ATA, ATA);
    for &(owner, amount) in funding {
        let seed = ata::compute_ata_seed(TOKEN, owner, definition_id);
        let holding = Actor::new(ata::get_associated_token_account_id(&ATA, &seed), TOKEN);
        execute_with_evidence(
            state,
            receiver,
            declare(&[receiver, definition, holding], &[]),
            ata::Message::Create {
                token_program_id: TOKEN,
                owner,
                definition: definition_id,
            },
            &[],
            vec![PublicAccountEvidence::Pda { program: ATA, seed }],
            INCLUSION_TIMESTAMP_MS,
        )
        .expect("create the collateral ATA with the ATA guest");
        if amount != 0 {
            execute(
                state,
                initial_holding,
                declare(&[holding], &[initial_holding]),
                token::Message::Transfer {
                    to: holding.account_id,
                    amount,
                },
                &[&initial_holding_signer],
            )
            .expect("fund the collateral ATA with the Token guest");
        }
        assert_eq!(ata_balance(state, owner, definition_id), amount);
    }
    definition_id
}

fn token_state(state: &V03State, address: AccountId) -> token::TokenState {
    token::TokenState::decode(state.get_account_by_id(address).data.actor_state(TOKEN))
        .unwrap_or_else(|| panic!("missing Token state at {address}"))
}

fn holding_balance(state: &V03State, address: AccountId, definition: AccountId) -> u128 {
    let token::TokenState::Holding(holding) = token_state(state, address) else {
        panic!("expected a Token holding at {address}");
    };
    assert_eq!(holding.definition_id, definition);
    holding.balance
}

fn ata_balance(state: &V03State, owner: AccountId, definition: AccountId) -> u128 {
    holding_balance(state, ata_address(owner, definition), definition)
}

fn ata_address(owner: AccountId, definition: AccountId) -> AccountId {
    let seed = ata::compute_ata_seed(TOKEN, owner, definition);
    ata::get_associated_token_account_id(&ATA, &seed)
}
