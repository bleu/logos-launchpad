use clap::Parser;
use launchpad_client::WriteTransport;
use serde_json::Value;

use super::{
    Cli, DeploymentProfile, FixtureTransport, curve_profile, id, run_command, save_curve_profile,
    trade_args, write_profile, write_setup, write_wallet,
};

#[tokio::test]
async fn price_rejects_a_profile_for_another_node_before_reading() {
    let home = tempfile::tempdir().unwrap();
    let path = home.path().join("other-node-profile.json");
    save_curve_profile(&path, None, None);
    let mut args = trade_args("price");
    args.extend(["--tokens", "400", "--profile", path.to_str().unwrap()].map(str::to_owned));
    let mut output = Vec::new();
    let code = run_command::<FixtureTransport, FixtureTransport>(
        Cli::try_parse_from(args).unwrap(),
        || panic!("a mismatched profile must not open the read client"),
        || panic!("price must not open a wallet"),
        |selected| {
            assert_eq!(selected, Some(path.as_path()));
            DeploymentProfile::load(selected.unwrap(), "http://127.0.0.1:8081")
        },
        &mut output,
        &mut Vec::new(),
        |_| panic!("price must not ask for trade approval"),
    )
    .await
    .unwrap();

    let result: Value = serde_json::from_slice(&output).unwrap();
    assert_eq!(code, 1, "{result}");
    assert!(
        result["error"]["message"]
            .as_str()
            .unwrap()
            .contains("deployment profile sequencer URL does not match")
    );
}

#[tokio::test]
async fn buy_does_not_select_an_account_from_the_wallet_if_no_participant_is_set() {
    let mut args = trade_args("buy");
    args.extend(["--tokens", "400"].map(str::to_owned));
    let mut output = Vec::new();
    let code = run_command::<FixtureTransport, FixtureTransport>(
        Cli::try_parse_from(args).unwrap(),
        || panic!("buy must not open a read client"),
        || panic!("buy must reject the missing participant before opening a wallet"),
        |_| Ok(curve_profile(Some(programs::clock().id()), None)),
        &mut output,
        &mut Vec::new(),
        |_| panic!("buy without a participant must not ask for approval"),
    )
    .await
    .unwrap();

    let result: Value = serde_json::from_slice(&output).unwrap();
    assert_eq!(code, 1, "{result}");
    assert_eq!(result["status"], "preparation_failed");
    assert_eq!(result["submission"], "not_sent");
    assert!(
        result["error"]["message"]
            .as_str()
            .unwrap()
            .contains("--participant")
    );
}

#[tokio::test]
async fn buy_does_not_send_if_the_wallet_cannot_sign_for_the_selected_participant() {
    let (transport, home) = write_setup();
    let (wallet, _) = write_wallet(home.path(), transport.clone(), WriteTransport::new);
    let mut args = trade_args("buy");
    args.extend(["--tokens", "400", "--yes"].map(str::to_owned));
    let mut output = Vec::new();
    let code = run_command::<FixtureTransport, _>(
        Cli::try_parse_from(args).unwrap(),
        || panic!("buy must quote through the write wallet client"),
        || Ok(wallet),
        |_| Ok(write_profile(id(90))),
        &mut output,
        &mut Vec::new(),
        |_| panic!("--yes must skip the prompt"),
    )
    .await
    .unwrap();

    let result: Value = serde_json::from_slice(&output).unwrap();
    assert_eq!(code, 1, "{result}");
    assert_eq!(result["status"], "preparation_failed");
    assert_eq!(result["submission"], "not_sent");
    assert_eq!(result["error"]["category"], "public_write_preparation");
    assert_eq!(transport.sent_count(), 0);
}

#[tokio::test]
async fn buy_requires_an_image_pin_and_rejects_a_mismatched_pin_before_sending() {
    for (pin, expected) in [
        (None, "missing_trade_image_pin"),
        (Some([42; 8]), "invocation_image_mismatch"),
    ] {
        let (transport, home) = write_setup();
        let (wallet, participant) =
            write_wallet(home.path(), transport.clone(), WriteTransport::new);
        let mut args = trade_args("buy");
        args.extend(["--tokens", "400", "--yes"].map(str::to_owned));
        let mut output = Vec::new();
        let code = run_command::<FixtureTransport, _>(
            Cli::try_parse_from(args).unwrap(),
            || panic!("buy must quote through the write wallet client"),
            || Ok(wallet),
            |_| Ok(curve_profile(pin, Some(participant))),
            &mut output,
            &mut Vec::new(),
            |_| panic!("--yes must skip the prompt"),
        )
        .await
        .unwrap();

        let result: Value = serde_json::from_slice(&output).unwrap();
        assert_eq!(code, 1, "{result}");
        assert_eq!(result["status"], "preparation_failed");
        assert_eq!(result["submission"], "not_sent");
        assert!(result["transaction_hash"].is_null());
        assert_eq!(result["error"]["category"], expected);
        assert_eq!(transport.sent_count(), 0);
    }
}

#[tokio::test]
async fn buy_rejects_an_explicit_namespace_that_does_not_match_the_pool() {
    let (transport, home) = write_setup();
    let (wallet, participant) = write_wallet(home.path(), transport.clone(), WriteTransport::new);
    let mut args = trade_args("buy");
    args.extend(["--tokens", "400", "--namespace", &id(83).to_string()].map(str::to_owned));
    let mut output = Vec::new();
    let mut review = Vec::new();
    let code = run_command::<FixtureTransport, _>(
        Cli::try_parse_from(args).unwrap(),
        || panic!("buy must quote through the write wallet client"),
        || Ok(wallet),
        |_| Ok(write_profile(participant)),
        &mut output,
        &mut review,
        |_| panic!("a mismatched namespace must not ask for approval"),
    )
    .await
    .unwrap();

    let result: Value = serde_json::from_slice(&output).unwrap();
    assert_eq!(code, 1, "{result}");
    assert_eq!(result["status"], "preparation_failed");
    assert_eq!(result["submission"], "not_sent");
    assert!(
        result["error"]["message"]
            .as_str()
            .unwrap()
            .contains("namespace")
    );
    assert!(review.is_empty());
    assert_eq!(transport.sent_count(), 0);
}
