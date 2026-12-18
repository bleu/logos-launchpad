use std::path::Path;

use clap::Parser;
use common::{HashType, block::TransactionReceipt};
use factory_core::CreationStage;
use launchpad_client::{BuyPolicy, PublicWriteWallet, WriteTransport};
use lee::AccountId;
use lee_core::account::Actor;
use serde_json::Value;

use super::run_command as run_cli;
use super::{
    SALT,
    curve_fixture::{curve_sale, curve_state, curve_write_args, funded_curve_pool},
    id,
    launchpad_transport::{self, FixtureTransport},
    lbp_sale,
    reads::lbp_state,
    run_sale_info, sale_args,
};
use crate::args::Cli;

#[tokio::test(start_paused = true)]
async fn create_token_returns_its_definition_even_when_the_receipt_is_pending() {
    for (receipt, expected_code, status) in [
        (Some(TransactionReceipt::EXEMPT), 0, "executed"),
        (None, 3, "pending"),
    ] {
        let home = tempfile::tempdir().unwrap();
        let program = programs::clock();
        let path = home.path().join("guest.elf");
        std::fs::write(&path, program.elf()).unwrap();
        let hash = HashType([31; 32]);
        let factory = id(2);
        let mut transport = FixtureTransport::default();
        transport.deploy(factory, program.id());
        transport.acknowledge(hash, receipt);
        let (wallet, signer) =
            launchpad_transport::write_wallet(home.path(), transport.clone(), WriteTransport::new);
        let cli = Cli::try_parse_from([
            "launchpad",
            "--json",
            "create-token",
            "--name",
            "BLUE",
            "--total-supply",
            "12000",
            "--token-salt",
            &hex::encode(SALT),
            "--creator",
            &signer.to_string(),
            "--factory-program-path",
            path.to_str().unwrap(),
            "--factory-program-account",
            &factory.to_string(),
        ])
        .unwrap();
        let mut output = Vec::new();
        let code = run_cli(
            cli,
            || -> eyre::Result<FixtureTransport> { panic!("create-token uses the wallet") },
            || Ok(wallet),
            &mut output,
            &mut Vec::new(),
        )
        .await
        .unwrap();
        let result: Value = serde_json::from_slice(&output).unwrap();
        assert_eq!(code, expected_code, "{result}");
        assert_eq!(result["status"], status);
        assert_eq!(result["transaction_hash"], hex::encode(hash));
        assert_eq!(
            result["token_definition"],
            launchpad_client::token_definition_id(factory, signer, SALT).to_string()
        );
        assert_eq!(transport.sent_count(), 1);
    }
}

fn create_sale_args(path: &Path, creator: AccountId, root: Option<&str>) -> Vec<String> {
    let mut args = curve_write_args("create-sale", path, creator);
    let engine = curve_sale().curve_program_id.to_string();
    args.extend(
        [
            "--engine-program-account",
            &engine,
            "--engine",
            "bonding-curve",
            "--allow-early-close",
            "--trade-mode",
            "buy-and-sell",
            "--token-definition",
            &curve_sale().token_definition.to_string(),
            "--uri",
            "ipfs://fixture",
            "--sale-reserve",
            "800",
            "--creator-allocation",
            "50",
            "--virtual-token-reserve",
            "2000",
            "--virtual-collateral-reserve",
            "100",
        ]
        .map(str::to_owned),
    );
    if let Some(root) = root {
        args.extend(["--allowlist-root".into(), root.into()]);
    }
    args
}

#[tokio::test]
async fn create_sale_rejects_supply_overflow_before_loading_the_program_or_wallet() {
    let mut args = create_sale_args(Path::new("missing.elf"), id(8), None);
    let index = args
        .iter()
        .position(|arg| arg == "--creator-allocation")
        .unwrap();
    args[index + 1] = u128::MAX.to_string();
    let (code, output, _) = super::allowlist::run_offline(args).await;
    let result: Value = serde_json::from_slice(&output).unwrap();
    assert_eq!(code, 1, "{result}");
    assert_eq!(result["submission"], "not_sent");
    assert_eq!(result["error"]["category"], "factory_parameters");
}

