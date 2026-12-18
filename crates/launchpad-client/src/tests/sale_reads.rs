use factory_core::{CreationStage, LbpCreationStage, SettlementStage};
use lee::AccountId;
use lee_core::account::Actor;

use crate::curve::factory_pool_addresses;
use crate::lbp::lbp_addresses;
use crate::sale_info::{
    PoolProgram, PoolSnapshot, TrustedDeployment, load_sale_info_by_pool, resolve_pool,
};
use crate::{ClientError, SaleInfo, SaleSelection, load_sale_info};

use super::fixtures::{
    lbp_sale, matching_factory_pool, sale, valid_factory_state, valid_lbp_factory_state,
};
use super::{launchpad_transport, lbp_fixture};

#[tokio::test]
async fn reads_saved_curve_terms_before_the_pool_exists() {
    let sale = sale();
    let mut state = valid_factory_state(sale);
    state.creation_stage = CreationStage::Depositing;
    state.settlement_stage = SettlementStage::Unstarted;
    let mut transport = super::fixtures::token_transport();
    transport.save(
        Actor::new(
            factory_pool_addresses(sale).factory,
            sale.factory_program_id,
        ),
        borsh::to_vec(&state).unwrap(),
    );

    let SaleInfo::BondingCurve(info) =
        load_sale_info(&transport, SaleSelection::BondingCurve(sale))
            .await
            .unwrap()
    else {
        panic!("expected bonding-curve terms");
    };
    assert_eq!(info.setup_stage, CreationStage::Depositing);
    assert_eq!(info.terms.sale_inventory, 800);
    assert_eq!(info.terms.deposit, 850);
    assert_eq!(info.terms.total_supply, 12_000);
    assert_eq!(info.terms.mint_authority, Some(AccountId::new([52; 32])));
    assert_eq!(info.terms.current_total_supply, 15_000);
    assert_eq!(info.terms.current_mint_authority, None);
    assert_eq!(info.initial_virtual_collateral_reserve, 100);
    assert!(info.pool.is_none());
}

fn saved_lbp_transport(weighted: bool) -> launchpad_transport::FixtureTransport {
    let sale = lbp_sale();
    let mut state = valid_lbp_factory_state(weighted);
    state.creation_stage = factory_core::LbpCreationStage::Allocated;
    let mut transport = super::fixtures::token_transport();
    transport.save(
        Actor::new(lbp_addresses(sale).factory, sale.factory_program_id),
        borsh::to_vec(&state).unwrap(),
    );
    transport
}

#[tokio::test]
async fn reads_exact_fixed_price_before_pool_setup() {
    let SaleInfo::FixedPrice(info) = load_sale_info(
        &saved_lbp_transport(false),
        SaleSelection::FixedPrice(lbp_sale()),
    )
    .await
    .unwrap() else {
        panic!("expected fixed-price terms");
    };
    assert_eq!(
        info.sale.setup_stage,
        factory_core::LbpCreationStage::Allocated
    );
    assert_eq!(info.sale.terms.creator_allocation, 200);
    assert_eq!(info.price.collateral_units, 25);
    assert_eq!(info.price.token_units, 10);
}

#[tokio::test]
async fn reads_saved_weighted_seed_and_schedule() {
    let SaleInfo::Weighted(info) = load_sale_info(
        &saved_lbp_transport(true),
        SaleSelection::Weighted(lbp_sale()),
    )
    .await
    .unwrap() else {
        panic!("expected weighted terms");
    };
    assert_eq!(
        info.sale.setup_stage,
        factory_core::LbpCreationStage::Allocated
    );
    assert_eq!(info.sale.start_timestamp, 9);
    assert_eq!(info.sale.terms.end_timestamp, Some(100));
    assert_eq!(info.collateral_seed, 100);
    assert_eq!(info.token_weight_start, 500_000_000_000_000_001);
    assert_eq!(info.token_weight_end, 499_999_999_999_999_999);
}

