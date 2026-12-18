use launchpad_client::{
    TradeAmounts, TradeBound, TradeLimit, TradeQuote, TradeRequest, prepare_direct_trade,
};
use lee_core::execution_state::BoundaryStep;

use super::super::Trade as PublicTrade;
use super::*;

#[tokio::test]
#[ignore = "requires the disposable standalone fixture from verify/demo-standalone.sh"]
async fn direct_buy_on_standalone_lez() -> Result<()> {
    stage("direct-setup")?;
    configure_namespace().await?;
    let mut journey = Journey::from_env()?;
    journey.fixture.seed(&journey.wallet).await?;
    let profile: Profile = serde_json::from_reader(File::open(&journey.profile)?)?;
    let mut programs = buy_programs(journey.curve.parse()?, "LAUNCHPAD_LOCAL_DIRECT_BUY_ELF")?;
    set_public_fee_payer(&mut journey.wallet, journey.fixture.payer);

    let curve = journey.create_open_curve().await?;
    check_trades(&mut journey, &curve, &profile, &programs).await?;
    check_limit_rollback(&mut journey, &curve, &profile, &programs).await?;

    stage("direct-fixed")?;
    programs.catalog.programs.extend(
        ProgramCatalog::from([(journey.lbp.parse()?, load_guest("LAUNCHPAD_LOCAL_LBP_ELF")?)])
            .programs,
    );
    let fixed = journey
        .create_sale(Engine::FixedPrice, 6, None, false)
        .await?;
    check_trades(&mut journey, &fixed, &profile, &programs).await?;

    stage("direct-weighted")?;
    programs.catalog.programs.extend(
        ProgramCatalog::from([(
            clock_core::CLOCK_PROGRAM_ACCOUNT_ID,
            load_guest("LAUNCHPAD_LOCAL_CLOCK_ELF")?,
        )])
        .programs,
    );
    let end = journey.now().await? + 3600;
    let weighted = journey
        .create_sale(Engine::Weighted, 7, Some(end), false)
        .await?;
    journey.wait_until(weighted.start).await?;
    check_trades(&mut journey, &weighted, &profile, &programs).await?;
    stage("complete")
}

async fn check_trades(
    journey: &mut Journey,
    sale: &Sale,
    profile: &Profile,
    programs: &PrivateBuyPrograms,
) -> Result<()> {
    for (buy, sell, competing) in [
        (
            Trade::BuyExactInput { collateral: 110 },
            Trade::SellExactInput { tokens: 20 },
            PublicTrade::BuyTokens,
        ),
        (
            Trade::BuyExactOutput { tokens: OUTPUT },
            Trade::SellExactOutput { collateral: 20 },
            PublicTrade::SellTokens,
        ),
    ] {
        let quote = quote_trade(journey, sale, profile, buy).await?;
        let payment = match quote.bound {
            TradeBound::MinOutput(_) => {
                stage("direct-exact-input")?;
                quote.amounts.amount_in
            }
            TradeBound::MaxInput(max) => {
                stage("direct-exact-output")?;
                max
            }
        };
        let holdings = prepare_holdings(journey, sale, payment, programs).await?;
        let order = DirectOrder::prepare(journey, sale, programs, holdings, &quote)?;
        ensure!(order.payment == payment);
        let expected = if matches!(sale.engine, Engine::Curve) {
            stage("direct-price-move")?;
            journey.trade(sale, competing, 20).await?;
            let live = quote_trade(journey, sale, profile, buy).await?;
            if let TradeBound::MinOutput(minimum) = quote.bound {
                ensure!((minimum..quote.amounts.amount_out).contains(&live.amounts.amount_out));
                ensure!(live.amounts.amount_in == payment);
            } else {
                ensure!(
                    live.amounts.amount_out == OUTPUT
                        && live.amounts.amount_in < quote.amounts.amount_in
                );
            }
            live.amounts
        } else {
            quote.amounts
        };
        order.execute(journey, sale, programs, expected).await?;

        stage("direct-sell")?;
        let quote = quote_trade(journey, sale, profile, sell).await?;
        DirectOrder::prepare(journey, sale, programs, holdings, &quote)?
            .execute(journey, sale, programs, quote.amounts)
            .await?;
    }
    Ok(())
}