#[test]
fn curve_creation_rejects_invalid_terms_before_wallet_access() {
    let mut args = create_sale_args(Path::new("unused.elf"), id(8), None);
    args.retain(|arg| arg != "--allow-early-close");
    let cli = Cli::try_parse_from(&args).unwrap();
    let error = cli.validate_route().unwrap_err().to_string();
    assert!(error.contains("end timestamp") && error.contains("close the sale early"));

    args.push("--allow-early-close".into());
    for (limit, valid) in [("19", false), ("20", true)] {
        let mut capped = args.clone();
        capped.extend(["--per-block-token-limit".into(), limit.into()]);
        assert_eq!(
            Cli::try_parse_from(capped)
                .unwrap()
                .validate_route()
                .is_ok(),
            valid
        );
    }
}

#[test]
fn curve_creation_reports_minimum_amounts_for_the_selected_reserves() {
    for (flag, message) in [
        (
            "--sale-reserve",
            "increase the sale allocation to at least 20",
        ),
        ("--per-block-token-limit", "raise it to at least 20"),
    ] {
        let mut args = create_sale_args(Path::new("unused.elf"), id(8), None);
        if let Some(index) = args.iter().position(|arg| arg == flag) {
            args[index + 1] = "19".into();
        } else {
            args.extend([flag.into(), "19".into()]);
        }
        let cli = Cli::try_parse_from(args).unwrap();
        assert!(
            cli.validate_route()
                .unwrap_err()
                .to_string()
                .contains(message)
        );
    }
}

#[test]
fn create_sale_requires_an_explicit_engine() {
    let mut args = create_sale_args(Path::new("unused.elf"), id(8), None);
    args.retain(|arg| arg != "--engine" && arg != "bonding-curve");
    let error = Cli::try_parse_from(args).unwrap_err();
    assert_eq!(
        error.kind(),
        clap::error::ErrorKind::MissingRequiredArgument
    );
    assert!(error.to_string().contains("--engine"));
}

#[test]
fn create_sale_requires_exactly_64_hex_characters_for_an_allowlist_root() {
    for root in ["a".repeat(63), "a".repeat(66), "g".repeat(64)] {
        let error = Cli::try_parse_from(create_sale_args(
            Path::new("unused.elf"),
            id(8),
            Some(&root),
        ))
        .unwrap_err();
        assert_eq!(error.kind(), clap::error::ErrorKind::ValueValidation);
        assert_eq!(error.exit_code(), 2);
        assert!(error.to_string().contains("--allowlist-root"));
    }
}

#[tokio::test]
async fn create_sale_uses_only_the_bundle_policy_in_each_engines_transaction() {
    use launchpad_client::{LbpSale, SaleSelection, allowlist::AllowlistBundle};
    use wallet::WalletSequencerClient;

    let curve = curve_sale();
    let lbp = LbpSale {
        namespace: curve.namespace,
        factory_program_id: curve.factory_program_id,
        namespace_program_id: id(5),
        lbp_program_id: curve.curve_program_id,
        launch_salt: curve.launch_salt,
        token_definition: curve.token_definition,
        collateral_definition: curve.collateral_definition,
    };
    for (engine, selection, extra_args) in [
        ("bonding-curve", SaleSelection::BondingCurve(curve), &[][..]),
        (
            "fixed-price",
            SaleSelection::FixedPrice(lbp),
            FIXED_PRICE_ARGS,
        ),
        ("weighted", SaleSelection::Weighted(lbp), WEIGHTED_ARGS),
    ] {
        let home = tempfile::tempdir().unwrap();
        let program = programs::clock();
        let path = home.path().join("guest.elf");
        std::fs::write(&path, program.elf()).unwrap();
        let bundle = AllowlistBundle::build(selection, &[id(21).to_string()]).unwrap();
        let file = tempfile::NamedTempFile::new_in(home.path()).unwrap();
        serde_json::to_writer(file.as_file(), &bundle).unwrap();
        let hash = HashType([50; 32]);
        let mut transport = FixtureTransport::default();
        transport.deploy(curve.factory_program_id, program.id());
        transport.acknowledge(hash, Some(TransactionReceipt::EXEMPT));
        let (wallet, creator) =
            launchpad_transport::write_wallet(home.path(), transport.clone(), WriteTransport::new);
        let mut args = if engine == "bonding-curve" {
            create_sale_args(&path, creator, None)
        } else {
            lbp_create_args(engine, &path, creator)
        };
        args.extend(extra_args.iter().map(|arg| (*arg).to_owned()));
        args.extend([
            "--allowlist-bundle".into(),
            file.path().to_str().unwrap().into(),
        ]);
        let mut stdout = Vec::new();
        run_cli(
            Cli::try_parse_from(args).unwrap(),
            || -> eyre::Result<FixtureTransport> { panic!("create-sale uses the wallet") },
            || Ok(wallet),
            &mut stdout,
            &mut Vec::new(),
        )
        .await
        .unwrap();

        let (tx, _) = transport
            .get_transaction(hash)
            .await
            .unwrap()
            .unwrap_or_else(|| {
                panic!(
                    "{engine} did not send a creation transaction: {}",
                    String::from_utf8_lossy(&stdout)
                )
            });
        let (_, bytes) = tx.public_call().unwrap();
        let policy = match borsh::from_slice(bytes).unwrap() {
            factory_core::Message::CreateFactoryPool { buy_policy, .. } => buy_policy,
            factory_core::Message::CreateFixedPriceLbp { inputs } => inputs.buy_policy,
            factory_core::Message::CreateWeightedLbp { inputs } => inputs.buy_policy,
            _ => panic!("expected initial sale creation"),
        };
        assert_eq!(policy, BuyPolicy::Allowlist(bundle.policy), "{engine}");
    }
}

