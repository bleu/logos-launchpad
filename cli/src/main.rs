//! The `launchpad` binary. Argument parsing belongs here; wallet handling,
//! account derivation, quoting, and transaction construction belong in
//! `launchpad-client`.

#![cfg_attr(not(test), warn(unused_crate_dependencies))]

use std::{
    cell::LazyCell,
    io::{self, IsTerminal, Write},
    path::{Path, PathBuf},
    sync::Mutex,
    time::{SystemTime, UNIX_EPOCH},
};

use clap::Parser;
use eyre::{Context, Result};
use launchpad_client::{
    AccountLocation, CreatorHandoverAction, NamespaceAction, NamespaceHandoverAction,
    ProgramHandle, PublicWriteWallet, Trade, WriteTransport, load_curve_config, load_sale_info,
    load_sale_info_by_pool, submit_namespace_action, submit_namespace_handover,
};
use wallet::{WalletCore, WalletSequencerClient, config::WalletConfig};

mod allowlist;
mod args;
mod distribution;
mod lifecycle;
mod profile;
mod sale_info;
mod trade;
mod tx_status;
mod write_result;

use args::{Cli, Command, ConfigArgs, DistributionCommand};
use profile::DeploymentProfile;
use write_result::WriteSuccess;

#[cfg(test)]
mod command_tests;
#[cfg(test)]
mod error_tests;

#[derive(Debug, Clone, Copy, PartialEq, Eq, thiserror::Error, strum::IntoStaticStr)]
#[strum(serialize_all = "snake_case")]
enum ErrorCategory {
    #[error("slippage_floor")]
    SlippageFloor,
    #[error("slippage_cap")]
    SlippageCap,
    #[error("sale_reserve_overshoot")]
    SaleReserveOvershoot,
    #[error("collateral_reserve_overshoot")]
    CollateralReserveOvershoot,
    #[error("general")]
    General,
}

#[tokio::main]
async fn main() -> std::process::ExitCode {
    let wallet_config = LazyCell::new(read_wallet_config);
    let config = || {
        wallet_config
            .as_ref()
            .map_err(|error| eyre::eyre!("{error:#}"))
    };
    let result = run_command(
        Cli::parse(),
        || read_client(&config()?.1),
        || open_wallet(&config()?.1),
        |override_path| {
            let (wallet_path, config) = config()?;
            // TODO: Ship a trusted default profile with the first deployment. Keep --profile as an override.
            let default_path = wallet_path.with_file_name(profile::DEFAULT_FILENAME);
            DeploymentProfile::load(
                override_path.unwrap_or(&default_path),
                config.sequencer.sequencer_addr.as_str(),
            )
        },
        &mut io::stdout(),
        &mut io::stderr(),
        |review| {
            let stdin = io::stdin();
            let input = (stdin.is_terminal() && io::stderr().is_terminal()).then(|| stdin.lock());
            trade::confirm(review, input)
        },
    )
    .await;
    match result {
        Ok(code) => std::process::ExitCode::from(code),
        Err(error) => {
            let _ = writeln!(io::stderr(), "Error writing command result: {error}");
            std::process::ExitCode::FAILURE
        }
    }
}

fn read_wallet_config() -> Result<(PathBuf, WalletConfig)> {
    use wallet::utils::fetch_config_path;
    let path = fetch_config_path().map_err(|error| eyre::eyre!(error.into_boxed_dyn_error()))?;
    let config = match std::fs::File::open(&path) {
        Ok(file) => serde_json::from_reader::<_, WalletConfig>(io::BufReader::new(file)),
        Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(WalletConfig::default()),
        Err(error) => return Err(error).wrap_err_with(|| format!("opening {}", path.display())),
    }
    .wrap_err_with(|| format!("reading {}", path.display()))?;
    Ok((path, config))
}

fn read_client(config: &WalletConfig) -> Result<impl WalletSequencerClient> {
    WalletCore::client_from_config(config)
        .map_err(|error| eyre::eyre!(error.into_boxed_dyn_error()))
}

fn open_wallet(config: &WalletConfig) -> Result<PublicWriteWallet<impl WalletSequencerClient>> {
    WalletCore::from_env_with_client(public_write_transport(read_client(config)?, io::stderr()))
        .map_err(|error| eyre::eyre!(error.into_boxed_dyn_error()))
        .context("opening the project wallet")
}

fn public_write_transport<C>(
    client: C,
    progress: impl Write + Send + 'static,
) -> WriteTransport<C> {
    let progress = Mutex::new(progress);
    WriteTransport::new(client).with_before_send(move |hash| {
        let mut progress = progress
            .lock()
            .map_err(|_| io::Error::other("cannot access transaction hash output"))?;
        writeln!(progress, "signed tx_hash={hash}")?;
        progress.flush()
    })
}

