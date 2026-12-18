use launchpad_client::PublicWriteWallet;
use lee::AccountId;

use crate::args::Cli;

#[path = "../../verify/fixtures/lbp_sale.rs"]
mod lbp_sale;

mod allowlist;
mod creation;
mod curve_fixture;
mod launchpad_transport;
mod lbp_trades;
mod lifecycle;
mod namespace_writes;
mod reads;
mod trades;
mod tx_status;

pub(super) use launchpad_transport::FixtureTransport;

const SALT: [u8; 32] = [0x11; 32];

fn id(byte: u8) -> AccountId {
    AccountId::new([byte; 32])
}

fn save_definition(node: &mut FixtureTransport) {
    use curve_core::token_custody::{
        token::{TokenDefinition, TokenState},
        token_actor,
    };
    let token = TokenState::Definition(TokenDefinition {
        name: "Fixture".into(),
        total_supply: 12_000,
        authority: Some(id(52)),
    });
    node.save(token_actor(id(51)), borsh::to_vec(&token).unwrap());
}

fn sale_args(engine: &str) -> Vec<String> {
    [
        "launchpad".into(),
        "--namespace".into(),
        id(1).to_string(),
        "--json".into(),
        "sale-info".into(),
        "--engine".into(),
        engine.into(),
        "--launch-salt".into(),
        hex::encode(SALT),
        "--token-definition".into(),
        id(51).to_string(),
        "--collateral-definition".into(),
        id(4).to_string(),
        "--factory-program-account".into(),
        id(2).to_string(),
        "--engine-program-account".into(),
        id(3).to_string(),
    ]
    .into()
}

async fn run_command(
    cli: Cli,
    read_client: impl FnOnce() -> eyre::Result<FixtureTransport>,
    open_wallet: impl FnOnce() -> eyre::Result<PublicWriteWallet<FixtureTransport>>,
    output: &mut impl std::io::Write,
    errors: &mut impl std::io::Write,
) -> std::io::Result<u8> {
    crate::run_command(
        cli,
        read_client,
        open_wallet,
        |_| panic!("this command must not load a deployment profile"),
        output,
        errors,
        |_| panic!("this command must not ask for trade approval"),
    )
    .await
}

async fn run_sale_info(
    cli: Cli,
    read_client: impl FnOnce() -> eyre::Result<FixtureTransport>,
    output: &mut impl std::io::Write,
    errors: &mut impl std::io::Write,
) -> std::io::Result<u8> {
    run_command(
        cli,
        read_client,
        || -> eyre::Result<PublicWriteWallet<FixtureTransport>> {
            panic!("sale-info must not open a wallet")
        },
        output,
        errors,
    )
    .await
}