#[tokio::test]
async fn create_sale_rejects_bad_bundles_before_opening_a_wallet_or_loading_programs() {
    use launchpad_client::{SaleSelection, allowlist::AllowlistBundle};

    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("allowlist.json");
    let mut args = create_sale_args(Path::new("unused.elf"), id(8), None);
    args.extend(["--allowlist-bundle".into(), path.to_str().unwrap().into()]);
    let address = id(21).to_string();
    let mut bundle = AllowlistBundle::build(
        SaleSelection::BondingCurve(curve_sale()),
        std::slice::from_ref(&address),
    )
    .unwrap();
    bundle.members[0].path.siblings[0][0] ^= 1;
    let tampered = serde_json::to_vec(&bundle).unwrap();
    bundle.members[0].path.siblings[0][0] ^= 1;
    let SaleSelection::BondingCurve(ref mut other) = bundle.sale else {
        unreachable!()
    };
    other.namespace = id(88);
    let wrong_sale = serde_json::to_vec(&bundle).unwrap();
    for (contents, message) in [
        (None, "opening allowlist bundle"),
        (
            Some(serde_json::to_vec(&address).unwrap()),
            "invalid allowlist bundle JSON",
        ),
        (
            Some(wrong_sale),
            "allowlist bundle belongs to a different sale",
        ),
        (Some(tampered), "allowlist membership proof failed"),
    ] {
        if let Some(contents) = contents {
            std::fs::write(&path, contents).unwrap();
        }
        let (code, output, errors) = super::allowlist::run_offline(args.clone()).await;
        assert_eq!(code, 1);
        assert!(errors.is_empty());
        assert!(!String::from_utf8_lossy(&output).contains(&address));
        let result: Value = serde_json::from_slice(&output).unwrap();
        assert_eq!(result["status"], "preparation_failed");
        assert_eq!(result["submission"], "not_sent");
        assert!(
            result["error"]["message"]
                .as_str()
                .unwrap()
                .contains(message),
            "{result}"
        );
    }
}

#[test]
fn create_sale_rejects_two_allowlist_sources() {
    let mut args = create_sale_args(Path::new("unused.elf"), id(8), Some(&"a".repeat(64)));
    args.extend(["--allowlist-bundle".into(), "unused.json".into()]);
    let error = Cli::try_parse_from(args).unwrap_err();
    assert_eq!(error.kind(), clap::error::ErrorKind::ArgumentConflict);
}

async fn run_create_sale(
    mut transport: FixtureTransport,
    root: Option<&str>,
    after_open: impl FnOnce(&mut FixtureTransport, AccountId),
) -> (u8, Value) {
    let program = programs::clock();
    let sale = curve_sale();
    let home = tempfile::tempdir().unwrap();
    let path = home.path().join("guest.elf");
    std::fs::write(&path, program.elf()).unwrap();
    transport.deploy(sale.factory_program_id, program.id());
    let (wallet, signer) =
        launchpad_transport::write_wallet(home.path(), transport.clone(), WriteTransport::new);
    after_open(&mut transport, signer);
    let cli = Cli::try_parse_from(create_sale_args(&path, signer, root)).unwrap();
    let mut output = Vec::new();
    let mut errors = Vec::new();
    let code = run_cli(
        cli,
        || -> eyre::Result<FixtureTransport> { panic!("create-sale uses the wallet") },
        || Ok(wallet),
        &mut output,
        &mut errors,
    )
    .await
    .unwrap();
    assert!(errors.is_empty());
    (code, serde_json::from_slice(&output).unwrap())
}

