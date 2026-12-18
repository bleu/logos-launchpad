use std::{io::Write, path::PathBuf};

use eyre::Result;
use launchpad_client::{
    AccountLocation, EarlyClosePolicy, PrivateBuyRequest, PublicWriteWallet, SaleSelection, Trade,
    TradeBound, TradeClient, TradeLimit, TradeParticipant, TradeQuote, TradeRequest,
    allowlist::TradeMembership,
};
use serde::Serialize;
use wallet::WalletSequencerClient;

use super::{
    allowlist::read_json,
    args::{PriceArgs, PrivateBuyArgs, TradeArgs},
    profile::DeploymentProfile,
    sale_info::{Engine, check_namespace},
    write_result::WriteSuccess,
};

#[derive(Serialize)]
struct TradePreview {
    engine: &'static str,
    namespace: String,
    pool: String,
    operation: &'static str,
    early_close_policy: EarlyClosePolicy,
    amount_in: u128,
    raw_amount_out: u128,
    amount_out: u128,
    #[serde(skip_serializing_if = "Option::is_none")]
    same_total_tokens: Option<u128>,
    namespace_fee: u128,
    creator_fee: u128,
    creator_fee_bps: u16,
    #[serde(skip_serializing_if = "Option::is_none")]
    pricing_time: Option<u64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    slippage_bps: Option<u16>,
    #[serde(skip_serializing_if = "Option::is_none")]
    max_amount_in: Option<u128>,
    #[serde(skip_serializing_if = "Option::is_none")]
    min_amount_out: Option<u128>,
}

fn write_preview(
    output: &mut impl Write,
    expected_namespace: Option<lee::AccountId>,
    quote: &TradeQuote,
    participant: Option<lee::AccountId>,
    json: bool,
) -> Result<()> {
    let (engine, namespace, _) = sale_identity(quote.sale);
    check_namespace(expected_namespace, namespace)?;
    let (operation, input, receipt) = match quote.trade {
        Trade::BuyExactOutput { .. } => ("buy_exact_output", "collateral", "launch tokens"),
        Trade::BuyExactInput { .. } => ("buy_exact_input", "collateral", "launch tokens"),
        Trade::SellExactInput { .. } => ("sell_exact_input", "launch tokens", "collateral"),
        Trade::SellExactOutput { .. } => ("sell_exact_output", "launch tokens", "collateral"),
    };
    let preview = TradePreview {
        engine: engine.name(),
        namespace: namespace.to_string(),
        pool: quote.sale.pool_address().to_string(),
        operation,
        early_close_policy: quote.early_close_policy,
        amount_in: quote.amounts.amount_in,
        raw_amount_out: quote.amounts.raw_amount_out,
        amount_out: quote.amounts.amount_out,
        same_total_tokens: quote.same_total_tokens,
        namespace_fee: quote.amounts.protocol_fee,
        creator_fee: quote.amounts.creator_fee,
        creator_fee_bps: quote.amounts.creator_fee_bps,
        pricing_time: quote.pricing_time,
        slippage_bps: match quote.limit {
            TradeLimit::SlippageBps(bps) => Some(bps),
            TradeLimit::Absolute(_) => None,
        },
        max_amount_in: match quote.bound {
            TradeBound::MaxInput(amount) => Some(amount),
            _ => None,
        },
        min_amount_out: match quote.bound {
            TradeBound::MinOutput(amount) => Some(amount),
            _ => None,
        },
    };
    if json {
        writeln!(output, "{}", serde_json::to_string(&preview)?)?;
    } else {
        writeln!(
            output,
            "{} {} quote for namespace {} (smallest units):",
            preview.engine, preview.operation, preview.namespace
        )?;
        writeln!(output, "  Pool: {}.", preview.pool)?;
        let early_close = match preview.early_close_policy {
            EarlyClosePolicy::Disabled => "The creator cannot close this sale early.",
            EarlyClosePolicy::CreatorControlled => "The creator can close this sale early.",
        };
        writeln!(output, "  {early_close}")?;
        if let Some(participant) = participant {
            writeln!(output, "  Participant: {participant}.")?;
        }
        writeln!(
            output,
            "  Spend {} {input}; receive {} {receipt}. This quote does not reserve a price.",
            preview.amount_in, preview.amount_out
        )?;
        if let Some(tokens) = preview.same_total_tokens {
            writeln!(
                output,
                "  You can buy all {tokens} remaining tokens for the same total. To choose that amount, run buy with --tokens {tokens} --max-collateral {}.",
                preview.amount_in
            )?;
        }
        if let Some(second) = preview.pricing_time {
            writeln!(output, "  Saved chain second: {second}.")?;
        }
        let fee_treatment = if matches!(
            quote.trade,
            Trade::SellExactInput { .. } | Trade::SellExactOutput { .. }
        ) {
            "Receipt is after both fees."
        } else {
            "Spend includes both fees."
        };
        writeln!(
            output,
            "  Namespace fee: {} collateral; creator fee: {} collateral ({} bps). {fee_treatment}",
            preview.namespace_fee, preview.creator_fee, preview.creator_fee_bps
        )?;
        let choice = preview.slippage_bps.map_or_else(
            || "explicit limit".to_owned(),
            |bps| format!("{bps} bps slippage"),
        );
        match quote.bound {
            TradeBound::MaxInput(amount) => {
                writeln!(output, "  Maximum spend: {amount} {input} ({choice}).")?
            }
            TradeBound::MinOutput(amount) => {
                writeln!(output, "  Minimum receipt: {amount} {receipt} ({choice}).")?
            }
        }
    }
    Ok(())
}

