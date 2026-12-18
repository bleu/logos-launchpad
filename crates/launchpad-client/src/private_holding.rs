use curve_core::token_custody::{TOKEN_PROGRAM_ACCOUNT_ID as TOKEN, holding_balance, token};
use lee::AccountId;
use lee_core::program::MessageData;
use wallet::{AccountIdentity, AccountMention, AsyncDelivery, WalletCore, WalletSequencerClient};

use crate::{ClientError, PrivateAccountId, Result};

#[cfg(feature = "standalone-test")]
pub struct DirectCurveBuy {
    pub instruction: curve_core::Message,
    pub pool: lee_core::account::Actor,
    pub delivery: AsyncDelivery,
}

#[cfg(feature = "standalone-test")]
pub fn prepare_direct_curve_buy(
    wallet: &WalletCore<impl WalletSequencerClient>,
    quote: &crate::TradeQuote,
    input: PrivateAccountId,
    destination: PrivateAccountId,
) -> Result<DirectCurveBuy> {
    use crate::{SaleSelection, Trade, TradeBound, curve::factory_pool_addresses};
    let SaleSelection::BondingCurve(sale) = quote.sale else {
        return Err(ClientError::UnsupportedPrivateRoute);
    };
    let (payment, min_tokens, exact_tokens) = match (quote.trade, quote.bound) {
        (Trade::BuyExactInput { collateral }, TradeBound::MinOutput(min)) => {
            (collateral, min, None)
        }
        (Trade::BuyExactOutput { tokens }, TradeBound::MaxInput(max)) => {
            (max, tokens, Some(tokens))
        }
        _ => return Err(ClientError::UnsupportedPrivateRoute),
    };
    let collateral = sale.collateral_definition;
    let balance = wallet
        .private_account_state(input.account_id())
        .and_then(|state| holding_balance(state.data.actor_state(TOKEN), collateral))
        .ok_or(ClientError::PrivateCollateralSourceUnavailable)?;
    if payment == 0 || balance < payment {
        return Err(ClientError::PrivateCollateralSourceUnavailable);
    }
    let (output, mut delivery) =
        prepare_private_return(wallet, destination, sale.token_definition)?;
    let (change, refund) = prepare_private_return(wallet, input, collateral)?;
    delivery.recoveries.extend(refund.recoveries);
    Ok(DirectCurveBuy {
        instruction: curve_core::Message::PrivateBuy {
            collateral,
            payment,
            min_tokens,
            exact_tokens,
            output,
            change,
        },
        pool: lee_core::account::Actor::new(
            factory_pool_addresses(sale).pool,
            sale.curve_program_id,
        ),
        delivery,
    })
}

pub struct PrivateHoldingSetup {
    pub accounts: Vec<AccountMention>,
    pub message: MessageData,
}

/// Use synced wallet state. A matching holding needs no setup transaction.
pub fn prepare_private_holding(
    wallet: &WalletCore<impl WalletSequencerClient>,
    destination: PrivateAccountId,
    definition: AccountId,
) -> Result<Option<PrivateHoldingSetup>> {
    let account = destination.account_id();
    let Some(identity @ AccountIdentity::PrivateOwned(_)) = wallet.resolve_private_account(account)
    else {
        return Err(ClientError::PrivateTokenDestinationUnavailable);
    };
    let state = wallet
        .private_account_state(account)
        .ok_or(ClientError::PrivateTokenDestinationUnavailable)?
        .data
        .actor_state(TOKEN);
    if !state.is_empty() {
        holding_balance(state, definition).ok_or(ClientError::InvalidPrivateHolding)?;
        return Ok(None);
    }
    let message = borsh::to_vec(&token::Message::InitializeHolding { definition })
        .map_err(ClientError::EncodeMessage)?;
    Ok(Some(PrivateHoldingSetup {
        accounts: vec![
            identity.select_program_actor_state(TOKEN),
            AccountIdentity::PublicNoSign(definition)
                .select_program_actor_state(TOKEN)
                .without_authorization(),
        ],
        message,
    }))
}

/// Bind a fresh public-facing address to an existing private Token holding.
pub fn prepare_private_return(
    wallet: &WalletCore<impl WalletSequencerClient>,
    destination: PrivateAccountId,
    definition: AccountId,
) -> Result<(AccountId, AsyncDelivery)> {
    if prepare_private_holding(wallet, destination, definition)?.is_some() {
        return Err(ClientError::InvalidPrivateHolding);
    }
    let opening = rand::random();
    let account = destination.account_id();
    let mut mention = AccountIdentity::PrivateOwned(account)
        .select_program_actor_state(TOKEN)
        .without_authorization();
    mention.address_openings.insert(opening);
    let (_, mut delivery) = wallet
        .async_destination(mention)
        .map_err(|_| ClientError::PrivateTokenDestinationUnavailable)?;
    delivery.promotions.listed_only = true;
    Ok((account.blinded(&opening), delivery))
}