async fn quote_trade(
    journey: &Journey,
    sale: &Sale,
    profile: &Profile,
    trade: Trade,
) -> Result<TradeQuote> {
    Ok(
        TradeClient::new(journey.wallet.client(), &profile.deployments)
            .quote(
                sale.pool,
                TradeRequest {
                    trade,
                    limit: Some(TradeLimit::SlippageBps(500)),
                },
            )
            .await?,
    )
}

async fn check_limit_rollback(
    journey: &mut Journey,
    sale: &Sale,
    profile: &Profile,
    programs: &PrivateBuyPrograms,
) -> Result<()> {
    stage("rollback-setup")?;
    let order = Trade::BuyExactInput { collateral: 110 };
    let quote = TradeClient::new(journey.wallet.client(), &profile.deployments)
        .quote(
            sale.pool,
            TradeRequest {
                trade: order,
                limit: Some(TradeLimit::SlippageBps(0)),
            },
        )
        .await?;
    let holdings = prepare_holdings(journey, sale, quote.amounts.amount_in, programs).await?;
    let buy = DirectOrder::prepare(journey, sale, programs, holdings, &quote)?;
    journey.trade(sale, PublicTrade::BuyTokens, 40).await?;
    let live = TradeClient::new(journey.wallet.client(), &profile.deployments)
        .quote(sale.pool, order)
        .await?;
    ensure!(live.amounts.amount_out < quote.amounts.amount_out);
    buy.reject(journey, sale, programs).await
}

struct DirectOrder {
    prepared: PreparedBuy,
    holdings: PrivateHoldings,
    payment: u128,
    output: AccountId,
    change: AccountId,
    input: Holding,
    destination: Holding,
    bound: TradeBound,
}

impl DirectOrder {
    fn prepare(
        journey: &Journey,
        sale: &Sale,
        programs: &PrivateBuyPrograms,
        holdings: PrivateHoldings,
        quote: &TradeQuote,
    ) -> Result<Self> {
        let sell = matches!(
            quote.trade,
            Trade::SellExactInput { .. } | Trade::SellExactOutput { .. }
        );
        let launch = Holding::read(journey, holdings.launch_return, sale.token)?;
        let collateral = Holding::read(
            journey,
            holdings.collateral_return,
            journey.fixture.collateral,
        )?;
        let (input, destination) = if sell {
            (launch, collateral)
        } else {
            (collateral, launch)
        };
        let mut trade = prepare_direct_trade(
            &journey.wallet,
            quote,
            input.account.to_string().parse()?,
            destination.account.to_string().parse()?,
            programs.coordinator,
        )?;
        ensure!(trade.instruction.pool == journey.pool_actor(sale)?);
        trade
            .accounts
            .push(signed(journey.fixture.payer, NATIVE_TOKEN_PROGRAM_ID));
        Ok(Self {
            prepared: PreparedBuy {
                accounts: trade.accounts,
                message: Program::serialize_message(&trade.instruction)?,
                delivery: trade.delivery,
                predictions: Some(trade.predictions),
            },
            holdings,
            payment: trade.instruction.payment,
            output: trade.instruction.output,
            change: trade.instruction.change,
            input,
            destination,
            bound: quote.bound,
        })
    }

    async fn reject(
        self,
        journey: &mut Journey,
        sale: &Sale,
        programs: &PrivateBuyPrograms,
    ) -> Result<()> {
        let collateral = journey.fixture.collateral;
        let pool = journey.pool_actor(sale)?;
        let before = actor_state(journey.wallet.client(), pool).await?;
        let launch = journey.holding(sale.pool, sale.token).await?;
        let vault = journey.holding(sale.pool, collateral).await?;
        stage("rollback-send")?;
        let hash = self
            .prepared
            .send(&journey.wallet, programs)
            .await
            .map_err(redacted_send_error)?;
        stage("rollback-receipt")?;
        let (tx, included_at) = check_receipt(&journey.wallet, hash, false).await?;
        ensure!(sale.trade_window().contains(&included_at));
        check_payment(
            tx,
            pool,
            programs.coordinator,
            collateral,
            self.payment,
            self.holdings,
        )?;
        stage("rollback-state")?;
        sync_to_inclusion(&mut journey.wallet, hash).await?;
        ensure!(actor_state(journey.wallet.client(), pool).await? == before);
        ensure!(journey.holding(sale.pool, sale.token).await? == launch);
        ensure!(journey.holding(sale.pool, collateral).await? == vault);
        ensure!(
            private_holding(&journey.wallet, self.holdings.collateral_return, collateral)?
                == self.payment
        );
        ensure!(private_holding(&journey.wallet, self.holdings.launch_return, sale.token)? == 0);
        ensure!(
            !journey
                .wallet
                .owned_pending_messages()
                .await
                .map_err(|_| eyre!("cannot check rollback"))?
                .iter()
                .any(|m| [self.output, self.change].contains(&m.recipient.address()))
        );
        Ok(())
    }