#[tokio::test]
async fn completed_lbp_reads_require_the_canonical_pool() {
    let sale = lbp_sale();
    for (weighted, selection) in [
        (false, SaleSelection::FixedPrice(sale)),
        (true, SaleSelection::Weighted(sale)),
    ] {
        let mut transport = launchpad_transport::FixtureTransport::default();
        let state = valid_lbp_factory_state(weighted);
        assert_eq!(
            state.creation_stage,
            factory_core::LbpCreationStage::Complete
        );
        transport.save(
            Actor::new(lbp_addresses(sale).factory, sale.factory_program_id),
            borsh::to_vec(&state).unwrap(),
        );
        assert!(matches!(
            load_sale_info(&transport, selection).await,
            Err(ClientError::ReadFactoryPool(_))
        ));
    }
}

#[tokio::test]
async fn completed_lbp_reads_reject_substituted_pool_terms() {
    let sale = lbp_sale();
    let factory = Actor::new(lbp_addresses(sale).factory, sale.factory_program_id);
    let mut state = valid_lbp_factory_state(true);
    state.creator_fee_recipient = AccountId::new([17; 32]);
    state.creator_fee_bps = 500;
    let mut pool = lbp_fixture::funded_pool(factory, &state);
    pool.accrued_creator_fees = 3;
    pool.accrued_fees = 7;
    let mut transport = super::fixtures::token_transport();
    transport.save(factory, borsh::to_vec(&state).unwrap());
    let pool_actor = Actor::new(state.pool_id, sale.lbp_program_id);
    transport.save(pool_actor, borsh::to_vec(&pool).unwrap());

    let selection = SaleSelection::Weighted(sale);
    let SaleInfo::Weighted(info) = load_sale_info(&transport, selection).await.unwrap() else {
        panic!("expected weighted terms");
    };
    let observation = info.sale.pool.unwrap();
    assert!(observation.funded);
    assert_eq!(observation.accrued_fees, 7);
    assert_eq!(observation.accrued_creator_fees, 3);
    assert_eq!(
        info.sale.terms.creator_fee_recipient,
        state.creator_fee_recipient
    );
    pool.creator_fee_recipient = AccountId::new([18; 32]);
    transport.save(pool_actor, borsh::to_vec(&pool).unwrap());
    assert!(matches!(
        load_sale_info(&transport, selection).await,
        Err(ClientError::FactorySaleMismatch)
    ));
    pool.creator_fee_recipient = state.creator_fee_recipient;
    pool.start_timestamp = 11;
    transport.save(pool_actor, borsh::to_vec(&pool).unwrap());
    assert!(matches!(
        load_sale_info(&transport, selection).await,
        Err(ClientError::FactorySaleMismatch)
    ));
}

#[tokio::test]
async fn a_shared_factory_address_does_not_identify_the_pricing_engine() {
    let transport = saved_lbp_transport(false);
    for selection in [
        SaleSelection::BondingCurve(sale()),
        SaleSelection::Weighted(lbp_sale()),
    ] {
        assert!(matches!(
            load_sale_info(&transport, selection).await,
            Err(ClientError::SaleEngineMismatch)
        ));
    }
}

#[tokio::test]
async fn active_curve_read_keeps_saved_and_observed_reserves_separate() {
    let sale = sale();
    let state = valid_factory_state(sale);
    let mut pool = matching_factory_pool(&state);
    pool.pool.real_reserve0 = 700;
    pool.pool.virtual_reserve1 = 120;
    let mut transport = super::fixtures::token_transport();
    transport.save(
        Actor::new(
            factory_pool_addresses(sale).factory,
            sale.factory_program_id,
        ),
        borsh::to_vec(&state).unwrap(),
    );
    transport.save(
        Actor::new(state.pool_id, sale.curve_program_id),
        borsh::to_vec(&pool).unwrap(),
    );

    let SaleInfo::BondingCurve(info) =
        load_sale_info(&transport, SaleSelection::BondingCurve(sale))
            .await
            .unwrap()
    else {
        panic!("expected bonding-curve terms");
    };
    assert_eq!(info.initial_virtual_collateral_reserve, 100);
    let pool = info.pool.unwrap();
    assert_eq!(pool.state.virtual_reserve1, 120);
    assert!(pool.funded);
    assert_eq!(pool.tokens_sold, Some(100));
    assert_eq!(pool.state.lifecycle, pool::PoolLifecycle::Open);
}

