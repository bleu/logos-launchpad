use clap::Parser;
use common::{HashType, block::TransactionReceipt};
use launchpad_client::{
    BuyPolicy, SaleSelection, WriteTransport,
    allowlist::{AllowlistBundle, TradeMembership},
};
use serde_json::Value;

use super::{
    FixtureTransport, curve_profile, curve_sale, curve_state, sent_instruction, trade_args,
    trade_fixture_with_policy, write_profile, write_setup_with, write_wallet,
};
use crate::{args::Cli, run_command};

fn allowlisted_curve() -> (FixtureTransport, TradeMembership) {
    let sale = curve_sale();
    let key = lee::PrivateKey::try_new([1; 32]).unwrap();
    let address = lee::AccountId::from(&lee::PublicKey::new_from_private_key(&key));
    let bundle =
        AllowlistBundle::build(SaleSelection::BondingCurve(sale), &[address.to_string()]).unwrap();
    let transport = trade_fixture_with_policy(
        factory_core::TradeMode::BuyAndSell,
        BuyPolicy::Allowlist(bundle.policy),
    );
    let membership = TradeMembership {
        version: 1,
        namespace: sale.namespace,
        pool: curve_state(sale).pool_id,
        address,
        path: bundle.members.into_iter().next().unwrap().path,
    };
    (transport, membership)
}

#[tokio::test]
async fn curve_buys_reuse_one_membership_file_without_printing_it() {
    let (transport, membership) = allowlisted_curve();
    let (mut transport, home) = write_setup_with(transport);
    let path = home.path().join("membership.json");
    let contents = serde_json::to_vec(&membership).unwrap();
    std::fs::write(&path, &contents).unwrap();
    let salt = serde_json::to_string(&membership.path.salt).unwrap();

    for (i, (flags, limit)) in [
        (
            ["--tokens", "400", "--max-collateral", "260"],
            "Maximum spend: 260 collateral",
        ),
        (
            ["--collateral", "256", "--min-tokens", "390"],
            "Minimum receipt: 390 launch tokens",
        ),
    ]
    .into_iter()
    .enumerate()
    {
        let hash = HashType([51 + i as u8; 32]);
        transport.acknowledge(hash, Some(TransactionReceipt::EXEMPT));
        let wallet_home = tempfile::tempdir().unwrap();
        let (wallet, participant) =
            write_wallet(wallet_home.path(), transport.clone(), WriteTransport::new);
        let mut args = trade_args("buy");
        args.extend(
            flags
                .into_iter()
                .chain(["--membership-file", path.to_str().unwrap()])
                .map(str::to_owned),
        );
        let mut output = Vec::new();
        let mut review = Vec::new();
        let code = run_command::<FixtureTransport, _>(
            Cli::try_parse_from(args).unwrap(),
            || panic!("buy must quote through the write wallet client"),
            || Ok(wallet),
            |_| Ok(write_profile(participant)),
            &mut output,
            &mut review,
            |_| {
                assert_eq!(transport.sent_count(), i);
                Ok(true)
            },
        )
        .await
        .unwrap();

        let result: Value = serde_json::from_slice(&output).unwrap();
        assert_eq!(code, 0, "{result}");
        assert_eq!(result["status"], "executed");
        let review = String::from_utf8(review).unwrap();
        assert!(review.contains(limit));
        for text in [&review, std::str::from_utf8(&output).unwrap()] {
            assert!(!text.contains("membership.json"));
            assert!(!text.contains("siblings"));
            assert!(!text.contains(&salt));
        }
        let proof = match (i, sent_instruction(&transport, hash).await) {
            (
                0,
                curve_core::Message::SwapExactOutput {
                    membership,
                    amount_out: 400,
                    max_amount_in: 260,
                    ..
                },
            ) => membership,
            (
                1,
                curve_core::Message::SwapExactInput {
                    membership,
                    amount_in: 256,
                    min_amount_out: 390,
                    ..
                },
            ) => membership,
            _ => panic!("expected the buy with the reviewed limit"),
        };
        assert!(proof.as_ref() == Some(&membership.path));
    }
    assert_eq!(std::fs::read(path).unwrap(), contents);
    assert_eq!(transport.sent_count(), 2);
}