    async fn execute(
        self,
        journey: &mut Journey,
        sale: &Sale,
        programs: &PrivateBuyPrograms,
        expected: TradeAmounts,
    ) -> Result<()> {
        let before = Balances::read(journey, sale).await?;
        stage(match sale.engine {
            Engine::Curve => "direct-send",
            Engine::FixedPrice => "direct-fixed",
            Engine::Weighted => "direct-weighted",
        })?;
        let hash = self
            .prepared
            .send(&journey.wallet, programs)
            .await
            .map_err(redacted_send_error)?;
        stage("direct-receipt")?;
        let (tx, included_at) = check_receipt(&journey.wallet, hash, true).await?;
        ensure!(sale.trade_window().contains(&included_at));
        check_payment(
            tx,
            journey.pool_actor(sale)?,
            programs.coordinator,
            self.input.definition,
            self.payment,
            self.holdings,
        )?;
        restart_wallet(journey).await?;
        stage("direct-balances")?;
        let after = Balances::read(journey, sale).await?;
        let (spent, received) = if self.input.definition == sale.token {
            (
                after.launch - before.launch,
                before.collateral - after.collateral,
            )
        } else {
            (
                after.collateral - before.collateral,
                before.launch - after.launch,
            )
        };
        match self.bound {
            TradeBound::MinOutput(min) => {
                ensure!(spent == expected.amount_in && received >= min && self.payment == spent)
            }
            TradeBound::MaxInput(max) => {
                ensure!(received == expected.amount_out && spent <= max && self.payment == max)
            }
        }
        // The weighted sale reads the clock again during execution.
        if !matches!(sale.engine, Engine::Weighted) {
            ensure!(spent == expected.amount_in && received == expected.amount_out);
            ensure!(after.fees == before.fees + expected.protocol_fee);
            ensure!(after.creator_fees == before.creator_fees + expected.creator_fee);
        }
        for address in [self.output, self.change] {
            ensure!(
                journey
                    .wallet
                    .client()
                    .get_account(address)
                    .await?
                    .is_none(),
                "trade created a public recipient account"
            );
        }
        let mut input = self.input;
        input.balance -= self.payment;
        input.check(journey)?;
        let mut destination = self.destination;
        destination.check(journey)?;

        stage("direct-claim-output")?;
        destination
            .collect(journey, programs, sale.pool, self.output, received)
            .await?;
        input.check(journey)?;
        if self.payment > spent {
            restart_wallet(journey).await?;
            destination.check(journey)?;
            input.check(journey)?;
            stage("direct-claim-change")?;
            input
                .collect(
                    journey,
                    programs,
                    sale.pool,
                    self.change,
                    self.payment - spent,
                )
                .await?;
        }
        ensure!(pending_credits(&mut journey.wallet).await?.is_empty());
        Ok(())
    }
}

struct Holding {
    account: AccountId,
    definition: AccountId,
    balance: u128,
}

impl Holding {
    fn read(journey: &Journey, account: AccountId, definition: AccountId) -> Result<Self> {
        Ok(Self {
            account,
            definition,
            balance: private_holding(&journey.wallet, account, definition)?,
        })
    }

    fn check(&self, journey: &Journey) -> Result<()> {
        ensure!(private_holding(&journey.wallet, self.account, self.definition)? == self.balance);
        Ok(())
    }