async fn run_command<R: WalletSequencerClient, C: WalletSequencerClient>(
    cli: Cli,
    read_client: impl FnOnce() -> Result<R>,
    open_wallet: impl FnOnce() -> Result<PublicWriteWallet<C>>,
    load_profile: impl FnOnce(Option<&Path>) -> Result<DeploymentProfile>,
    output: &mut impl Write,
    errors: &mut impl Write,
    approve: impl FnOnce(&mut dyn Write) -> Result<bool>,
) -> io::Result<u8> {
    let json = cli.json;
    let fee_collection_sales = match &cli.command {
        Command::CollectFees(args) => Some(args.sales.clone()),
        _ => None,
    };
    let token_definition = match &cli.command {
        Command::CreateToken(args) => Some(launchpad_client::token_definition_id(
            args.factory_program_account,
            args.creator.account_id(),
            args.token_salt,
        )),
        _ => None,
    };
    let show_pending_hint = matches!(
        cli.command,
        Command::CreateToken(_)
            | Command::CollectFees(_)
            | Command::FreezeNamespace(_)
            | Command::UnfreezeNamespace(_)
            | Command::PauseSale(_)
            | Command::ResumeSale(_)
            | Command::CloseSale(_)
            | Command::NominateCreator(_)
            | Command::AcceptCreator(_)
            | Command::Claim(_)
            | Command::Withdraw(_)
            | Command::Graduate(_)
    );
    let public_write = show_pending_hint
        || matches!(
            cli.command,
            Command::Configure(_)
                | Command::UpdateFee(_)
                | Command::UpdateTreasury(_)
                | Command::NominateAdmin(_)
                | Command::AcceptAdmin(_)
                | Command::RenounceAdmin(_)
                | Command::CreateSale(_)
                | Command::Buy(_)
                | Command::Sell(_)
                | Command::Distribution {
                    command: DistributionCommand::Initialize { .. }
                        | DistributionCommand::Remaining { .. },
                }
        );
    let result = if let Command::TxStatus { hash } = cli.command {
        match read_client() {
            Ok(client) => return tx_status::show(&client, hash, json, output).await,
            Err(error) => Err(error),
        }
    } else {
        run(
            cli,
            read_client,
            open_wallet,
            load_profile,
            output,
            errors,
            approve,
        )
        .await
    };
    match result {
        Ok(result) => {
            if let Some(result) = result {
                result.write(json, output)?;
            }
            Ok(0)
        }
        Err(error) => {
            use launchpad_client::ClientError;
            let (source, executed) = match error.downcast_ref::<ClientError>() {
                Some(ClientError::WriteInterrupted {
                    executed_hashes,
                    source,
                }) => (Some(source.as_ref()), executed_hashes.as_slice()),
                Some(source @ ClientError::CreationVerificationFailed { hash, .. }) => {
                    (Some(source), std::slice::from_ref(hash))
                }
                source => (source, &[][..]),
            };
            let write_failure = match source {
                Some(ClientError::PublicWritePending {
                    hash, acknowledged, ..
                }) => {
                    let submission = if *acknowledged {
                        "acknowledged"
                    } else {
                        "unknown"
                    };
                    Some(("pending", submission, Some(*hash), 3))
                }
                Some(ClientError::PublicWriteReverted { hash }) => {
                    Some(("reverted", "acknowledged", Some(*hash), 1))
                }
                Some(ClientError::CreationVerificationFailed { hash, .. }) => {
                    Some(("verification_failed", "acknowledged", Some(*hash), 1))
                }
                Some(ClientError::PublicWriteRejected(_)) => {
                    Some(("rejected", "not_sent", None, 1))
                }
                _ if error.is::<trade::TradeDeclined>() => Some(("cancelled", "not_sent", None, 1)),
                _ if public_write => Some(("preparation_failed", "not_sent", None, 1)),
                _ => None,
            };
            if let Some((status, submission, hash, code)) = write_failure {
                let hash = hash.map(hex::encode);
                let executed = executed.iter().map(hex::encode).collect::<Vec<_>>();
                let token_definition = token_definition.filter(|_| status == "pending");
                let sales = fee_collection_sales.filter(|_| hash.is_some());
                if json {
                    let (category, message) = if executed.is_empty() {
                        (command_error_category(&error), error.to_string())
                    } else {
                        let cause = source.expect("interrupted write has a cause");
                        (cause.into(), cause.to_string())
                    };
                    let mut view = serde_json::json!({
                        "status": status,
                        "submission": submission,
                        "transaction_hash": hash,
                        "executed_transaction_hashes": executed,
                        "error": { "category": category, "message": message },
                    });
                    if let Some(id) = token_definition {
                        view["token_definition"] = serde_json::json!(id.to_string());
                    }
                    if let Some(sales) = &sales {
                        view["sales"] = serde_json::json!(write_result::sale_addresses(sales));
                    }
                    writeln!(output, "{view}")?;
                } else {
                    write!(errors, "{status}: submission={submission}")?;
                    if let Some(hash) = &hash {
                        write!(errors, " tx_hash={hash}")?;
                    }
                    if let Some(sales) = &sales {
                        write!(
                            errors,
                            " sales={}",
                            write_result::sale_addresses(sales).join(",")
                        )?;
                    }
                    if let Some(id) = token_definition {
                        write!(errors, " token_definition={id}")?;
                    }
                    writeln!(errors, ": {error:#}")?;
                    for executed_hash in executed {
                        writeln!(errors, "executed tx_hash={executed_hash}")?;
                    }
                }
                if let Some(hash) = hash.filter(|_| status == "pending" && show_pending_hint) {
                    // A failed hint must not change a pending result into a failure.
                    let _ = writeln!(errors, "Before sending a replacement, check this transaction: launchpad tx-status {hash}")
                        .and_then(|()| errors.flush());
                }
                return Ok(code);
            }
            if json {
                let view = serde_json::json!({
                    "status": "error",
                    "error": {
                        "category": command_error_category(&error),
                        "message": error.to_string(),
                    },
                });
                writeln!(output, "{view}")?;
            } else {
                writeln!(errors, "Error: {error:#}")?;
            }
            Ok(1)
        }
    }
}