#[tokio::test]
async fn malformed_membership_file_is_rejected_without_showing_the_value() {
    let home = tempfile::tempdir().unwrap();
    let path = home.path().join("membership.json");
    std::fs::write(&path, r#"{"version":"do-not-log-this-value"}"#).unwrap();
    let mut args = trade_args("buy");
    args.extend(
        [
            "--tokens",
            "400",
            "--membership-file",
            path.to_str().unwrap(),
        ]
        .map(str::to_owned),
    );
    let mut output = Vec::new();
    let mut review = Vec::new();
    let code = run_command::<FixtureTransport, FixtureTransport>(
        Cli::try_parse_from(args).unwrap(),
        || panic!("buy must not open a read client"),
        || panic!("malformed file must be rejected before opening a wallet"),
        |_| Ok(curve_profile(None, Some(super::id(10)))),
        &mut output,
        &mut review,
        |_| panic!("malformed file must not ask for approval"),
    )
    .await
    .unwrap();

    let output = std::str::from_utf8(&output).unwrap();
    let result: Value = serde_json::from_str(output).unwrap();
    assert_eq!(code, 1, "{result}");
    assert_eq!(result["status"], "preparation_failed");
    assert_eq!(result["submission"], "not_sent");
    assert!(output.contains("invalid membership file JSON at line 1, column"));
    assert!(!output.contains("do-not-log-this-value"));
    assert!(review.is_empty());
}

#[tokio::test]
async fn unusable_membership_files_stop_the_buy_before_approval() {
    let (allowlisted, valid) = allowlisted_curve();
    let unsupported = TradeMembership {
        version: 2,
        ..valid.clone()
    };
    let other_trader = TradeMembership {
        address: super::id(99),
        ..valid.clone()
    };
    for (transport, membership, category) in [
        (allowlisted.clone(), unsupported, "trade_membership_version"),
        (
            allowlisted,
            other_trader,
            "trade_membership_trader_mismatch",
        ),
        (super::trade_fixture(), valid, "trade_membership_unexpected"),
    ] {
        let (transport, home) = write_setup_with(transport);
        let path = home.path().join("membership.json");
        std::fs::write(&path, serde_json::to_vec(&membership).unwrap()).unwrap();
        let (wallet, participant) =
            write_wallet(home.path(), transport.clone(), WriteTransport::new);
        let mut args = trade_args("buy");
        args.extend(
            [
                "--tokens",
                "400",
                "--membership-file",
                path.to_str().unwrap(),
            ]
            .map(str::to_owned),
        );
        let mut output = Vec::new();
        let mut review = Vec::new();
        let code = run_command::<FixtureTransport, _>(
            Cli::try_parse_from(args).unwrap(),
            || panic!("buy must quote through the write wallet client"),
            || Ok(wallet),
            |_| Ok(write_profile(participant)),
            &mut output,
            &mut review,
            |_| panic!("unusable proof must not ask for approval"),
        )
        .await
        .unwrap();

        let result: Value = serde_json::from_slice(&output).unwrap();
        assert_eq!(code, 1, "{result}");
        assert_eq!(result["status"], "preparation_failed");
        assert_eq!(result["submission"], "not_sent");
        assert_eq!(result["error"]["category"], category);
        assert!(review.is_empty());
        assert_eq!(transport.sent_count(), 0);
    }
}

#[test]
fn sell_rejects_the_membership_file_flag() {
    let mut args = trade_args("sell");
    args.extend(["--tokens", "100", "--membership-file", "membership.json"].map(str::to_owned));
    let error = Cli::try_parse_from(args).unwrap_err();
    assert_eq!(error.kind(), clap::error::ErrorKind::UnknownArgument);
    assert!(error.to_string().contains("--membership-file"));
}
