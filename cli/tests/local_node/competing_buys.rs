use std::{fs::File, time::Duration};

use curve_core::token_custody::{holding_address, token_actor};
use eyre::{Result, ensure, eyre};
use launchpad_client::{
    ClientError, Trade as Order, TradeClient, TradeLimit, TradeRequest, TrustedDeployment,
    WriteTransport,
};
use lee::{AccountId, Actor};
use pool::SwapError;
use serde::Deserialize;
use wallet::{ExecutionFailureKind, WalletCore};

use super::{INVENTORY, Journey, Sale, Trade, actor_state, check_receipt};
use crate::local_wallet_config;

const ORDER_SIZE: u128 = 500;

impl Journey {
    pub(in super::super) async fn check_competing_buys(&self) -> Result<()> {
        let sale = self.create_open_curve().await?;
        let buyers = [self.fixture.participant, self.fixture.creator];
        let collateral = self.fixture.collateral;
        let initial_collateral = [
            self.holding(buyers[0], collateral).await?,
            self.holding(buyers[1], collateral).await?,
        ];
        for buyer in buyers {
            assert_eq!(self.holding(buyer, sale.token).await?, 0);
        }

        let profile: Profile = serde_json::from_reader(File::open(&self.profile)?)?;
        let sdk = TradeClient::new(self.wallet.client(), &profile.deployments);
        let buy = Order::BuyExactOutput { tokens: ORDER_SIZE };
        let quote = sdk.quote(sale.pool, buy).await?;
        let debit = quote.amounts.amount_in;
        let fee = quote.amounts.protocol_fee;
        assert!(fee > 0);
        assert!(initial_collateral.iter().all(|&balance| balance >= debit));
        let request = TradeRequest {
            trade: buy,
            limit: Some(TradeLimit::Absolute(debit)),
        };
        let first = sdk.prepare(sale.pool, request, buyers[0]).await?;
        let second = sdk.prepare(sale.pool, request, buyers[1]).await?;
        assert_eq!(first.quote().amounts.amount_in, debit);
        assert_eq!(second.quote().amounts.amount_in, debit);

        let client = WalletCore::client_from_config(&local_wallet_config()?)
            .map_err(|err| eyre!(err.into_boxed_dyn_error()))?;
        let mut wallet = WalletCore::from_env_with_client(WriteTransport::new(client))
            .map_err(|err| eyre!(err.into_boxed_dyn_error()))?;
        // The second buy must reach the node even if its simulation runs after the first fill.
        wallet.set_allow_revert(true);
        let outcomes = tokio::time::timeout(Duration::from_secs(120), async {
            tokio::join!(first.submit(&wallet), second.submit(&wallet))
        })
        .await?;
        wallet.set_allow_revert(false);
        let (winner, executed, reverted) = match outcomes {
            (Ok(executed), Err(ClientError::PublicWriteReverted { hash })) => (0, executed, hash),
            (Err(ClientError::PublicWriteReverted { hash }), Ok(executed)) => (1, executed, hash),
            other => {
                return Err(eyre!(
                    "expected one fill and one included revert, got {other:?}"
                ));
            }
        };
        assert_ne!(executed, reverted);
        check_receipt(&self.wallet, executed, true).await?;
        check_receipt(&self.wallet, reverted, false).await?;
        assert_eq!(self.holding(buyers[winner], sale.token).await?, ORDER_SIZE);
        assert_eq!(
            self.holding(buyers[winner], collateral).await?,
            initial_collateral[winner] - debit
        );
        let loser = 1 - winner;
        assert_eq!(self.holding(buyers[loser], sale.token).await?, 0);
        assert_eq!(
            self.holding(buyers[loser], collateral).await?,
            initial_collateral[loser]
        );
        let remaining = INVENTORY - ORDER_SIZE;
        assert_eq!(self.holding(sale.pool, sale.token).await?, remaining);
        assert_eq!(self.holding(sale.pool, collateral).await?, debit);
        assert_eq!(self.collateral_state(&sale).await?, (debit - fee, fee));
        assert_eq!(
            self.info(sale.pool)?["pool_observation"]["saved_lifecycle"],
            "open"
        );
        ensure!(
            matches!(
                sdk.quote(sale.pool, buy).await,
                Err(ClientError::QuoteBuy(
                    SwapError::InsufficientRealOutputReserve
                ))
            ),
            "a fresh competing buy quote must fail for lack of inventory"
        );
        println!(
            "competing buys: winner={} filled={ORDER_SIZE} remaining={remaining}",
            buyers[winner]
        );

        let seller = buyers[winner];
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

        self.set_paused(&sale, self.fixture.creator, false).await?;
        self.trade(&sale, Trade::BuyTokens, remaining).await?;
        assert_eq!(
            self.info(sale.pool)?["pool_observation"]["saved_lifecycle"],
            "closed"
        );
        self.settle(&sale, self.fixture.creator, self.fixture.next_admin)
            .await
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