#[tokio::test]
async fn sale_read_distinguishes_missing_actor_state_from_malformed_bytes() {
    let sale = sale();
    let factory = factory_pool_addresses(sale).factory;
    let selection = SaleSelection::BondingCurve(sale);
    let mut transport = launchpad_transport::FixtureTransport::default();
    transport.save(Actor::new(factory, sale.curve_program_id), vec![1]);
    assert!(matches!(
        load_sale_info(&transport, selection).await,
        Err(ClientError::FactoryLaunchMissing)
    ));
    transport.save(Actor::new(factory, sale.factory_program_id), vec![1]);
    assert!(matches!(
        load_sale_info(&transport, selection).await,
        Err(ClientError::DecodeFactoryState(_))
    ));
}

fn curve_deployment() -> TrustedDeployment {
    let sale = sale();
    TrustedDeployment {
        factory: sale.factory_program_id,
        engine: PoolProgram::BondingCurve {
            program: sale.curve_program_id,
        },
        image_id: Some([7; 8]),
    }
}

fn lbp_deployment() -> TrustedDeployment {
    let sale = lbp_sale();
    TrustedDeployment {
        factory: sale.factory_program_id,
        engine: PoolProgram::Lbp {
            program: sale.lbp_program_id,
            namespace_program: sale.namespace_program_id,
        },
        image_id: None,
    }
}

fn save_actor(
    transport: &mut launchpad_transport::FixtureTransport,
    actor: Actor,
    state: &impl borsh::BorshSerialize,
) {
    transport.save(actor, borsh::to_vec(state).unwrap());
}

#[test]
fn trusted_deployment_json_uses_base58_program_ids_and_an_optional_image_pin() {
    let curve = curve_deployment();
    let json = serde_json::to_value(curve).unwrap();
    assert_eq!(
        json,
        serde_json::json!({
            "factory": curve.factory.to_string(),
            "engine": { "kind": "bonding-curve", "program": sale().curve_program_id.to_string() },
            "image_id": curve.image_id.unwrap(),
        })
    );
    assert_eq!(
        serde_json::from_value::<TrustedDeployment>(json).unwrap(),
        curve
    );

    let lbp = lbp_sale();
    let json = serde_json::json!({
        "factory": lbp.factory_program_id.to_string(),
        "engine": {
            "kind": "lbp",
            "program": lbp.lbp_program_id.to_string(),
            "namespace_program": lbp.namespace_program_id.to_string(),
        },
    });
    assert_eq!(
        serde_json::from_value::<TrustedDeployment>(json).unwrap(),
        lbp_deployment()
    );
}

#[tokio::test]
async fn resolves_curve_pool_using_the_factory_salt_and_trusted_pin() {
    let sale = sale();
    let factory = valid_factory_state(sale);
    let pool = matching_factory_pool(&factory);
    let mut transport = super::fixtures::token_transport();
    save_actor(
        &mut transport,
        Actor::new(pool.owner, sale.factory_program_id),
        &factory,
    );
    save_actor(
        &mut transport,
        Actor::new(factory.pool_id, sale.curve_program_id),
        &pool,
    );
    transport.save(
        Actor::new(factory.pool_id, AccountId::new([9; 32])),
        vec![1],
    );
    let deployment = curve_deployment();
    let resolved = resolve_pool(
        &transport,
        factory.pool_id,
        &[
            TrustedDeployment {
                factory: AccountId::new([8; 32]),
                ..deployment
            },
            lbp_deployment(),
            deployment,
        ],
    )
    .await
    .unwrap();

    assert_eq!(resolved.selection, SaleSelection::BondingCurve(sale));
    assert_eq!(resolved.deployment, deployment);
    let PoolSnapshot::BondingCurve {
        factory: saved_factory,
        pool: saved_pool,
    } = &resolved.snapshot
    else {
        panic!("expected curve snapshot");
    };
    assert_eq!(**saved_factory, factory);
    assert_eq!(**saved_pool, pool);
    let SaleInfo::BondingCurve(info) = resolved.into_sale_info(&transport).await.unwrap() else {
        panic!("expected curve terms");
    };
    assert_eq!(info.terms.pool, factory.pool_id);
    assert!(info.pool.unwrap().funded);
}

