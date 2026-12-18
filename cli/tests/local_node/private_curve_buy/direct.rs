use curve_core::{Message, compute_config_pda};
use launchpad_client::{
    TradeAmounts, TradeBound, TradeLimit, TradeQuote, TradeRequest, prepare_direct_curve_buy,
};
use lee_core::execution_state::BoundaryStep;

use super::super::super::read;
use super::super::Trade as PublicTrade;
use super::*;

#[tokio::test]
#[ignore = "requires the disposable standalone fixture from verify/demo-standalone.sh"]
async fn direct_buy_on_standalone_lez() -> Result<()> {
    stage("direct-setup")?;
    configure_namespace().await?;
    let mut journey = Journey::from_env()?;
    journey.fixture.seed(&journey.wallet).await?;
    let sale = journey.create_open_curve().await?;
    let profile: Profile = serde_json::from_reader(File::open(&journey.profile)?)?;
    let programs = buy_programs(journey.curve.parse()?, "LAUNCHPAD_LOCAL_DIRECT_BUY_ELF")?;
    set_public_fee_payer(&mut journey.wallet, journey.fixture.payer);

    for order in [
        Trade::BuyExactInput { collateral: 110 },
        Trade::BuyExactOutput { tokens: OUTPUT },
    ] {
        let request = TradeRequest {
            trade: order,
            limit: Some(TradeLimit::SlippageBps(500)),
        };
        let quote = TradeClient::new(journey.wallet.client(), &profile.deployments)
            .quote(sale.pool, request)
            .await?;
        let quoted = &quote.amounts;
        let (payment, competing) = match quote.bound {
            TradeBound::MinOutput(_) => {
                stage("direct-exact-input")?;
                (quoted.amount_in, PublicTrade::BuyTokens)
            }
            TradeBound::MaxInput(max) => {
                stage("direct-exact-output")?;
                (max, PublicTrade::SellTokens)
            }
        };
        let holdings = prepare_holdings(&mut journey, &sale, payment, &programs).await?;
        let buy = DirectBuy::prepare(&journey, &sale, &programs, holdings, &quote)?;
        ensure!(buy.payment == payment);

        stage("direct-price-move")?;
        journey.trade(&sale, competing, 20).await?;
        let expected = TradeClient::new(journey.wallet.client(), &profile.deployments)
            .quote(sale.pool, order)
            .await?
            .amounts;
        if let TradeBound::MinOutput(minimum) = quote.bound {
            ensure!((minimum..quoted.amount_out).contains(&expected.amount_out));
            ensure!(expected.amount_in == payment);
        } else {
            ensure!(expected.amount_out == OUTPUT && expected.amount_in < quoted.amount_in);
        }
        buy.execute(&mut journey, &sale, &programs, expected)
            .await?;
    }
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
    let holdings =
        prepare_holdings(&mut journey, &sale, quote.amounts.amount_in, &programs).await?;
    let buy = DirectBuy::prepare(&journey, &sale, &programs, holdings, &quote)?;
    journey.trade(&sale, PublicTrade::BuyTokens, 40).await?;
    let live = TradeClient::new(journey.wallet.client(), &profile.deployments)
        .quote(sale.pool, order)
        .await?;
    ensure!(live.amounts.amount_out < quote.amounts.amount_out);
    buy.reject(&mut journey, &sale, &programs).await?;
    stage("complete")
}

struct DirectBuy {
    prepared: PreparedBuy,
    holdings: PrivateHoldings,
    payment: u128,
    output: AccountId,
    change: AccountId,
}

impl DirectBuy {
    fn prepare(
        journey: &Journey,
        sale: &Sale,
        programs: &PrivateBuyPrograms,
        holdings: PrivateHoldings,
        quote: &TradeQuote,
    ) -> Result<Self> {
        let collateral = journey.fixture.collateral;
        let payer = journey.fixture.payer;
        let input = holdings.collateral_return;
        let buy = prepare_direct_curve_buy(
            &journey.wallet,
            quote,
            input.to_string().parse()?,
            holdings.launch_return.to_string().parse()?,
        )?;
        let Message::PrivateBuy {
            payment,
            output,
            change,
            ..
        } = buy.instruction
        else {
            return Err(eyre!("expected a private buy instruction"));
        };
        ensure!(buy.pool == journey.pool_actor(sale)?);
        let accounts = vec![
            AccountIdentity::PrivateOwned(input)
                .select_program_actor_state(programs.coordinator)
                .without_authorization(),
            private_token(input),
            signed(payer, NATIVE_TOKEN_PROGRAM_ID),
            read(sale.pool, programs.curve),
            read(sale.pool, ATA),
            public_holding(sale.pool, collateral),
            public_holding(sale.pool, sale.token),
            read(compute_config_pda(payer, programs.curve), programs.curve),
        ];
        let message = Program::serialize_message(&(buy.pool, buy.instruction))?;
        Ok(Self {
            prepared: PreparedBuy {
                accounts,
                message,
                delivery: buy.delivery,
                predictions: None,
            },
            holdings,
            payment,
            output,
            change,
        })
    }

