use eyre::Result;
use lee::AccountId;

use super::{Journey, Sale, required};
use crate::fee_rollback::check_fee_batch_rollback;

impl Journey {
    pub(in super::super) async fn check_failed_fee_batch(
        &mut self,
        sales: [&Sale; 2],
    ) -> Result<()> {
        for sale in sales {
            assert!(self.collateral_state(sale).await?.1 > 0);
        }
        let [first, second] = sales;
        let calls = [
            (first.launch, self.pool_actor(first)?),
            (second.launch, self.pool_actor(second)?),
        ];
        check_fee_batch_rollback(
            &mut self.wallet,
            self.fixture.payer,
            self.curve.parse()?,
            self.factory.parse()?,
            self.fixture.collateral,
            self.fixture.next_admin,
            self.fixture.participant,
            calls,
        )
        .await
    }

    pub(in super::super) async fn collect(&self, sales: &[&Sale], repeat: bool) -> Result<()> {
        let collateral = self.fixture.collateral;
        let treasury = self.fixture.next_admin;
        let old_treasury: AccountId = required("LAUNCHPAD_LOCAL_TREASURY")?.parse()?;
        assert_ne!(old_treasury, treasury);
        let old_balance = self.holding(old_treasury, collateral).await?;
        let treasury_balance = self.holding(treasury, collateral).await?;
        let mut expected = Vec::with_capacity(sales.len());
        let launches: Vec<_> = sales.iter().map(|sale| sale.launch.to_string()).collect();
        let payer = self.fixture.participant.to_string();
        let mut args = vec![
            "--factory-program-path",
            &self.factory_elf,
            "--factory-program-account",
            &self.factory,
            "--namespace-program-account",
            &self.curve,
            "--fee-payer",
            &payer,
        ];
        for (sale, launch) in sales.iter().zip(&launches) {
            args.extend(["--sale", launch]);
            let (recorded, fees) = self.collateral_state(sale).await?;
            assert_eq!(fees == 0, repeat, "unexpected fees for {launch}");
            let balance = self.holding(sale.pool, collateral).await?;
            expected.push((recorded, fees, balance));
        }
        let result = self.write("collect-fees", &args).await?;
        assert_eq!(result["sales"], serde_json::json!(launches));
        for (sale, (recorded, fees, balance)) in sales.iter().zip(&expected) {
            assert_eq!(self.collateral_state(sale).await?, (*recorded, 0));
            assert_eq!(self.holding(sale.pool, collateral).await?, balance - fees);
        }
        let collected: u128 = expected.iter().map(|(_, fees, _)| fees).sum();
        assert_eq!(
            self.holding(treasury, collateral).await?,
            treasury_balance + collected
        );
        assert_eq!(self.holding(old_treasury, collateral).await?, old_balance);
        Ok(())
    }
}