fn sale_identity(sale: SaleSelection) -> (Engine, lee::AccountId, [u8; 32]) {
    match sale {
        SaleSelection::BondingCurve(sale) => {
            (Engine::BondingCurve, sale.namespace, sale.launch_salt)
        }
        SaleSelection::FixedPrice(sale) => (Engine::FixedPrice, sale.namespace, sale.launch_salt),
        SaleSelection::Weighted(sale) => (Engine::Weighted, sale.namespace, sale.launch_salt),
    }
}

pub(super) async fn price(
    namespace: Option<lee::AccountId>,
    args: PriceArgs,
    profile: &DeploymentProfile,
    client: &impl WalletSequencerClient,
    json: bool,
    output: &mut impl Write,
) -> Result<()> {
    let trade = match (args.tokens, args.collateral) {
        (Some(tokens), None) if args.sell => Trade::SellExactInput { tokens },
        (Some(tokens), None) => Trade::BuyExactOutput { tokens },
        (None, Some(collateral)) if args.sell => Trade::SellExactOutput { collateral },
        (None, Some(collateral)) => Trade::BuyExactInput { collateral },
        _ => eyre::bail!("provide exactly one of --tokens or --collateral"),
    };
    let request = TradeRequest {
        trade,
        limit: args.slippage_bps.map(TradeLimit::SlippageBps),
    };
    let quote = TradeClient::new(client, &profile.deployments)
        .quote(args.target.pool, request)
        .await?;
    write_preview(output, namespace, &quote, None, json)
}

pub(super) struct TradeOrder {
    pub(super) trade: Trade,
    pub(super) absolute_limit: Option<u128>,
    pub(super) membership_file: Option<PathBuf>,
}

pub(super) async fn execute<C: WalletSequencerClient>(
    namespace: Option<lee::AccountId>,
    args: TradeArgs,
    order: TradeOrder,
    profile: &DeploymentProfile,
    open_wallet: impl FnOnce() -> Result<PublicWriteWallet<C>>,
    review: &mut impl Write,
    approve: impl FnOnce(&mut dyn Write) -> Result<bool>,
) -> Result<WriteSuccess> {
    let participant = args
        .participant
        .map(AccountLocation::account_id)
        .or(profile.default_participant)
        .ok_or_else(|| {
            eyre::eyre!("set default_participant in the deployment profile or pass --participant")
        })?;
    let membership = order
        .membership_file
        .as_deref()
        .map(|path| read_json::<TradeMembership>(path, "membership file"))
        .transpose()?;
    let wallet = open_wallet()?;
    let limit = order
        .absolute_limit
        .map(TradeLimit::Absolute)
        .or_else(|| args.slippage_bps.map(TradeLimit::SlippageBps));
    let prepared = TradeClient::new(wallet.client(), &profile.deployments)
        .prepare(
            args.target.pool,
            TradeRequest {
                trade: order.trade,
                limit,
            },
            TradeParticipant {
                account: participant,
                membership,
            },
        )
        .await?;
    let quote = prepared.quote();
    write_preview(review, namespace, quote, Some(participant), false)?;
    review.flush()?;
    if !args.yes && !approve(review)? {
        eyre::bail!(TradeDeclined);
    }
    let launch_salt = sale_identity(quote.sale).2;
    let transaction_hash = prepared.submit(&wallet).await?;
    Ok(WriteSuccess::single(transaction_hash, Some(launch_salt)))
}

#[derive(Debug, thiserror::Error)]
#[error("Trade declined")]
pub(super) struct TradeDeclined;

pub(super) fn confirm(
    output: &mut dyn Write,
    input: Option<impl std::io::BufRead>,
) -> Result<bool> {
    let Some(mut input) = input else {
        eyre::bail!("trade approval requires a terminal; pass --yes to submit without a prompt");
    };
    write!(output, "Submit this trade? [y/N] ")?;
    output.flush()?;
    let mut answer = String::new();
    input.read_line(&mut answer)?;
    Ok(answer.trim().eq_ignore_ascii_case("y") || answer.trim().eq_ignore_ascii_case("yes"))
}

pub(super) async fn private_buy(_namespace: lee::AccountId, args: PrivateBuyArgs) -> Result<()> {
    launchpad_client::validate_private_buy_request(PrivateBuyRequest {
        amount_out: args.tokens,
        max_collateral_in: args.max_collateral,
        from_private: args.from_private,
        to_private: args.to_private,
        gas_reserve: args.gas_reserve,
    })?;
    Err(launchpad_client::ClientError::UnsupportedPrivateRoute.into())
}