async fn run<R: WalletSequencerClient, C: WalletSequencerClient>(
    cli: Cli,
    read_client: impl FnOnce() -> Result<R>,
    open_wallet: impl FnOnce() -> Result<PublicWriteWallet<C>>,
    load_profile: impl FnOnce(Option<&Path>) -> Result<DeploymentProfile>,
    output: &mut impl Write,
    errors: &mut impl Write,
    approve: impl FnOnce(&mut dyn Write) -> Result<bool>,
) -> Result<Option<WriteSuccess>> {
    let json = cli.json;
    cli.validate_route()?;
    if let Command::Distribution { command } = &cli.command
        && distribution::run_offline(command, json, output)?
    {
        return Ok(None);
    }
    let namespace = cli.namespace.map(AccountLocation::account_id);
    let require_namespace = || {
        namespace.ok_or_else(|| {
            eyre::eyre!("--namespace is required; use the stable namespace AccountId")
        })
    };
    let receipt = match cli.command {
        Command::Distribution { command } => {
            distribution::run(require_namespace()?, command, open_wallet).await?
        }
        Command::CreateToken(args) => {
            let factory =
                load_deployment(&args.factory_program_path, args.factory_program_account)?;
            let wallet = open_wallet()?;
            let receipt = launchpad_client::create_token(
                &wallet,
                &factory,
                args.creator,
                args.token_salt,
                args.name,
                args.total_supply,
            )
            .await?;
            WriteSuccess::token(receipt)
        }
        Command::CreateSale(args) => {
            lifecycle::create_sale(require_namespace()?, *args, open_wallet).await?
        }
        Command::CollectFees(args) => {
            lifecycle::collect_fees(require_namespace()?, args, open_wallet, errors).await?
        }
        Command::PauseSale(args) => {
            lifecycle::set_sale_paused(require_namespace()?, args, true, open_wallet).await?
        }
        Command::ResumeSale(args) => {
            lifecycle::set_sale_paused(require_namespace()?, args, false, open_wallet).await?
        }
        Command::CloseSale(args) => {
            lifecycle::close_sale(require_namespace()?, args, open_wallet).await?
        }
        Command::NominateCreator(args) => {
            lifecycle::creator_handover(
                require_namespace()?,
                args.handover,
                CreatorHandoverAction::Nominate {
                    creator: args.creator,
                    next: args.nomination.next(),
                },
                open_wallet,
            )
            .await?
        }
        Command::AcceptCreator(args) => {
            lifecycle::creator_handover(
                require_namespace()?,
                args.handover,
                CreatorHandoverAction::Accept {
                    nominee: args.nominee,
                },
                open_wallet,
            )
            .await?
        }
        Command::Withdraw(args) => {
            lifecycle::withdraw_factory_proceeds(require_namespace()?, args, open_wallet).await?
        }
        Command::Graduate(args) => {
            lifecycle::graduate(require_namespace()?, args, open_wallet).await?
        }
        Command::Claim(args) => {
            lifecycle::claim_creator_allocation(require_namespace()?, args, open_wallet).await?
        }
        Command::Buy(args) => {
            let (trade, limit) = match (args.tokens, args.collateral) {
                (Some(tokens), None) => (Trade::BuyExactOutput { tokens }, args.max_collateral),
                (None, Some(collateral)) => (Trade::BuyExactInput { collateral }, args.min_tokens),
                _ => eyre::bail!("provide exactly one of --tokens or --collateral"),
            };
            let profile = load_profile(args.trade.target.profile.as_deref())?;
            trade::execute(
                namespace,
                args.trade,
                trade::TradeOrder {
                    trade,
                    absolute_limit: limit,
                    membership_file: args.membership_file,
                },
                &profile,
                open_wallet,
                errors,
                approve,
            )
            .await?
        }
        Command::PrivateBuy(args) => {
            return trade::private_buy(require_namespace()?, args)
                .await
                .map(|()| None);
        }
        Command::Sell(args) => {
            let (trade, limit) = match (args.tokens, args.collateral) {
                (Some(tokens), None) => (Trade::SellExactInput { tokens }, args.min_collateral),
                (None, Some(collateral)) => {
                    (Trade::SellExactOutput { collateral }, args.max_tokens)
                }
                _ => eyre::bail!("provide exactly one of --tokens or --collateral"),
            };
            let profile = load_profile(args.trade.target.profile.as_deref())?;
            trade::execute(
                namespace,
                args.trade,
                trade::TradeOrder {
                    trade,
                    absolute_limit: limit,
                    membership_file: None,
                },
                &profile,
                open_wallet,
                errors,
                approve,
            )
            .await?
        }
        Command::Price(args) => {
            let profile = load_profile(args.target.profile.as_deref())?;
            trade::price(namespace, args, &profile, &read_client()?, json, output).await?;
            return Ok(None);
        }
        Command::BuildAllowlist(args) => {
            allowlist::build(require_namespace()?, args, json, output)?;
            return Ok(None);
        }
        Command::TxStatus { .. } => unreachable!(),
        Command::SaleInfo(args) => {
            let info = if let Some(pool) = args.pool {
                let profile = load_profile(args.profile.as_deref())?;
                load_sale_info_by_pool(&read_client()?, pool, &profile.deployments).await?
            } else {
                let selection = args
                    .identity
                    .ok_or_else(|| eyre::eyre!("provide --pool or an explicit sale identity"))?
                    .selection(require_namespace()?)?;
                load_sale_info(&read_client()?, selection).await?
            };
            sale_info::show(info, namespace, json, output)?;
            return Ok(None);
        }
        Command::Configure(args) => configure(require_namespace()?, args, open_wallet).await?,
        Command::NamespaceInfo(args) => {
            let namespace = require_namespace()?;
            let config =
                load_curve_config(namespace, &read_client()?, args.curve_program_account).await?;
            writeln!(
                output,
                "{}",
                serde_json::json!({
                    "namespace": namespace.to_string(),
                    "protocol_fee_bps": config.protocol_fee_bps,
                    "treasury": config.treasury.to_string(),
                    "emergency_authority": config.emergency.authority().to_string(),
                    "frozen": config.emergency.is_frozen,
                })
            )?;
            return Ok(None);
        }
        Command::FreezeNamespace(args) => {
            namespace_write(
                require_namespace()?,
                &args.curve_program_path,
                args.curve_program_account,
                NamespaceAction::SetFrozen { frozen: true },
                open_wallet,
            )
            .await?
        }
        Command::UnfreezeNamespace(args) => {
            namespace_write(
                require_namespace()?,
                &args.curve_program_path,
                args.curve_program_account,
                NamespaceAction::SetFrozen { frozen: false },
                open_wallet,
            )
            .await?
        }
        Command::UpdateFee(args) => {
            namespace_write(
                require_namespace()?,
                &args.authority.curve_program_path,
                args.authority.curve_program_account,
                NamespaceAction::UpdateFee {
                    admin: args.authority.admin,
                    protocol_fee_bps: args.protocol_fee_bps,
                },
                open_wallet,
            )
            .await?
        }
        Command::UpdateTreasury(args) => {
            namespace_write(
                require_namespace()?,
                &args.authority.curve_program_path,
                args.authority.curve_program_account,
                NamespaceAction::UpdateTreasury {
                    admin: args.authority.admin,
                    treasury: args.treasury,
                },
                open_wallet,
            )
            .await?
        }
        Command::NominateAdmin(args) => {
            namespace_handover(
                require_namespace()?,
                args.handover,
                NamespaceHandoverAction::Nominate {
                    admin: args.admin,
                    next: args.nomination.next(),
                },
                open_wallet,
            )
            .await?
        }
        Command::AcceptAdmin(args) => {
            namespace_handover(
                require_namespace()?,
                args.handover,
                NamespaceHandoverAction::Accept {
                    nominee: args.nominee,
                },
                open_wallet,
            )
            .await?
        }
        Command::RenounceAdmin(args) => {
            if !args.confirm_renounce {
                eyre::bail!(
                    "renounce-admin permanently removes the namespace administrator; pass --confirm-renounce to proceed"
                );
            }
            namespace_write(
                require_namespace()?,
                &args.authority.curve_program_path,
                args.authority.curve_program_account,
                NamespaceAction::RenounceAdmin {
                    admin: args.authority.admin,
                },
                open_wallet,
            )
            .await?
        }
    };
    Ok(Some(receipt))
}