    async fn collect(
        &mut self,
        journey: &mut Journey,
        programs: &PrivateBuyPrograms,
        pool: AccountId,
        address: AccountId,
        amount: u128,
    ) -> Result<()> {
        let message = pending_credits(&mut journey.wallet)
            .await?
            .into_iter()
            .find(|m| m.recipient.account_id() == self.account)
            .ok_or_else(|| eyre!("missing pending credit"))?;
        ensure!(message.recipient.address() == address);
        ensure!(message.body.to == token_actor(address));
        ensure!(message.body.from == token_actor(holding_address(pool, self.definition)));
        let credit = token::Internal::IncreaseBalance {
            definition: self.definition,
            amount,
        };
        ensure!(borsh::from_slice::<token::Internal>(&message.body.message)? == credit);
        let (claim, _) = journey
            .wallet
            .receive_pending_message_with(
                message,
                vec![signed(journey.fixture.payer, NATIVE_TOKEN_PROGRAM_ID)],
                &programs.catalog,
                None,
                AsyncDelivery::default(),
            )
            .await
            .map_err(redacted_send_error)?;
        check_receipt(&journey.wallet, claim, true).await?;
        sync_to_inclusion(&mut journey.wallet, claim).await?;
        self.balance += amount;
        self.check(journey)
    }
}

async fn pending_credits(
    wallet: &mut WalletCore<SequencerClient>,
) -> Result<Vec<wallet::PendingMessage>> {
    Ok(wallet
        .owned_pending_messages()
        .await
        .map_err(|_| eyre!("cannot read pending credits"))?
        .into_iter()
        .filter(|m| m.body.to.program_account_id == TOKEN)
        .collect())
}

async fn restart_wallet(journey: &mut Journey) -> Result<()> {
    stage("direct-restart")?;
    journey
        .wallet
        .store_persistent_data()
        .map_err(|_| eyre!("could not save the disposable wallet"))?;
    journey.wallet =
        WalletCore::from_env().map_err(|_| eyre!("could not reopen the disposable wallet"))?;
    set_public_fee_payer(&mut journey.wallet, journey.fixture.payer);
    sync(&mut journey.wallet).await
}

struct Balances {
    launch: u128,
    collateral: u128,
    fees: u128,
    creator_fees: u128,
}

impl Balances {
    async fn read(journey: &Journey, sale: &Sale) -> Result<Self> {
        let (launch, reserve, fees, creator_fees) = match sale.engine {
            Engine::Curve => {
                let state = pool(journey, sale).await?.pool;
                (
                    state.real_reserve0,
                    state.real_reserve1,
                    state.fees_accrued,
                    state.creator_fees_accrued,
                )
            }
            Engine::FixedPrice | Engine::Weighted => {
                let bytes = actor_state(journey.wallet.client(), journey.pool_actor(sale)?).await?;
                let state = lbp_core::PoolAccount::decode(&bytes)
                    .map_err(|_| eyre!("invalid LBP pool state"))?;
                (
                    state.remaining_inventory,
                    state.recorded_collateral,
                    state.accrued_fees,
                    state.accrued_creator_fees,
                )
            }
        };
        let collateral = reserve + fees + creator_fees;
        ensure!(journey.holding(sale.pool, sale.token).await? == launch);
        ensure!(
            journey
                .holding(sale.pool, journey.fixture.collateral)
                .await?
                == collateral
        );
        Ok(Self {
            launch,
            collateral,
            fees,
            creator_fees,
        })
    }
}

fn check_payment(
    tx: LeeTransaction,
    pool: Actor,
    coordinator: AccountId,
    definition: AccountId,
    amount: u128,
    holdings: PrivateHoldings,
) -> Result<()> {
    let LeeTransaction::PrivacyPreserving(tx) = tx else {
        return Err(eyre!("expected a private transaction"));
    };
    let public = borsh::to_vec(&tx.message)?;
    for account in [holdings.launch_return, holdings.collateral_return] {
        ensure!(
            !public.windows(32).any(|bytes| bytes == account.value()),
            "public message contains a private account ID"
        );
    }
    // Token copies this envelope's sender into the public Transferred event.
    let credit = borsh::to_vec(&token::Internal::IncreaseBalance { definition, amount })?;
    let vault = token_actor(holding_address(pool.account_id, definition));
    let mut calls = tx
        .message
        .execution
        .boundary
        .iter()
        .filter_map(|step| match step {
            BoundaryStep::PrivateToPublic(call) => Some(&call.envelope),
            _ => None,
        });
    let payment = calls.next().ok_or_else(|| eyre!("missing vault payment"))?;
    ensure!(
        payment.from.program_account_id == TOKEN
            && payment.to == vault
            && payment.message == credit
    );
    ensure!(
        calls
            .next()
            .is_some_and(|call| call.to == pool && call.from.program_account_id == coordinator)
    );
    ensure!(calls.next().is_none(), "unexpected private-to-public call");
    Ok(())
}