    async fn reject(
        mut self,
        journey: &mut Journey,
        sale: &Sale,
        programs: &PrivateBuyPrograms,
    ) -> Result<()> {
        let collateral = journey.fixture.collateral;
        let pool = journey.pool_actor(sale)?;
        let before = actor_state(journey.wallet.client(), pool).await?;
        let launch = journey.holding(sale.pool, sale.token).await?;
        let vault = journey.holding(sale.pool, collateral).await?;
        // Neither public call sends anything back into the proof. Check the limit on the node.
        self.prepared.predictions = Some(vec![vec![], vec![]]);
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
        let collateral = journey.fixture.collateral;
        let before = pool(journey, sale).await?.pool;
        let launch_vault = journey.holding(sale.pool, sale.token).await?;
        let collateral_vault = journey.holding(sale.pool, collateral).await?;
        stage("direct-send")?;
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
            collateral,
            self.payment,
            self.holdings,
        )?;
        sync_to_inclusion(&mut journey.wallet, hash).await?;

        stage("direct-balances")?;
        let after = pool(journey, sale).await?.pool;
        ensure!(after.real_reserve0 + expected.amount_out == before.real_reserve0);
        ensure!(after.fees_accrued == before.fees_accrued + expected.protocol_fee);
        ensure!(after.creator_fees_accrued == before.creator_fees_accrued + expected.creator_fee);
        ensure!(
            after.real_reserve1 + expected.protocol_fee + expected.creator_fee
                == before.real_reserve1 + expected.amount_in
        );
        ensure!(
            journey.holding(sale.pool, sale.token).await? + expected.amount_out == launch_vault
        );
        ensure!(
            journey.holding(sale.pool, collateral).await? == collateral_vault + expected.amount_in
        );

        for address in [self.output, self.change] {
            ensure!(
                journey
                    .wallet
                    .client()
                    .get_account(address)
                    .await?
                    .is_none(),
                "buy created a public recipient account"
            );
        }
        let launch = self.holdings.launch_return;
        let input = self.holdings.collateral_return;
        ensure!(private_holding(&journey.wallet, launch, sale.token)? == 0);
        ensure!(private_holding(&journey.wallet, input, collateral)? == 0);
        for (label, account, address, definition, amount) in [
            (
                "direct-claim-output",
                launch,
                self.output,
                sale.token,
                expected.amount_out,
            ),
            (
                "direct-claim-change",
                input,
                self.change,
                collateral,
                self.payment - expected.amount_in,
            ),
        ] {
            if amount == 0 {
                continue;
            }
            stage(label)?;
            let credit = token::Internal::IncreaseBalance { definition, amount };
            let message = journey
                .wallet
                .owned_pending_messages()
                .await
                .map_err(|_| eyre!("cannot read pending credits"))?
                .into_iter()
                .find(|m| {
                    m.recipient.account_id() == account
                        && m.recipient.address() == address
                        && m.body.to == token_actor(address)
                        && m.body.from == token_actor(holding_address(sale.pool, definition))
                        && borsh::from_slice::<token::Internal>(&m.body.message)
                            .is_ok_and(|msg| msg == credit)
                })
                .ok_or_else(|| eyre!("missing credit from pool vault"))?;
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
            ensure!(private_holding(&journey.wallet, account, definition)? == amount);
            if account == launch {
                ensure!(private_holding(&journey.wallet, input, collateral)? == 0);
            }
        }
        let pending = journey
            .wallet
            .owned_pending_messages()
            .await
            .map_err(|_| eyre!("cannot check remaining credits"))?;
        ensure!(
            !pending.iter().any(|m| m.body.to.program_account_id == TOKEN
                && [input, launch].contains(&m.recipient.account_id()))
        );
        Ok(())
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
