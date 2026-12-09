use std::{fs::File, time::Duration};

use curve_core::token_custody::{holding_address, token_actor};
use eyre::{Result, ensure, eyre};
use launchpad_client::{
    ClientError, PublicWriteWallet, Trade as Order, TradeClient, TradeLimit, TradeRequest,
    TrustedDeployment, WriteTransport,
};
use lbp_core::{PoolAccount, PoolMode};
use lee::{AccountId, Actor};
use pool::SwapError;
use sequencer_service_rpc::SequencerClient;
use serde::Deserialize;
use wallet::{ExecutionFailureKind, WalletCore, WalletSequencerClient};

use super::super::NAMESPACE_FEE_BPS;
use super::{Engine, INVENTORY, Journey, Sale, Trade, actor_state, check_receipt};
use crate::local_wallet_config;

const ORDER_SIZE: u128 = 500;
const WEIGHTED_ORDER_SIZE: u128 = 200;

impl Journey {
    pub(in super::super) async fn check_competing_buys(&self) -> Result<()> {
        let profile: Profile = serde_json::from_reader(File::open(&self.profile)?)?;
        let sdk = TradeClient::new(self.wallet.client(), &profile.deployments);
        let client = WalletCore::client_from_config(&local_wallet_config()?)
            .map_err(|err| eyre!(err.into_boxed_dyn_error()))?;
        let mut wallet = WalletCore::from_env_with_client(WriteTransport::new(client))
            .map_err(|err| eyre!(err.into_boxed_dyn_error()))?;

        let sale = self.create_open_curve().await?;
        let seller = self.race_buys(&sale, &sdk, &mut wallet).await?;
        assert_eq!(
            self.info(sale.pool)?["pool_observation"]["saved_lifecycle"],
            "open"
        );
        let sell = Order::SellExactInput { tokens: 20 };
        let refused = sdk.prepare(sale.pool, sell, seller).await?;
        let included = sdk.prepare(sale.pool, sell, seller).await?;
        self.set_paused(&sale, self.fixture.creator, true).await?;
        let paused = self.trade_state(&sale, seller).await?;
        let rejection = refused.submit(&wallet).await;
        ensure!(
            matches!(rejection.as_ref(), Err(ClientError::PublicWriteRejected(source))
                if matches!(source.as_ref(), ExecutionFailureKind::SimulatedRevert(_))),
            "normal wallet must reject the paused sell: {rejection:?}"
        );
        assert_eq!(self.trade_state(&sale, seller).await?, paused);
        wallet.set_allow_revert(true);
        let hash = match included.submit(&wallet).await {
            Err(ClientError::PublicWriteReverted { hash }) => hash,
            other => return Err(eyre!("paused sell must have an included revert: {other:?}")),
        };
        check_receipt(&self.wallet, hash, false).await?;
        assert_eq!(self.trade_state(&sale, seller).await?, paused);
        println!("paused sell: refused by simulation and unchanged after an included revert");
        wallet.set_allow_revert(false);

        self.set_paused(&sale, self.fixture.creator, false).await?;
        self.trade(&sale, Trade::BuyTokens, INVENTORY - ORDER_SIZE)
            .await?;
        assert_eq!(
            self.info(sale.pool)?["pool_observation"]["saved_lifecycle"],
            "closed"
        );
        self.settle(&sale, self.fixture.creator, self.fixture.next_admin)
            .await?;

        let end = self.now().await? + 360;
        let weighted = self
            .create_sale(Engine::Weighted, 7, Some(end), false)
            .await?;
        let fixed = self.create_sale(Engine::FixedPrice, 6, None, false).await?;
        for sale in [&fixed, &weighted] {
            self.wait_for_open(sale).await?;
            self.race_buys(sale, &sdk, &mut wallet).await?;
        }
        Ok(())
    }

