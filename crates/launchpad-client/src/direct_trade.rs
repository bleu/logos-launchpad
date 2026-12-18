use curve_core::{
    compute_config_pda,
    token_custody::{
        ATA_PROGRAM_ACCOUNT_ID as ATA, DirectPayment, TOKEN_PROGRAM_ACCOUNT_ID as TOKEN,
        holding_balance, holding_seed,
    },
};
use lee::{AccountId, Actor, PredictedCrossMessages};
use wallet::{AccountIdentity, AccountMention, AsyncDelivery, WalletCore, WalletSequencerClient};

use crate::{
    ClientError, PrivateAccountId, Result, SaleSelection, Trade, TradeBound, TradeQuote,
    curve::factory_pool_addresses, lbp::lbp_addresses, prepare_private_return,
};

pub struct DirectTrade {
    pub instruction: DirectPayment,
    pub accounts: Vec<AccountMention>,
    pub delivery: AsyncDelivery,
    pub predictions: PredictedCrossMessages,
}

/// The wallet selects the fee payer and collects pending Token messages separately.
pub fn prepare_direct_trade(
    wallet: &WalletCore<impl WalletSequencerClient>,
    quote: &TradeQuote,
    input: PrivateAccountId,
    destination: PrivateAccountId,
    coordinator: AccountId,
) -> Result<DirectTrade> {
    if coordinator == AccountId::default()
        || coordinator != curve_core::PRIVATE_PAYMENT_PROGRAM_ACCOUNT_ID
    {
        return Err(ClientError::UnsupportedPrivateRoute);
    }
    let (pool, namespace, program, launch, collateral) = match quote.sale {
        SaleSelection::BondingCurve(sale) => (
            Actor::new(factory_pool_addresses(sale).pool, sale.curve_program_id),
            sale.namespace,
            sale.curve_program_id,
            sale.token_definition,
            sale.collateral_definition,
        ),
        SaleSelection::FixedPrice(sale) | SaleSelection::Weighted(sale) => (
            Actor::new(lbp_addresses(sale).pool, sale.lbp_program_id),
            sale.namespace,
            sale.namespace_program_id,
            sale.token_definition,
            sale.collateral_definition,
        ),
    };
    let (token_in, token_out) = if quote.trade.is_buy() {
        (collateral, launch)
    } else {
        (launch, collateral)
    };
    let (payment, min_output, exact_output) = match (quote.trade, quote.bound) {
        (
            Trade::BuyExactInput { collateral: amount } | Trade::SellExactInput { tokens: amount },
            TradeBound::MinOutput(min),
        ) => (amount, min, None),
        (
            Trade::BuyExactOutput { tokens: amount }
            | Trade::SellExactOutput { collateral: amount },
            TradeBound::MaxInput(max),
        ) => (max, amount, Some(amount)),
        _ => return Err(ClientError::UnsupportedPrivateRoute),
    };
    let source = input.account_id();
    let balance = wallet
        .private_account_state(source)
        .and_then(|state| holding_balance(state.data.actor_state(TOKEN), token_in))
        .ok_or(ClientError::InvalidPrivateHolding)?;
    if payment == 0 || balance < payment {
        return Err(ClientError::InvalidPrivateHolding);
    }
    let (output, mut delivery) = prepare_private_return(wallet, destination, token_out)?;
    let (change, refund) = prepare_private_return(wallet, input, token_in)?;
    delivery.recoveries.extend(refund.recoveries);
    let instruction = DirectPayment {
        pool,
        lbp: !matches!(quote.sale, SaleSelection::BondingCurve(_)),
        token_in,
        payment,
        min_output,
        exact_output,
        output,
        change,
        now: crate::trade::current_time()?,
    };
    let read = |actor: Actor| {
        AccountIdentity::PublicNoSign(actor.account_id)
            .select_program_actor_state(actor.program_account_id)
            .without_authorization()
    };
    let vault = |definition| {
        AccountIdentity::PublicPda {
            program: ATA,
            seed: holding_seed(pool.account_id, definition),
        }
        .select_program_actor_state(TOKEN)
        .without_authorization()
    };
    let mut accounts = vec![
        AccountIdentity::PrivateOwned(source)
            .select_program_actor_state(coordinator)
            .without_authorization(),
        AccountIdentity::PrivateOwned(source).select_program_actor_state(TOKEN),
        read(pool),
        read(Actor::new(pool.account_id, ATA)),
        vault(collateral),
        vault(launch),
        read(Actor::new(compute_config_pda(namespace, program), program)),
    ];
    if matches!(quote.sale, SaleSelection::Weighted(_)) {
        accounts.push(read(clock_core::clock_actor()));
    }
    Ok(DirectTrade {
        instruction,
        accounts,
        delivery,
        // The vault credit and pool trade run on the sequencer. Neither replies into the proof.
        predictions: vec![vec![], vec![]],
    })
}