#[tokio::test]
async fn create_sale_exposes_funded_state_and_only_retries_the_same_allowlist() {
    use wallet::WalletSequencerClient;

    let sale = curve_sale();
    let root = [0xab; 32];
    let root_arg = hex::encode_upper(root);
    let hash = HashType([33; 32]);
    let mut transport = FixtureTransport::default();
    transport.acknowledge(hash, Some(TransactionReceipt::EXEMPT));
    super::save_definition(&mut transport);
    let (code, result) =
        run_create_sale(transport.clone(), Some(&root_arg), |transport, signer| {
            let factory = Actor::new(
                factory_core::compute_factory_pda(sale.namespace, sale.factory_program_id, SALT),
                sale.factory_program_id,
            );
            let mut state = curve_state(sale);
            state.buy_policy = launchpad_client::curve_buy_policy(sale, Some(root));
            state.creation_stage = CreationStage::Active;
            let role = Actor::new(
                state.creator_role_id,
                curve_core::AUTHORITY_PROGRAM_ACCOUNT_ID,
            );
            for (actor, bytes) in [
                (factory, borsh::to_vec(&state).unwrap()),
                (
                    Actor::new(state.pool_id, sale.curve_program_id),
                    borsh::to_vec(&funded_curve_pool(&state, factory)).unwrap(),
                ),
                (
                    role,
                    launchpad_transport::creator_role_state(role, factory, signer),
                ),
            ] {
                transport.save_after_receipt(hash, actor, bytes);
            }
        })
        .await;
    assert_eq!(code, 0, "{result}");
    assert_eq!(result["status"], "executed");
    assert_eq!(result["submission"], "acknowledged");
    assert_eq!(result["transaction_hash"], hex::encode(hash));
    assert_eq!(
        result["executed_transaction_hashes"],
        serde_json::json!([hex::encode(hash)])
    );
    assert_eq!(result["launch_salt"], hex::encode(SALT));
    assert_eq!(result["setup_stage"], "active");
    assert_eq!(result["funded"], true);
    assert_eq!(transport.sent_count(), 1);

    let (tx, _) = transport.get_transaction(hash).await.unwrap().unwrap();
    let (_, message) = tx.public_call().unwrap();
    assert!(matches!(
        borsh::from_slice(message).unwrap(),
        factory_core::Message::CreateFactoryPool { buy_policy: BuyPolicy::Allowlist(policy), .. }
            if policy.root == root
    ));

    let cli = Cli::try_parse_from(sale_args("bonding-curve")).unwrap();
    let mut output = Vec::new();
    let code = run_sale_info(cli, || Ok(transport.clone()), &mut output, &mut Vec::new())
        .await
        .unwrap();
    let result: Value = serde_json::from_slice(&output).unwrap();
    assert_eq!(code, 0, "{result}");
    assert_eq!(result["setup_stage"], "active");
    assert_eq!(
        result["terms"]["buy_policy"]["Allowlist"]["root"],
        serde_json::json!(root)
    );
    assert_eq!(result["pool_observation"]["funded"], true);

    let (code, result) = run_create_sale(transport.clone(), Some(&root_arg), |_, _| {}).await;
    assert_eq!(code, 0, "{result}");
    assert_eq!(result["status"], "no_change");
    assert_eq!(result["submission"], "not_sent");
    assert!(result["transaction_hash"].is_null());
    assert_eq!(result["executed_transaction_hashes"], serde_json::json!([]));
    assert_eq!(result["setup_stage"], "active");
    assert_eq!(result["funded"], true);
    assert_eq!(transport.sent_count(), 1);

    let other_root = hex::encode([0xcd; 32]);
    for root in [Some(other_root.as_str()), None] {
        let (code, result) = run_create_sale(transport.clone(), root, |_, _| {}).await;
        assert_eq!(code, 1, "{result}");
        assert_eq!(result["status"], "preparation_failed");
        assert_eq!(result["submission"], "not_sent");
        assert_eq!(result["error"]["category"], "launch_parameters_mismatch");
        assert_eq!(transport.sent_count(), 1);
    }
}

