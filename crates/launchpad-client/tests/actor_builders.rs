use curve_core::token_custody::{
    ATA_PROGRAM_ACCOUNT_ID, ata_actor, holding_address, holding_seed, token_actor,
};
use launchpad_client::{
    FactorySale, build_accept_admin_invocation, build_accept_role_invocation,
    build_initialize_namespace_invocation, build_nominate_admin_invocation,
    build_nominate_role_invocation,
};
use lee_core::{
    account::{AccountId, Actor},
    program::PdaSeed,
};
use lez_compat_core::authority::Message as RoleInstruction;

fn curve_snapshot(frozen: bool) -> (FactorySale, curve_core::PoolAccount, curve_core::Config) {
    let namespace = AccountId::new([11; 32]);
    let sale = FactorySale {
        namespace,
        factory_program_id: AccountId::new([4; 32]),
        curve_program_id: AccountId::new([5; 32]),
        launch_salt: [6; 32],
        collateral_definition: AccountId::new([2; 32]),
    };
    let config = curve_core::Config::decode(
        &borsh::to_vec(&(
            *b"LZNSCONF",
            3u16,
            namespace,
            50u16,
            AccountId::new([13; 32]),
            AccountId::new([14; 32]),
            frozen,
        ))
        .unwrap(),
    )
    .unwrap();
    let pool = curve_core::PoolAccount {
        buy_policy: curve_core::BuyPolicy::Open,
        trade_control: curve_core::TradeControl::Unrestricted,
        allowed_input_token: None,
        funded: true,
        closure_observed: false,
        block_allocation: Default::default(),
        namespace,
        token0_definition_id: factory_core::compute_definition_pda(
            namespace,
            sale.factory_program_id,
            sale.launch_salt,
        ),
        token1_definition_id: sale.collateral_definition,
        owner: factory_core::compute_factory_pda(
            namespace,
            sale.factory_program_id,
            sale.launch_salt,
        ),
        owner_program: (
            sale.factory_program_id,
            *factory_core::compute_factory_seed(namespace, sale.launch_salt).as_bytes(),
        ),
        pool: pool::Pool::create(pool::PoolCreateParams {
            token0_amount: 800,
            token1_amount: 100,
            virtual_reserve0: 1_000,
            virtual_reserve1: 100,
            ending_policy: curve_core::EndingPolicy::Depletion,
            sell_fee_bps: 0,
            close_timestamp: None,
            close_on_depletion: Some(pool::TokenSide::Token0),
        })
        .unwrap(),
    };
    (sale, pool, config)
}

#[test]
fn frozen_namespace_rejects_current_state_purchase_quotes() {
    let (_, pool, config) = curve_snapshot(true);
    assert_eq!(
        launchpad_client::quote_buy(&pool, &config, 200, 0, None)
            .unwrap_err()
            .to_string(),
        "namespace is frozen"
    );
}

#[test]
fn purchase_preparation_checks_the_participant_cap_with_current_namespace_fees() {
    let (sale, pool, config) = curve_snapshot(false);
    let result = launchpad_client::prepare_buy_invocation(
        sale,
        AccountId::new([7; 32]),
        &pool,
        &config,
        launchpad_client::ExactOutputTradeTerms {
            amount_out: 200,
            max_amount_in: 25,
        },
        None,
        0,
        None,
    );
    assert!(matches!(
        result,
        Err(launchpad_client::ClientError::QuoteBuy(
            pool::SwapError::SlippageExceeded
        ))
    ));
}

#[test]
fn timed_purchase_declares_the_clock_actor_used_by_the_curve() {
    let sale = launchpad_client::FactorySale {
        namespace: AccountId::new([1; 32]),
        factory_program_id: AccountId::new([2; 32]),
        curve_program_id: AccountId::new([3; 32]),
        launch_salt: [4; 32],
        collateral_definition: AccountId::new([5; 32]),
    };
    let call = launchpad_client::build_buy_invocation(
        sale,
        AccountId::new([6; 32]),
        launchpad_client::ExactOutputTradeTerms {
            amount_out: 1,
            max_amount_in: 2,
        },
        None,
        0,
    );
    assert!(call.actors.contains(&Actor::new(
        clock_core::CLOCK_PROGRAM_ACCOUNT_ID,
        clock_core::clock_account_id()
    )));
}

#[test]
fn first_purchase_admits_new_participant_output_holding() {
    let namespace = AccountId::new([1; 32]);
    let factory = AccountId::new([2; 32]);
    let participant = AccountId::new([6; 32]);
    let sale = launchpad_client::FactorySale {
        namespace,
        factory_program_id: factory,
        curve_program_id: AccountId::new([3; 32]),
        launch_salt: [4; 32],
        collateral_definition: AccountId::new([5; 32]),
    };
    let definition = factory_core::compute_definition_pda(namespace, factory, [4; 32]);
    let call = launchpad_client::build_buy_invocation(
        sale,
        participant,
        launchpad_client::ExactOutputTradeTerms {
            amount_out: 1,
            max_amount_in: 2,
        },
        None,
        0,
    );
    let holding = token_actor(holding_address(participant, definition));
    let mentions = call.account_mentions();
    let mention = mentions.iter().find(|m| m.actor() == holding).unwrap();
    assert!(!mention.authorizes);
    assert!(matches!(
        &mention.identity,
        wallet::AccountIdentity::PublicPda { program, seed }
            if *program == ATA_PROGRAM_ACCOUNT_ID && *seed == holding_seed(participant, definition)
    ));
    assert_eq!(
        call.signer_grants(),
        [
            Actor::new(participant, sale.curve_program_id),
            ata_actor(participant)
        ]
    );
    assert!(call.actors.contains(&ata_actor(ATA_PROGRAM_ACCOUNT_ID)));
    assert!(call.actors.contains(&token_actor(definition)));
}