#[tokio::test]
async fn resolves_lbp_modes_from_the_saved_factory_and_pool() {
    let sale = lbp_sale();
    let factory_actor = Actor::new(lbp_addresses(sale).factory, sale.factory_program_id);
    for (weighted, selection) in [
        (false, SaleSelection::FixedPrice(sale)),
        (true, SaleSelection::Weighted(sale)),
    ] {
        let factory = valid_lbp_factory_state(weighted);
        let pool = lbp_fixture::funded_pool(factory_actor, &factory);
        let mut transport = super::fixtures::token_transport();
        save_actor(&mut transport, factory_actor, &factory);
        save_actor(
            &mut transport,
            Actor::new(factory.pool_id, sale.lbp_program_id),
            &pool,
        );

        let resolved = resolve_pool(
            &transport,
            factory.pool_id,
            &[curve_deployment(), lbp_deployment()],
        )
        .await
        .unwrap();
        assert_eq!(resolved.selection, selection);
        assert_eq!(resolved.deployment, lbp_deployment());
        let PoolSnapshot::Lbp {
            factory: saved_factory,
            pool: saved_pool,
        } = &resolved.snapshot
        else {
            panic!("expected LBP snapshot");
        };
        assert_eq!(**saved_factory, factory);
        assert_eq!(**saved_pool, pool);
        match resolved.into_sale_info(&transport).await.unwrap() {
            SaleInfo::FixedPrice(info) if !weighted => {
                assert_eq!(info.sale.terms.pool, factory.pool_id);
                assert_eq!(info.price, factory.price);
            }
            SaleInfo::Weighted(info) if weighted => {
                assert_eq!(info.sale.terms.pool, factory.pool_id);
                assert_eq!(info.collateral_seed, 100);
            }
            other => panic!("unexpected sale info: {other:?}"),
        }
    }
}

#[tokio::test]
async fn rejects_missing_unknown_and_ambiguous_pool_slots() {
    let sale = sale();
    let pool = factory_pool_addresses(sale).pool;
    let mut transport = launchpad_transport::FixtureTransport::default();
    let deployments = [curve_deployment(), lbp_deployment()];
    assert!(matches!(resolve_pool(&transport, pool, &deployments).await,
        Err(ClientError::PoolAccountMissing(id)) if id == pool));
    transport.save(Actor::new(pool, AccountId::new([9; 32])), vec![1]);
    assert!(matches!(
        resolve_pool(&transport, pool, &deployments).await,
        Err(ClientError::PoolProgramUnknown)
    ));
    transport.save(Actor::new(pool, sale.curve_program_id), vec![1]);
    assert!(matches!(
        resolve_pool(&transport, pool, &deployments).await,
        Err(ClientError::DecodeFactoryPool(_))
    ));
    transport.save(Actor::new(pool, lbp_sale().lbp_program_id), vec![1]);
    assert!(matches!(
        resolve_pool(&transport, pool, &deployments).await,
        Err(ClientError::PoolDeploymentAmbiguous)
    ));
}