#[tokio::test(start_paused = true)]
async fn create_sale_preserves_the_acknowledged_hash_without_verified_state() {
    let hash = HashType([34; 32]);
    for (receipt, status, exit) in [
        (None, "pending", 3),
        (
            Some(TransactionReceipt {
                success: false,
                ..TransactionReceipt::EXEMPT
            }),
            "reverted",
            1,
        ),
        (Some(TransactionReceipt::EXEMPT), "verification_failed", 1),
    ] {
        let mut transport = FixtureTransport::default();
        transport.acknowledge(hash, receipt);
        let (code, result) = run_create_sale(transport.clone(), None, |_, _| {}).await;
        assert_eq!(code, exit, "{result}");
        assert_eq!(result["status"], status);
        assert_eq!(result["submission"], "acknowledged");
        assert_eq!(result["transaction_hash"], hex::encode(hash));
        assert!(result.get("setup_stage").is_none());
        assert!(result.get("funded").is_none());
        if status == "verification_failed" {
            assert_eq!(result["error"]["category"], "creation_verification_failed");
            assert_eq!(
                result["executed_transaction_hashes"],
                serde_json::json!([hex::encode(hash)])
            );
        } else {
            assert_eq!(result["executed_transaction_hashes"], serde_json::json!([]));
        }
        assert_eq!(transport.sent_count(), 1);
    }
}

fn lbp_create_args(engine: &str, path: &Path, creator: AccountId) -> Vec<String> {
    [
        "launchpad",
        "create-sale",
        "--json",
        "--namespace",
        &id(1).to_string(),
        "--engine",
        engine,
        "--launch-salt",
        &hex::encode(SALT),
        "--creator",
        &creator.to_string(),
        "--collateral-definition",
        &id(4).to_string(),
        "--factory-program-path",
        path.to_str().unwrap(),
        "--factory-program-account",
        &id(2).to_string(),
        "--engine-program-account",
        &id(3).to_string(),
        "--namespace-program-account",
        &id(5).to_string(),
        "--trade-mode",
        "buy-only",
        "--token-definition",
        &id(51).to_string(),
        "--uri",
        "ipfs://fixture",
        "--sale-reserve",
        "800",
        "--creator-allocation",
        "200",
        "--end-timestamp",
        "100",
    ]
    .map(str::to_owned)
    .into()
}

const FIXED_PRICE_ARGS: &[&str] = &[
    "--price-collateral-units",
    "25",
    "--price-token-units",
    "10",
    "--start-now",
    "0",
];

async fn run_lbp_creation(
    transport: FixtureTransport,
    engine: &str,
    extra_args: &[&str],
    after_open: impl FnOnce(&mut FixtureTransport, AccountId),
) -> (u8, Value) {
    let (code, output) =
        run_lbp_creation_command(transport, engine, extra_args, true, after_open).await;
    (code, serde_json::from_slice(&output).unwrap())
}

async fn run_lbp_creation_command(
    mut transport: FixtureTransport,
    engine: &str,
    extra_args: &[&str],
    json: bool,
    after_open: impl FnOnce(&mut FixtureTransport, AccountId),
) -> (u8, Vec<u8>) {
    let program = programs::clock();
    let home = tempfile::tempdir().unwrap();
    let path = home.path().join("guest.elf");
    std::fs::write(&path, program.elf()).unwrap();
    transport.deploy(id(2), program.id());
    super::save_definition(&mut transport);
    let (wallet, signer) =
        launchpad_transport::write_wallet(home.path(), transport.clone(), WriteTransport::new);
    after_open(&mut transport, signer);
    let mut args = lbp_create_args(engine, &path, signer);
    if !json {
        args.retain(|arg| arg != "--json");
    }
    args.extend(extra_args.iter().map(|arg| (*arg).to_owned()));
    let cli = Cli::try_parse_from(args).unwrap();
    let mut output = Vec::new();
    let mut errors = Vec::new();
    let code = run_cli(
        cli,
        || -> eyre::Result<FixtureTransport> { panic!("create-sale uses the wallet") },
        || Ok(wallet),
        &mut output,
        &mut errors,
    )
    .await
    .unwrap();
    assert!(errors.is_empty(), "{}", String::from_utf8_lossy(&errors));
    (code, output)
}