#[test]
fn fee_collection_admits_the_current_treasury_holding_without_application_signers() {
    let treasury = AccountId::new([1; 32]);
    let collateral = AccountId::new([2; 32]);
    let call = launchpad_client::build_collect_fees_invocation(
        AccountId::new([3; 32]),
        AccountId::new([4; 32]),
        AccountId::new([5; 32]),
        collateral,
        treasury,
    );
    let holding = token_actor(holding_address(treasury, collateral));
    let mentions = call.account_mentions();
    let mention = mentions.iter().find(|m| m.actor() == holding).unwrap();
    assert!(!mention.authorizes);
    assert!(matches!(
        &mention.identity,
        wallet::AccountIdentity::PublicPda { program, seed }
            if *program == ATA_PROGRAM_ACCOUNT_ID && *seed == holding_seed(treasury, collateral)
    ));
    assert!(call.actors.contains(&ata_actor(ATA_PROGRAM_ACCOUNT_ID)));
    assert!(call.actors.contains(&token_actor(collateral)));
    assert!(!call.actors.contains(&ata_actor(treasury)));
    assert!(call.signer_grants().is_empty());
}

#[test]
fn namespace_initialization_admits_its_config_and_administrator_role_pdas() {
    let namespace = AccountId::new([11; 32]);
    let program = AccountId::new([12; 32]);
    let call =
        build_initialize_namespace_invocation(namespace, program, 0, AccountId::new([13; 32]));
    let mentions = call.account_mentions();
    for account in [
        curve_core::compute_config_pda(namespace, program),
        curve_core::compute_admin_role(namespace, program),
    ] {
        let mention = mentions
            .iter()
            .find(|m| m.actor().account_id == account)
            .unwrap();
        assert!(!mention.authorizes);
        assert!(
            matches!(&mention.identity, wallet::AccountIdentity::PublicPda { program: owner, .. } if *owner == program)
        );
    }
}

#[test]
fn namespace_handover_derives_its_role_from_the_selected_curve_account() {
    let namespace = AccountId::new([23; 32]);
    let curve = AccountId::new([24; 32]);
    let role = curve_core::compute_admin_role(namespace, curve);
    let admin = AccountId::new([22; 32]);
    let nominee = AccountId::new([21; 32]);
    let acceptance = build_accept_admin_invocation(namespace, curve, nominee);
    let nomination = build_nominate_admin_invocation(namespace, curve, admin, nominee);
    assert_eq!(
        nomination.instruction,
        RoleInstruction::Nominate {
            role,
            next: nominee
        }
    );
    assert_eq!(
        acceptance.instruction,
        RoleInstruction::Accept {
            role,
            pda_seed: None
        }
    );
    for (call, signer) in [(nomination, admin), (acceptance, nominee)] {
        assert_role_call(&call, role, signer);
    }
}

#[test]
fn nomination_of_a_pda_needs_no_proof_or_owner_call() {
    let owner = AccountId::new([20; 32]);
    let nominee = AccountId::for_public_pda(&owner, &PdaSeed::new([21; 32]));
    let role = AccountId::new([22; 32]);
    let holder = AccountId::new([23; 32]);
    let call = build_nominate_role_invocation(role, holder, nominee);
    assert_role_call(&call, role, holder);
    assert_eq!(
        call.instruction,
        RoleInstruction::Nominate {
            role,
            next: nominee
        }
    );
}

#[test]
fn creator_handover_uses_the_supplied_role_for_each_sale_engine() {
    let namespace = AccountId::new([20; 32]);
    let factory = AccountId::new([21; 32]);
    let holder = AccountId::new([22; 32]);
    let nominee = AccountId::new([23; 32]);
    for role in [
        factory_core::compute_curve_creator_role_pda(namespace, factory, [1; 32]),
        factory_core::compute_creator_role_pda(namespace, factory, [2; 32]),
        factory_core::compute_creator_role_pda(namespace, factory, [3; 32]),
    ] {
        let nominate = build_nominate_role_invocation(role, holder, nominee);
        assert_role_call(&nominate, role, holder);
        assert_eq!(
            nominate.instruction,
            RoleInstruction::Nominate {
                role,
                next: nominee
            }
        );

        let accept = build_accept_role_invocation(role, nominee);
        assert_role_call(&accept, role, nominee);
        assert_eq!(
            accept.instruction,
            RoleInstruction::Accept {
                role,
                pda_seed: None
            }
        );
    }
}