fn command_error_category(error: &eyre::Report) -> &'static str {
    match error_category(error) {
        ErrorCategory::General => error
            .downcast_ref::<launchpad_client::ClientError>()
            .map_or("general", Into::into),
        category => category.into(),
    }
}

fn error_category(error: &eyre::Report) -> ErrorCategory {
    if let Some(category) = error.downcast_ref::<ErrorCategory>() {
        return *category;
    }
    let Some(error) = error.downcast_ref::<launchpad_client::ClientError>() else {
        return ErrorCategory::General;
    };
    use launchpad_client::ClientError;
    use pool::SwapError;
    match error {
        ClientError::QuoteBuyWithCollateral(SwapError::SlippageExceeded)
        | ClientError::QuoteSell(SwapError::SlippageExceeded) => ErrorCategory::SlippageFloor,
        ClientError::QuoteBuy(SwapError::SlippageExceeded)
        | ClientError::QuoteSellExactOutput(SwapError::SlippageExceeded) => {
            ErrorCategory::SlippageCap
        }
        ClientError::QuoteBuy(SwapError::InsufficientRealOutputReserve)
        | ClientError::QuoteBuyWithCollateral(SwapError::InsufficientRealOutputReserve) => {
            ErrorCategory::SaleReserveOvershoot
        }
        ClientError::QuoteSell(SwapError::InsufficientRealOutputReserve)
        | ClientError::QuoteSellExactOutput(SwapError::InsufficientRealOutputReserve) => {
            ErrorCategory::CollateralReserveOvershoot
        }
        _ => ErrorCategory::General,
    }
}