fn save_lbp_after_receipt(
    transport: &mut FixtureTransport,
    hash: HashType,
    actor: Actor,
    state: &factory_core::LbpLaunchState,
    signer: AccountId,
) {
    let role = Actor::new(
        state.creator_role_id,
        curve_core::AUTHORITY_PROGRAM_ACCOUNT_ID,
    );
    for (account, bytes) in [
        (actor, borsh::to_vec(state).unwrap()),
        (
            Actor::new(state.pool_id, state.lbp_program_id),
            borsh::to_vec(&lbp_sale::funded_pool(actor, state)).unwrap(),
        ),
        (
            role,
            launchpad_transport::creator_role_state(role, actor, signer),
        ),
    ] {
        transport.save_after_receipt(hash, account, bytes);
    }
}

#[tokio::test]
async fn create_sale_verifies_a_fixed_price_start_now_and_its_allowlist() {
    use wallet::WalletSequencerClient;

    let hash = HashType([41; 32]);
    let root = [0xab; 32];
    let (actor, mut state) = lbp_state(false);
    state.creation_stage = factory_core::LbpCreationStage::Complete;
    state.start_timestamp = 0;
    state.buy_policy = BuyPolicy::Allowlist(curve_core::AllowlistPolicy {
        version: 1,
        namespace: *state.namespace.value(),
        sale_policy_id: *state.pool_id.value(),
        root,
    });
    let mut transport = FixtureTransport::default();
    transport.acknowledge(hash, Some(TransactionReceipt::EXEMPT));
    let mut args = FIXED_PRICE_ARGS.to_vec();
    let root_arg = hex::encode(root);
    args.extend(["--allowlist-root", &root_arg]);
    let (code, result) = run_lbp_creation(
        transport.clone(),
        "fixed-price",
        &args,
        |transport, signer| {
            save_lbp_after_receipt(transport, hash, actor, &state, signer);
        },
    )
    .await;
    assert_eq!(code, 0, "{result}");
    assert_eq!(result["status"], "executed");
    assert_eq!(result["transaction_hash"], hex::encode(hash));
    assert_eq!(result["setup_stage"], "complete");
    assert_eq!(result["funded"], true);
    assert_eq!(transport.sent_count(), 1);

    let (tx, _) = transport.get_transaction(hash).await.unwrap().unwrap();
    let (_, bytes) = tx.public_call().unwrap();
    let factory_core::Message::CreateFixedPriceLbp { inputs } = borsh::from_slice(bytes).unwrap()
    else {
        panic!("expected fixed-price creation")
    };
    assert_eq!(
        inputs.start,
        launchpad_client::SaleStart::Now { timestamp: 0 }
    );
    assert_eq!(inputs.buy_policy, state.buy_policy);
    assert_eq!(
        inputs.early_close_policy,
        launchpad_client::EarlyClosePolicy::Disabled
    );

    let (code, result) = run_lbp_creation(transport.clone(), "fixed-price", &args, |_, _| {}).await;
    assert_eq!(code, 0, "{result}");
    assert_eq!(result["status"], "no_change");
    assert_eq!(result["setup_stage"], "complete");
    assert_eq!(result["funded"], true);
    assert_eq!(transport.sent_count(), 1);
}

const WEIGHTED_ARGS: &[&str] = &[
    "--start-at",
    "9",
    "--ending-policy",
    "scheduled",
    "--collateral-seed",
    "100",
    "--token-weight-start",
    "600000000000000000",
    "--token-weight-end",
    "400000000000000000",
];