fn assert_role_call(
    call: &launchpad_client::PublicInvocation<RoleInstruction>,
    role: AccountId,
    signer: AccountId,
) {
    let program = curve_core::AUTHORITY_PROGRAM_ACCOUNT_ID;
    let seat = Actor::new(signer, program);
    let role_actor = Actor::new(role, program);
    assert_eq!(call.destination, seat);
    assert_eq!(call.actors, [seat, role_actor]);
    assert_eq!(call.signer_grants(), [seat]);
    assert!(call.pda_accounts.is_empty());
    let mentions = call.account_mentions();
    assert!(mentions[0].authorizes);
    assert!(!mentions[1].authorizes);
}

#[test]
fn creation_request_preserves_unix_seconds_and_declares_exact_signer_grants() {
    let factory = AccountId::new([2; 32]);
    let creator = AccountId::new([6; 32]);
    let call = launchpad_client::build_create_sale_invocation(
        launchpad_client::FactorySale {
            namespace: AccountId::new([1; 32]),
            factory_program_id: factory,
            curve_program_id: AccountId::new([3; 32]),
            launch_salt: [4; 32],
            collateral_definition: AccountId::new([5; 32]),
        },
        creator,
        launchpad_client::CreateSaleRequest {
            buy_policy: curve_core::BuyPolicy::Open,
            pause_policy: curve_core::PausePolicy::Disabled,
            ending_policy: curve_core::EndingPolicy::Either,
            trade_mode: launchpad_client::TradeMode::BuyAndSell,
            sell_fee_bps: 0,
            per_block_token_limit: None,
            graduation_hook: None,
            name: "Sale".into(),
            uri: "ipfs://sale".into(),
            graduation_reserve: 0,
            sale_reserve: 800,
            graduation_policy: launchpad_client::GraduationPolicy::default(),
            creator_allocation: 0,
            virtual_token_reserve: 1_000,
            virtual_collateral_reserve: 100,
            end_timestamp: Some(1_700_003_600),
            now: 1_700_000_000,
        },
    )
    .unwrap();
    assert_eq!(call.required_signers().collect::<Vec<_>>(), [creator]);
    assert_eq!(call.fee_payer, None);
    let expected_grants = [Actor::new(
        creator,
        curve_core::AUTHORITY_PROGRAM_ACCOUNT_ID,
    )];
    assert_eq!(call.signer_grants(), expected_grants);
    let mentions = call.account_mentions();
    let grants: Vec<_> = mentions
        .iter()
        .filter(|mention| mention.authorizes)
        .map(wallet::AccountMention::actor)
        .collect();
    assert!(!call.actors.contains(&ata_actor(creator)));
    let namespace = AccountId::new([1; 32]);
    let salt = [4; 32];
    let mint = factory_core::compute_mint_pda(namespace, factory, salt);
    let definition = factory_core::compute_definition_pda(namespace, factory, salt);
    for (actor, program, seed) in [
        (
            token_actor(mint),
            factory,
            factory_core::compute_mint_seed(namespace, salt),
        ),
        (
            token_actor(definition),
            factory,
            factory_core::compute_definition_seed(namespace, salt),
        ),
        (
            token_actor(holding_address(mint, definition)),
            ATA_PROGRAM_ACCOUNT_ID,
            holding_seed(mint, definition),
        ),
    ] {
        let mention = mentions.iter().find(|m| m.actor() == actor).unwrap();
        assert!(!mention.authorizes);
        assert!(
            matches!(mention.identity, wallet::AccountIdentity::PublicPda { program: owner, seed: actual }
            if owner == program && actual == seed)
        );
    }
    assert_eq!(grants, expected_grants);
    assert!(matches!(
        &call.instruction,
        factory_core::Message::CreateFactoryPool {
            now: 1_700_000_000,
            end_timestamp: Some(1_700_003_600),
            ..
        }
    ));
    let bytes = call.message_bytes().unwrap();
    assert_eq!(bytes.len(), 297);
    assert_eq!(&bytes[..8], &[0, 0, 0, 3, 1, 0, 0, 0]);
    assert_eq!(&bytes[184..193], &[1, 0x10, 0xff, 0x53, 0x65, 0, 0, 0, 0]);
    assert_eq!(&bytes[289..], &[0x00, 0xf1, 0x53, 0x65, 0, 0, 0, 0]);
}

#[test]
fn namespace_initialization_starts_at_the_signed_namespace_actor() {
    let namespace = AccountId::new([11; 32]);
    let deployment = AccountId::new([12; 32]);
    let treasury = AccountId::new([13; 32]);
    let call = build_initialize_namespace_invocation(namespace, deployment, 75, treasury);

    assert_eq!(call.destination, Actor::new(namespace, deployment));
    assert_eq!(
        call.signer_grants(),
        [
            Actor::new(namespace, deployment),
            Actor::new(namespace, curve_core::AUTHORITY_PROGRAM_ACCOUNT_ID)
        ]
    );
    assert_eq!(
        call.instruction,
        curve_core::Message::InitializeNamespace {
            namespace,
            protocol_fee_bps: 75,
            treasury,
        }
    );
}
