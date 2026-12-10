use std::{
    fs::File,
    io::{self, IsTerminal, Write},
    path::PathBuf,
};

use clap::Parser;
use eyre::{Context, Result, ensure};
use launchpad_client::{
    SaleSelection, Trade, TradeBound, TradeClient, TradeLimit, TradeRequest, TrustedDeployment,
    WriteTransport,
};
use lee::AccountId;
use serde::Deserialize;
use url::Url;
use wallet::{WalletCore, config::WalletConfig, utils::fetch_config_path};

#[derive(Parser)]
#[command(about = "Buy an exact amount in a public bonding-curve sale with the Rust SDK")]
struct Args {
    #[arg(long)]
    profile: PathBuf,
    #[arg(long)]
    pool: AccountId,
    #[arg(long)]
    participant: AccountId,
    #[arg(long)]
    tokens: u128,
    #[arg(long)]
    max_collateral: u128,
}

#[derive(Deserialize)]
struct DeploymentProfile {
    sequencer_url: Url,
    deployments: Vec<TrustedDeployment>,
}

#[tokio::main]
async fn main() -> Result<()> {
    let args = Args::parse();
    ensure!(args.tokens > 0, "--tokens must be positive");
    ensure!(args.max_collateral > 0, "--max-collateral must be positive");
    let stdin = io::stdin();
    let mut review = io::stderr();
    ensure!(
        stdin.is_terminal() && review.is_terminal(),
        "trade approval requires a terminal"
    );

    let profile: DeploymentProfile =
        serde_json::from_reader(File::open(&args.profile)?).context("read deployment profile")?;
    let config_path =
        fetch_config_path().map_err(|error| eyre::eyre!(error.into_boxed_dyn_error()))?;
    let config: WalletConfig =
        serde_json::from_reader(File::open(config_path)?).context("read test wallet config")?;
    ensure!(
        profile.sequencer_url == config.sequencer.sequencer_addr
            && profile.sequencer_url.username().is_empty()
            && profile.sequencer_url.password().is_none(),
        "use the same endpoint without credentials in the profile and wallet config"
    );
    let client = WalletCore::client_from_config(&config)
        .map_err(|error| eyre::eyre!(error.into_boxed_dyn_error()))?;
    let prepared = TradeClient::new(&client, &profile.deployments)
        .prepare(
            args.pool,
            TradeRequest {
                trade: Trade::BuyExactOutput {
                    tokens: args.tokens,
                },
                limit: Some(TradeLimit::Absolute(args.max_collateral)),
            },
            args.participant,
        )
        .await?;
    let quote = prepared.quote();
    ensure!(
        matches!(quote.sale, SaleSelection::BondingCurve(_)),
        "use an open bonding-curve sale"
    );
    let TradeBound::MaxInput(cap) = quote.bound else {
        eyre::bail!("expected a maximum collateral amount");
    };
    writeln!(review, "Endpoint: {}", profile.sequencer_url)?;
    writeln!(
        review,
        "Pool: {}. Participant: {}.",
        args.pool, args.participant
    )?;
    writeln!(
        review,
        "Buy {} launch tokens. Quoted collateral: {} (includes {} protocol fee). Maximum spend: {cap}. Amounts are in smallest units.",
        quote.amounts.amount_out, quote.amounts.amount_in, quote.amounts.protocol_fee
    )?;
    write!(review, "Submit this trade? [y/N] ")?;
    review.flush()?;
    let mut answer = String::new();
    stdin.read_line(&mut answer)?;
    if !matches!(answer.trim(), "y" | "yes") {
        eyre::bail!("trade declined");
    }

    let transport = WriteTransport::new(client).with_before_send(|hash| {
        let mut progress = io::stderr().lock();
        writeln!(progress, "signed tx_hash={hash}")?;
        progress.flush()
    });
    let wallet = WalletCore::from_env_with_client(transport)
        .map_err(|error| eyre::eyre!(error.into_boxed_dyn_error()))
        .context("open test wallet")?;
    let hash = prepared.submit(&wallet).await?;
    println!("executed tx_hash={hash} base_chain_finality=not_verified");
    Ok(())
}

#[cfg(test)]
mod tests {
    use clap::{Parser, error::ErrorKind};

    use super::Args;

    #[test]
    fn exact_output_buy_requires_an_explicit_maximum_collateral() {
        let result = Args::try_parse_from([
            "public_curve_buy",
            "--profile",
            "test-profile.json",
            "--pool",
            "6nwWVXghdGVydByeMkiVPCu1EiALA2ghU8W8PKUyvZVr",
            "--participant",
            "9gKoKhbykUs7f2sM4M1Sm1omcvMyzXkvuweySY7dzFMf",
            "--tokens",
            "25",
        ]);
        let Err(error) = result else {
            panic!("an exact-output buy needs a maximum collateral amount");
        };
        assert_eq!(error.kind(), ErrorKind::MissingRequiredArgument);
        assert!(error.to_string().contains("--max-collateral"));
    }
}