#[tokio::test]
async fn rejects_conflicting_deployments_for_one_actor_slot() {
    let sale = sale();
    let factory = valid_factory_state(sale);
    let pool = matching_factory_pool(&factory);
    let mut transport = launchpad_transport::FixtureTransport::default();
    save_actor(
        &mut transport,
        Actor::new(factory.pool_id, sale.curve_program_id),
        &pool,
    );
    let deployment = curve_deployment();
    for conflict in [
        TrustedDeployment {
            image_id: None,
            ..deployment
        },
        TrustedDeployment {
            engine: PoolProgram::Lbp {
                program: sale.curve_program_id,
                namespace_program: sale.curve_program_id,
            },
            ..deployment
        },
    ] {
        assert!(matches!(
            resolve_pool(&transport, factory.pool_id, &[deployment, conflict]).await,
            Err(ClientError::PoolDeploymentAmbiguous)
        ));
    }
}

#[tokio::test]
async fn rejects_untrusted_curve_factory() {
    let sale = sale();
    let factory = valid_factory_state(sale);
    let pool = matching_factory_pool(&factory);
    let mut transport = launchpad_transport::FixtureTransport::default();
    let actor = Actor::new(factory.pool_id, sale.curve_program_id);
    save_actor(&mut transport, actor, &pool);
    let untrusted = TrustedDeployment {
        factory: AccountId::new([8; 32]),
        ..curve_deployment()
    };
    assert!(matches!(
        resolve_pool(&transport, actor.account_id, &[untrusted]).await,
        Err(ClientError::PoolDeploymentUntrusted)
    ));
}

#[tokio::test]
async fn rejects_invalid_curve_factory_pointer_or_pool_address() {
    let sale = sale();
    let mut factory = valid_factory_state(sale);
    let mut pool = matching_factory_pool(&factory);
    let mut transport = launchpad_transport::FixtureTransport::default();
    let factory_actor = Actor::new(pool.owner, sale.factory_program_id);
    let pool_actor = Actor::new(factory.pool_id, sale.curve_program_id);
    let deployments = [curve_deployment()];
    save_actor(&mut transport, pool_actor, &pool);
    save_actor(
        &mut transport,
        Actor::new(pool.owner, sale.curve_program_id),
        &factory,
    );
    assert!(matches!(
        resolve_pool(&transport, pool_actor.account_id, &deployments).await,
        Err(ClientError::FactoryLaunchMissing)
    ));

    save_actor(&mut transport, factory_actor, &factory);
    let wrong_pool = AccountId::new([8; 32]);
    save_actor(
        &mut transport,
        Actor::new(wrong_pool, sale.curve_program_id),
        &pool,
    );
    assert!(matches!(
        resolve_pool(&transport, wrong_pool, &deployments).await,
        Err(ClientError::FactorySaleMismatch)
    ));

    pool.owner_program.1[0] ^= 1;
    save_actor(&mut transport, pool_actor, &pool);
    assert!(matches!(
        resolve_pool(&transport, pool_actor.account_id, &deployments).await,
        Err(ClientError::FactorySaleMismatch)
    ));

    pool.owner_program.1[0] ^= 1;
    save_actor(&mut transport, pool_actor, &pool);
    factory.launch_salt[0] ^= 1;
    save_actor(&mut transport, factory_actor, &factory);
    assert!(matches!(
        resolve_pool(&transport, pool_actor.account_id, &deployments).await,
        Err(ClientError::FactorySaleMismatch)
    ));
}

#[tokio::test]
async fn rejects_lbp_with_an_untrusted_or_mismatched_namespace_program() {
    let sale = lbp_sale();
    let factory_actor = Actor::new(lbp_addresses(sale).factory, sale.factory_program_id);
    let mut factory = valid_lbp_factory_state(true);
    let pool_actor = Actor::new(factory.pool_id, sale.lbp_program_id);
    let mut pool = lbp_fixture::funded_pool(factory_actor, &factory);
    let mut transport = launchpad_transport::FixtureTransport::default();
    let other_program = AccountId::new([8; 32]);
    let deployments = [lbp_deployment()];

    pool.namespace_program_id = other_program;
    save_actor(&mut transport, pool_actor, &pool);
    assert!(matches!(
        resolve_pool(&transport, pool_actor.account_id, &deployments).await,
        Err(ClientError::PoolDeploymentUntrusted)
    ));

    pool.namespace_program_id = sale.namespace_program_id;
    factory.namespace_program_id = other_program;
    save_actor(&mut transport, pool_actor, &pool);
    save_actor(&mut transport, factory_actor, &factory);
    assert!(matches!(
        resolve_pool(&transport, pool_actor.account_id, &deployments).await,
        Err(ClientError::FactorySaleMismatch)
    ));
}