    async fn race_buys(
        &self,
        sale: &Sale,
        sdk: &TradeClient<'_, SequencerClient>,
        wallet: &mut PublicWriteWallet<impl WalletSequencerClient>,
    ) -> Result<AccountId> {
        let (engine, tokens) = match sale.engine {
            Engine::Curve => ("bonding-curve", ORDER_SIZE),
            Engine::FixedPrice => ("fixed-price", ORDER_SIZE),
            // After one fill, 200 exceeds 30% of the remaining 600 tokens.
            Engine::Weighted => ("weighted", WEIGHTED_ORDER_SIZE),
        };
        let buyers = [self.fixture.participant, self.fixture.creator];
        let collateral = self.fixture.collateral;
        let initial_collateral = [
            self.holding(buyers[0], collateral).await?,
            self.holding(buyers[1], collateral).await?,
        ];
        let pool_collateral = self.holding(sale.pool, collateral).await?;
        for buyer in buyers {
            assert_eq!(self.holding(buyer, sale.token).await?, 0);
        }

        let buy = Order::BuyExactOutput { tokens };
        let quote = sdk.quote(sale.pool, buy).await?;
        let quoted_debit = quote.amounts.amount_in;
        let max_collateral = if matches!(sale.engine, Engine::Weighted) {
            quoted_debit * 2
        } else {
            quoted_debit
        };
        assert!(quote.amounts.protocol_fee > 0);
        assert!(
            initial_collateral
                .iter()
                .all(|&balance| balance >= max_collateral)
        );
        let request = TradeRequest {
            trade: buy,
            limit: Some(TradeLimit::Absolute(max_collateral)),
        };
        let first = sdk.prepare(sale.pool, request, buyers[0]).await?;
        let second = sdk.prepare(sale.pool, request, buyers[1]).await?;
        for prepared in [&first, &second] {
            let amounts = &prepared.quote().amounts;
            assert_eq!(amounts.amount_out, tokens);
            assert!(amounts.amount_in <= max_collateral);
            if !matches!(sale.engine, Engine::Weighted) {
                assert_eq!(amounts.amount_in, quoted_debit);
            }
        }

        // Both buys must reach the node even if the first fill precedes the other simulation.
        wallet.set_allow_revert(true);
        let outcomes = tokio::time::timeout(Duration::from_secs(120), async {
            tokio::join!(first.submit(wallet), second.submit(wallet))
        })
        .await?;
        wallet.set_allow_revert(false);
        let (winner, executed, reverted) = match outcomes {
            (Ok(executed), Err(ClientError::PublicWriteReverted { hash })) => (0, executed, hash),
            (Err(ClientError::PublicWriteReverted { hash }), Ok(executed)) => (1, executed, hash),
            other => {
                return Err(eyre!(
                    "{engine}: expected one fill and one included revert, got {other:?}"
                ));
            }
        };
        assert_ne!(executed, reverted);
        for (hash, success) in [(executed, true), (reverted, false)] {
            let (_, included_at) = check_receipt(&self.wallet, hash, success).await?;
            assert!(sale.trade_window().contains(&included_at));
        }
        assert_eq!(self.holding(buyers[winner], sale.token).await?, tokens);
        let debit = initial_collateral[winner] - self.holding(buyers[winner], collateral).await?;
        assert!((1..=max_collateral).contains(&debit));
        if !matches!(sale.engine, Engine::Weighted) {
            assert_eq!(debit, quoted_debit);
        }
        let loser = 1 - winner;
        assert_eq!(self.holding(buyers[loser], sale.token).await?, 0);
        assert_eq!(
            self.holding(buyers[loser], collateral).await?,
            initial_collateral[loser]
        );

        let remaining = INVENTORY - tokens;
        assert_eq!(self.holding(sale.pool, sale.token).await?, remaining);
        assert_eq!(
            self.holding(sale.pool, collateral).await?,
            pool_collateral + debit
        );
        let fee = (debit * u128::from(NAMESPACE_FEE_BPS)).div_ceil(10_000);
        let recorded = pool_collateral + debit - fee;
        let quote_after = sdk.quote(sale.pool, buy).await;
        match sale.engine {
            Engine::Curve => {
                assert_eq!(self.collateral_state(sale).await?, (recorded, fee));
                ensure!(
                    matches!(
                        quote_after,
                        Err(ClientError::QuoteBuy(
                            SwapError::InsufficientRealOutputReserve
                        ))
                    ),
                    "curve competing buy must fail for lack of inventory: {quote_after:?}"
                );
            }
            Engine::FixedPrice | Engine::Weighted => {
                let bytes = actor_state(self.wallet.client(), self.pool_actor(sale)?).await?;
                let pool = PoolAccount::decode(&bytes).map_err(|err| eyre!("LBP pool: {err:?}"))?;
                assert_eq!(pool.remaining_inventory, remaining);
                assert_eq!(
                    (pool.recorded_collateral, pool.accrued_fees),
                    (recorded, fee)
                );
                if let PoolMode::Weighted {
                    pricing_collateral, ..
                } = pool.mode
                {
                    assert_eq!(pricing_collateral, recorded);
                }
                ensure!(
                    matches!(
                        quote_after,
                        Err(ClientError::QuoteLbpTrade(lbp_core::Error::InvalidAmount))
                    ),
                    "{engine} competing buy must exceed the available output: {quote_after:?}"
                );
            }
        }
        println!(
            "{engine} competing buys: winner={} filled={tokens} remaining={remaining}",
            buyers[winner]
        );
        Ok(buyers[winner])
    }

    async fn trade_state(&self, sale: &Sale, seller: AccountId) -> Result<Vec<Vec<u8>>> {
        let mut actors = vec![
            self.pool_actor(sale)?,
            Actor::new(sale.launch, self.factory.parse()?),
        ];
        for owner in [seller, sale.pool] {
            for definition in [sale.token, self.fixture.collateral] {
                actors.push(token_actor(holding_address(owner, definition)));
            }
        }
        let mut state = Vec::with_capacity(actors.len());
        for actor in actors {
            state.push(actor_state(self.wallet.client(), actor).await?);
        }
        Ok(state)
    }
}

#[derive(Deserialize)]
struct Profile {
    deployments: Vec<TrustedDeployment>,
}
