use std::io::Write;

use eyre::Result;
use launchpad_client::{
    CurveTrade, CurveTradeQuote, FactorySale, PrivateBuyRequest, PublicWriteWallet, TradeBound,
    TradeLimit, prepare_curve_trade, quote_curve_trade,
};
use serde::Serialize;
use wallet::WalletSequencerClient;

use super::{
    args::{FactoryTradeArgs, PriceArgs, PrivateBuyArgs},
    current_time, factory_sale, load_deployment,
    write_result::WriteSuccess,
};

#[derive(Serialize)]
struct TradePreview {
    namespace: String,
    operation: &'static str,
    amount_in: u128,
    raw_amount_out: u128,
    amount_out: u128,
    namespace_fee: u128,
    retained_sell_fee: u128,
    #[serde(skip_serializing_if = "Option::is_none")]
    slippage_bps: Option<u16>,
    #[serde(skip_serializing_if = "Option::is_none")]
    max_amount_in: Option<u128>,
    #[serde(skip_serializing_if = "Option::is_none")]
    min_amount_out: Option<u128>,
}

fn write_preview(
    output: &mut impl Write,
    namespace: lee::AccountId,
    quote: &CurveTradeQuote,
    json: bool,
) -> Result<()> {
    let (operation, input, receipt) = match quote.trade {
        CurveTrade::BuyExactOutput { .. } => ("buy_exact_output", "collateral", "launch tokens"),
        CurveTrade::BuyExactInput { .. } => ("buy_exact_input", "collateral", "launch tokens"),
        CurveTrade::SellExactInput { .. } => ("sell_exact_input", "launch tokens", "collateral"),
        CurveTrade::SellExactOutput { .. } => ("sell_exact_output", "launch tokens", "collateral"),
    };
    let preview = TradePreview {
        namespace: namespace.to_string(),
        operation,
        amount_in: quote.amounts.amount_in,
        raw_amount_out: quote.amounts.raw_amount_out,
        amount_out: quote.amounts.amount_out,
        namespace_fee: quote.amounts.protocol_fee,
        retained_sell_fee: quote.amounts.retained_fee,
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
            "{} quote for namespace {} (smallest units):",
            preview.operation, preview.namespace
        )?;
        writeln!(
            output,
            "  Spend {} {input}; receive {} {receipt}. This quote does not reserve a price.",
            preview.amount_in, preview.amount_out
        )?;
        let fee_treatment = if matches!(
            quote.trade,
            CurveTrade::SellExactInput { .. } | CurveTrade::SellExactOutput { .. }
        ) {
            "Receipt is after both fees."
        } else {
            "Spend includes the namespace fee."
        };
        writeln!(
            output,
            "  Namespace fee: {} collateral; retained sell fee: {} collateral. {fee_treatment}",
            preview.namespace_fee, preview.retained_sell_fee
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

pub(super) async fn price(
    namespace: lee::AccountId,
    args: PriceArgs,
    client: &impl WalletSequencerClient,
    json: bool,
    output: &mut impl Write,
) -> Result<()> {
    let sale = FactorySale {
        namespace,
        factory_program_id: args.launch.factory_program_account,
        curve_program_id: args.launch.curve_program_account,
        launch_salt: args.launch.launch.launch_salt,
        collateral_definition: args.launch.collateral_definition.account_id(),
    };
    let trade = match (args.tokens, args.collateral) {
        (Some(tokens), None) if args.sell => CurveTrade::SellExactInput { tokens },
        (Some(tokens), None) => CurveTrade::BuyExactOutput { tokens },
        (None, Some(collateral)) if args.sell => CurveTrade::SellExactOutput { collateral },
        (None, Some(collateral)) => CurveTrade::BuyExactInput { collateral },
        _ => eyre::bail!("provide exactly one of --tokens or --collateral"),
    };
    let limit = args.slippage_bps.map(TradeLimit::SlippageBps);
    let quote = quote_curve_trade(client, sale, trade, limit, current_time()?).await?;
    write_preview(output, namespace, &quote, json)
}

pub(super) async fn execute<C: WalletSequencerClient>(
    namespace: lee::AccountId,
    args: FactoryTradeArgs,
    trade: CurveTrade,
    absolute_limit: Option<u128>,
    open_wallet: impl FnOnce() -> Result<PublicWriteWallet<C>>,
    review: &mut impl Write,
    approve: impl FnOnce(&mut dyn Write) -> Result<bool>,
) -> Result<WriteSuccess> {
    let factory_program =
        load_deployment(&args.factory_program_path, args.factory_program_account)?;
    let curve_program = load_deployment(&args.curve_program_path, args.curve_program_account)?;
    let sale = factory_sale(
        namespace,
        &factory_program,
        &curve_program,
        args.launch.launch_salt,
        args.collateral_definition.account_id(),
    );
    let participant = args.participant.account_id();
    let wallet = open_wallet()?;
    let limit = absolute_limit
        .map(TradeLimit::Absolute)
        .or_else(|| args.slippage_bps.map(TradeLimit::SlippageBps));
    let prepared = prepare_curve_trade(
        wallet.client(),
        sale,
        participant,
        trade,
        limit,
        current_time()?,
    )
    .await?;
    writeln!(
        review,
        "Review trade for sale {} as participant {participant}.",
        hex::encode(sale.launch_salt)
    )?;
    write_preview(review, namespace, prepared.quote(), false)?;
    review.flush()?;
    if !args.yes && !approve(review)? {
        eyre::bail!(TradeDeclined);
    }
    let transaction_hash = prepared.submit(&wallet, &curve_program).await?;
    Ok(WriteSuccess::single(
        transaction_hash,
        Some(sale.launch_salt),
    ))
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