#[tokio::test]
async fn rejects_lbp_pool_with_wrong_mode_or_seed() {
    let sale = lbp_sale();
    let factory_actor = Actor::new(lbp_addresses(sale).factory, sale.factory_program_id);
    let factory = valid_lbp_factory_state(true);
    let pool_actor = Actor::new(factory.pool_id, sale.lbp_program_id);
    let mut pool = lbp_fixture::funded_pool(factory_actor, &factory);
    let mut transport = launchpad_transport::FixtureTransport::default();
    let deployments = [lbp_deployment()];
    save_actor(&mut transport, factory_actor, &factory);
    pool.factory_seed[0] ^= 1;
    save_actor(&mut transport, pool_actor, &pool);
    assert!(matches!(
        resolve_pool(&transport, pool_actor.account_id, &deployments).await,
        Err(ClientError::FactorySaleMismatch)
    ));

    pool.factory_seed[0] ^= 1;
    pool.mode = lbp_core::PoolMode::FixedPrice;
    save_actor(&mut transport, pool_actor, &pool);
    assert!(matches!(
        resolve_pool(&transport, pool_actor.account_id, &deployments).await,
        Err(ClientError::FactorySaleMismatch)
    ));
}

#[tokio::test]
async fn sale_info_by_pool_reports_unfunded_setup() {
    let sale = sale();
    let mut factory = valid_factory_state(sale);
    factory.creation_stage = CreationStage::PoolPrepared;
    factory.settlement_stage = SettlementStage::Unstarted;
    let mut pool = matching_factory_pool(&factory);
    pool.funded = false;
    let mut transport = super::fixtures::token_transport();
    save_actor(
        &mut transport,
        Actor::new(pool.owner, sale.factory_program_id),
        &factory,
    );
    save_actor(
        &mut transport,
        Actor::new(factory.pool_id, sale.curve_program_id),
        &pool,
    );
    let SaleInfo::BondingCurve(info) =
        load_sale_info_by_pool(&transport, factory.pool_id, &[curve_deployment()])
            .await
            .unwrap()
    else {
        panic!("expected curve terms");
    };
    assert_eq!(info.setup_stage, CreationStage::PoolPrepared);
    let observed = info.pool.unwrap();
    assert!(!observed.funded);
    assert_eq!(observed.tokens_sold, None);

    let sale = lbp_sale();
    let factory_actor = Actor::new(lbp_addresses(sale).factory, sale.factory_program_id);
    let mut factory = valid_lbp_factory_state(false);
    let pool_actor = Actor::new(factory.pool_id, sale.lbp_program_id);
    let mut pool = lbp_fixture::funded_pool(factory_actor, &factory);
    pool.funded = false;
    save_actor(&mut transport, pool_actor, &pool);
    for stage in [LbpCreationStage::PoolPrepared, LbpCreationStage::Complete] {
        factory.creation_stage = stage;
        save_actor(&mut transport, factory_actor, &factory);
        let SaleInfo::FixedPrice(info) =
            load_sale_info_by_pool(&transport, pool_actor.account_id, &[lbp_deployment()])
                .await
                .unwrap()
        else {
            panic!("expected fixed-price terms");
        };
        assert_eq!(info.sale.setup_stage, stage);
        assert!(!info.sale.pool.unwrap().funded);
    }

    factory.creation_stage = LbpCreationStage::Allocated;
    save_actor(&mut transport, factory_actor, &factory);
    assert!(matches!(
        resolve_pool(&transport, pool_actor.account_id, &[lbp_deployment()]).await,
        Err(ClientError::FactorySaleMismatch)
    ));
}