async fn configure<C: WalletSequencerClient>(
    namespace: lee::AccountId,
    args: ConfigArgs,
    open_wallet: impl FnOnce() -> Result<PublicWriteWallet<C>>,
) -> Result<WriteSuccess> {
    namespace_write(
        namespace,
        &args.curve_program_path,
        args.curve_program_account,
        NamespaceAction::Initialize {
            protocol_fee_bps: args.protocol_fee_bps,
            treasury: args.treasury,
        },
        open_wallet,
    )
    .await
}

async fn namespace_write<C: WalletSequencerClient>(
    namespace: lee::AccountId,
    program_path: &Path,
    program_account: lee::AccountId,
    action: NamespaceAction,
    open_wallet: impl FnOnce() -> Result<PublicWriteWallet<C>>,
) -> Result<WriteSuccess> {
    let program = load_deployment(program_path, program_account)?;
    let wallet = open_wallet()?;
    let receipt = submit_namespace_action(&wallet, &program, namespace, action).await?;
    Ok(WriteSuccess::namespace(receipt))
}

async fn namespace_handover<C: WalletSequencerClient>(
    namespace: lee::AccountId,
    args: args::NamespaceHandoverArgs,
    action: NamespaceHandoverAction,
    open_wallet: impl FnOnce() -> Result<PublicWriteWallet<C>>,
) -> Result<WriteSuccess> {
    let image = launchpad_client::load_program(&args.role_authority_program_path)?;
    let wallet = open_wallet()?;
    let receipt = submit_namespace_handover(
        &wallet,
        &image,
        namespace,
        args.curve_program_account,
        action,
    )
    .await?;
    Ok(WriteSuccess::namespace(receipt))
}

fn load_deployment(
    path: &Path,
    account_id: lee::AccountId,
) -> launchpad_client::Result<ProgramHandle> {
    Ok(ProgramHandle {
        account_id,
        image: launchpad_client::load_program(path)?,
    })
}

fn current_time() -> Result<u64> {
    Ok(SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .context("reading the current time")?
        .as_secs())
}