#[tokio::test]
async fn create_sale_uses_the_explicit_weighted_schedule_and_seed() {
    use wallet::WalletSequencerClient;

    let hash = HashType([42; 32]);
    let (actor, mut state) = lbp_state(true);
    state.creation_stage = factory_core::LbpCreationStage::Complete;
    state.early_close_policy = launchpad_client::EarlyClosePolicy::CreatorControlled;
    state.allocation_release = factory_core::CreatorAllocationRelease::AfterSetup;
    state.creator_allocation_released = true;
    let mut transport = FixtureTransport::default();
    transport.acknowledge(hash, Some(TransactionReceipt::EXEMPT));
    let mut args = WEIGHTED_ARGS.to_vec();
    args.extend(["--allow-early-close", "--allocation-release", "after-setup"]);
    let (code, result) = run_lbp_creation_command(
        transport.clone(),
        "weighted",
        &args,
        false,
        |transport, signer| {
            save_lbp_after_receipt(transport, hash, actor, &state, signer);
        },
    )
    .await;
    let result = String::from_utf8(result).unwrap();
    assert_eq!(code, 0, "{result}");
    assert!(result.starts_with("executed: submission=acknowledged"));
    assert!(result.contains("setup_stage=complete funded=true"));
    assert!(result.contains(&format!("tx_hash={}", hex::encode(hash))));
    assert_eq!(transport.sent_count(), 1);

    let (tx, _) = transport.get_transaction(hash).await.unwrap().unwrap();
    let (_, bytes) = tx.public_call().unwrap();
    let factory_core::Message::CreateWeightedLbp { inputs } = borsh::from_slice(bytes).unwrap()
    else {
        panic!("expected weighted creation")
    };
    assert_eq!((inputs.start_timestamp, inputs.end_timestamp), (9, 100));
    assert_eq!(inputs.collateral_seed, 100);
    assert_eq!(inputs.buy_policy, BuyPolicy::Open);
    assert_eq!(inputs.early_close_policy, state.early_close_policy);
    assert_eq!(
        inputs.allocation_release,
        factory_core::CreatorAllocationRelease::AfterSetup
    );
}

#[tokio::test(start_paused = true)]
async fn create_sale_does_not_report_lbp_funding_without_verified_state() {
    let hash = HashType([43; 32]);
    for (receipt, status, exit) in [
        (None, "pending", 3),
        (
            Some(TransactionReceipt {
                success: false,
                ..TransactionReceipt::EXEMPT
            }),
            "reverted",
            1,
        ),
        (Some(TransactionReceipt::EXEMPT), "verification_failed", 1),
    ] {
        let mut transport = FixtureTransport::default();
        transport.acknowledge(hash, receipt);
        let (code, result) =
            run_lbp_creation(transport.clone(), "weighted", WEIGHTED_ARGS, |_, _| {}).await;
        assert_eq!(code, exit, "{result}");
        assert_eq!(result["status"], status);
        assert_eq!(result["submission"], "acknowledged");
        assert_eq!(result["transaction_hash"], hex::encode(hash));
        assert!(result.get("setup_stage").is_none());
        assert!(result.get("funded").is_none());
        assert_eq!(transport.sent_count(), 1);
    }
}

#[tokio::test]
async fn create_sale_rejects_flags_for_a_different_engine_before_opening_a_wallet() {
    let path = Path::new("unused.elf");
    let mut curve = create_sale_args(path, id(8), None);
    curve.extend(["--start-at".into(), "9".into()]);
    let mut fixed = lbp_create_args("fixed-price", path, id(8));
    fixed.extend(FIXED_PRICE_ARGS.iter().map(|arg| (*arg).into()));
    fixed.extend(["--virtual-token-reserve".into(), "100".into()]);
    let mut weighted = lbp_create_args("weighted", path, id(8));
    weighted.extend(WEIGHTED_ARGS.iter().map(|arg| (*arg).into()));
    weighted.extend(["--price-token-units".into(), "10".into()]);
    for (args, flag) in [
        (curve, "--start-at"),
        (fixed, "--virtual-token-reserve"),
        (weighted, "--price-token-units"),
    ] {
        let mut output = Vec::new();
        let code = run_cli(
            Cli::try_parse_from(args).unwrap(),
            || -> eyre::Result<FixtureTransport> { panic!("invalid options must not connect") },
            || -> eyre::Result<PublicWriteWallet<FixtureTransport>> {
                panic!("invalid options must not open a wallet")
            },
            &mut output,
            &mut Vec::new(),
        )
        .await
        .unwrap();
        let result: Value = serde_json::from_slice(&output).unwrap();
        assert_eq!(code, 1, "{result}");
        assert_eq!(result["submission"], "not_sent");
        assert!(
            result["error"]["message"].as_str().unwrap().contains(flag),
            "{result}"
        );
    }
}
