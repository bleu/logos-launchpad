use std::{ops::RangeInclusive, path::PathBuf, time::Duration};

#[path = "allowlist.rs"]
mod allowlist;
#[path = "competing_buys.rs"]
mod contention;
#[path = "fee_journey.rs"]
mod fees;
#[path = "lost_reply.rs"]
mod lost_reply;
#[path = "namespace_journey.rs"]
mod namespace;
#[path = "private_curve_buy.rs"]
mod private_curve_buy;

use allowlist::LocalAllowlist;

use clock_core::{ClockAccountData, clock_actor};
use common::HashType;
use eyre::{Result, ensure, eyre};
use lbp_core::PoolAccount;
use lee::{AccountId, Actor};
use sequencer_service_rpc::SequencerClient;
use serde_json::Value;
use wallet::WalletCore;

use super::{Fixture, actor_state, balance, check_receipt, required};
use crate::launchpad;

const INVENTORY: u128 = 800;
const GRADUATION_RESERVE: u128 = 30;
const CREATOR_ALLOCATION: u128 = 50;
const DEPOSIT: u128 = INVENTORY + GRADUATION_RESERVE + CREATOR_ALLOCATION;
const WEIGHTED_SEED: u128 = 1_000;

pub(super) struct Journey {
    pub(super) wallet: WalletCore<SequencerClient>,
    pub(super) fixture: Fixture,
    factory: String,
    factory_elf: String,
    curve: String,
    lbp: String,
    profile: String,
}

#[derive(Clone, Copy)]
pub(super) enum Engine {
    Curve,
    FixedPrice,
    Weighted,
}

#[derive(Clone, Copy)]
pub(super) enum Trade {
    BuyTokens,
    BuyCollateral,
    SellTokens,
    SellCollateral,
}

pub(super) struct Sale {
    engine: Engine,
    salt: String,
    launch: AccountId,
    pool: AccountId,
    token: AccountId,
    start: u64,
    end: Option<u64>,
    membership: Option<PathBuf>,
}

impl Sale {
    fn trade_window(&self) -> RangeInclusive<u64> {
        self.start..=before_end(self.end)
    }
}

fn before_end(end: Option<u64>) -> u64 {
    end.map_or(u64::MAX, |second| second - 1)
}

impl Journey {
    pub(super) fn from_env() -> Result<Self> {
        Ok(Self {
            wallet: WalletCore::from_env().map_err(|err| eyre!(err.into_boxed_dyn_error()))?,
            fixture: Fixture::from_env()?,
            factory: required("LAUNCHPAD_LOCAL_FACTORY_ACCOUNT")?,
            factory_elf: required("LAUNCHPAD_LOCAL_FACTORY_ELF")?,
            curve: required("LAUNCHPAD_LOCAL_CURVE_ACCOUNT")?,
            lbp: required("LAUNCHPAD_LOCAL_LBP_ACCOUNT")?,
            profile: format!("{}/profile.json", required("LAUNCHPAD_LOCAL_DATA")?),
        })
    }

    pub(super) async fn now(&self) -> Result<u64> {
        let bytes = actor_state(self.wallet.client(), clock_actor()).await?;
        Ok(borsh::from_slice::<ClockAccountData>(&bytes)?.timestamp / 1_000)
    }

    pub(super) async fn wait_until(&self, second: u64) -> Result<()> {
        tokio::time::timeout(Duration::from_secs(420), async {
            loop {
                let now = self.now().await?;
                if now >= second {
                    println!("standalone clock={now} deadline={second}");
                    return Ok(());
                }
                tokio::time::sleep(Duration::from_millis(500)).await;
            }
        })
        .await
        .map_err(|_| eyre!("standalone clock did not reach {second}"))?
    }

    fn cli(&self, command: &str, args: &[&str]) -> Result<Value> {
        let namespace = self.fixture.payer.to_string();
        let mut full = vec!["--namespace", &namespace, command];
        full.extend_from_slice(args);
        launchpad(&full)
    }

    async fn write(&self, command: &str, args: &[&str]) -> Result<Value> {
        self.write_during(command, args, 0..=u64::MAX).await
    }

    async fn write_during(
        &self,
        command: &str,
        args: &[&str],
        window: RangeInclusive<u64>,
    ) -> Result<Value> {
        let result = self.cli(command, args)?;
        assert_eq!(result["status"], "executed");
        assert_eq!(result["submission"], "acknowledged");
        let hashes = result["executed_transaction_hashes"]
            .as_array()
            .ok_or_else(|| eyre!("{command} did not return execution hashes"))?;
        ensure!(!hashes.is_empty(), "{command} did not execute a write");
        assert_eq!(hashes.last(), result.get("transaction_hash"));
        for hash in hashes {
            let mut bytes = [0; 32];
            hex::decode_to_slice(text(hash)?, &mut bytes)?;
            let (_, included_at) = check_receipt(&self.wallet, HashType(bytes), true).await?;
            ensure!(
                window.contains(&included_at),
                "{command} included at {included_at}, outside {window:?}"
            );
        }
        Ok(result)
    }

    pub(super) async fn check_shared_token_sales(&self) -> Result<()> {
        let token = self.create_token(8, 2 * DEPOSIT).await?;
        let creator = self.fixture.creator;
        let curve = self
            .deposit_sale(Engine::Curve, 8, None, false, token)
            .await?;
        assert_eq!(self.holding(creator, token).await?, DEPOSIT);
        self.check_short_deposit(token).await?;
        assert_eq!(self.holding(creator, token).await?, DEPOSIT);
        let fixed = self
            .deposit_sale(Engine::FixedPrice, 9, None, false, token)
            .await?;
        assert_ne!(curve.pool, fixed.pool);
        assert_eq!(self.holding(creator, token).await?, 0);
        self.trade(&curve, Trade::BuyTokens, 100).await?;
        assert_eq!(self.holding(fixed.pool, token).await?, INVENTORY);
        self.trade(&fixed, Trade::BuyTokens, 40).await?;
        self.trade(&curve, Trade::SellTokens, 20).await?;
        assert_eq!(self.holding(fixed.pool, token).await?, INVENTORY - 40);
        Ok(())
    }

    async fn check_short_deposit(&self, token: AccountId) -> Result<()> {
        let namespace = self.fixture.payer;
        let factory = self.factory.parse()?;
        let lbp = self.lbp.parse()?;
        let salt = [9; 32];
        let launch = factory_core::compute_factory_pda(namespace, factory, salt);
        let pool =
            lbp_core::compute_pool_pda(namespace, lbp, token, self.fixture.collateral, launch);
        let output = crate::launchpad_command()
            .args([
                "--namespace",
                &namespace.to_string(),
                "create-sale",
                "--engine",
                "fixed-price",
                "--trade-mode",
                "buy-and-sell",
                "--launch-salt",
                &hex::encode(salt),
                "--creator",
                &self.fixture.creator.to_string(),
                "--factory-program-account",
                &self.factory,
                "--factory-program-path",
                &self.factory_elf,
                "--engine-program-account",
                &self.lbp,
                "--namespace-program-account",
                &self.curve,
                "--token-definition",
                &token.to_string(),
                "--collateral-definition",
                &self.fixture.collateral.to_string(),
                "--uri",
                "ipfs://local-sale",
                "--sale-reserve",
                &(INVENTORY + 1).to_string(),
                "--graduation-reserve",
                &GRADUATION_RESERVE.to_string(),
                "--creator-allocation",
                &CREATOR_ALLOCATION.to_string(),
                "--start-now",
                &self.now().await?.to_string(),
                "--price-collateral-units",
                "2",
                "--price-token-units",
                "1",
            ])
            .output()?;
        assert_eq!(output.status.code(), Some(1));
        let failure: Value = serde_json::from_slice(&output.stdout)?;
        match text(&failure["status"])? {
            "rejected" => assert_eq!(failure["submission"], "not_sent"),
            "reverted" => {
                let mut hash = [0; 32];
                hex::decode_to_slice(text(&failure["transaction_hash"])?, &mut hash)?;
                check_receipt(&self.wallet, HashType(hash), false).await?;
            }
            _ => return Err(eyre!("unexpected short deposit result: {failure}")),
        }
        for actor in [Actor::new(launch, factory), Actor::new(pool, lbp)] {
            assert!(actor_state(self.wallet.client(), actor).await?.is_empty());
        }
        assert_eq!(self.holding(pool, token).await?, 0);
        Ok(())
    }

    async fn create_token(&self, salt_byte: u8, supply: u128) -> Result<AccountId> {
        let creator = self.fixture.creator;
        let result = self
            .write(
                "create-token",
                &[
                    "--creator",
                    &creator.to_string(),
                    "--factory-program-account",
                    &self.factory,
                    "--factory-program-path",
                    &self.factory_elf,
                    "--name",
                    "Local token",
                    "--token-salt",
                    &hex::encode([salt_byte; 32]),
                    "--total-supply",
                    &supply.to_string(),
                ],
            )
            .await?;
        assert_eq!(
            result["executed_transaction_hashes"]
                .as_array()
                .unwrap()
                .len(),
            1
        );
        let token = text(&result["token_definition"])?.parse()?;
        assert_eq!(self.holding(creator, token).await?, supply);
        Ok(token)
    }

    pub(super) async fn create(&self, engine: Engine, end: u64) -> Result<Sale> {
        let salt_byte = match engine {
            Engine::Curve => 1,
            Engine::FixedPrice => 2,
            Engine::Weighted => 3,
        };
        self.create_sale(engine, salt_byte, Some(end), true).await
    }

    async fn create_open_curve(&self) -> Result<Sale> {
        self.create_sale(Engine::Curve, 5, None, false).await
    }

    async fn create_sale(
        &self,
        engine: Engine,
        salt_byte: u8,
        end: Option<u64>,
        allowlisted: bool,
    ) -> Result<Sale> {
        let token = self.create_token(salt_byte, DEPOSIT).await?;
        self.deposit_sale(engine, salt_byte, end, allowlisted, token)
            .await
    }

    async fn deposit_sale(
        &self,
        engine: Engine,
        salt_byte: u8,
        end: Option<u64>,
        allowlisted: bool,
        token: AccountId,
    ) -> Result<Sale> {
        let definition = token.to_string();
        let before = self.holding(self.fixture.creator, token).await?;
        let (name, stage, program) = match engine {
            Engine::Curve => ("bonding-curve", "active", &self.curve),
            Engine::FixedPrice => ("fixed-price", "complete", &self.lbp),
            Engine::Weighted => ("weighted", "complete", &self.lbp),
        };
        let salt = hex::encode([salt_byte; 32]);
        let creator = self.fixture.creator.to_string();
        let collateral = self.fixture.collateral.to_string();
        let inventory = INVENTORY.to_string();
        let reserve = GRADUATION_RESERVE.to_string();
        let allocation = CREATOR_ALLOCATION.to_string();
        let end_arg = end.map(|second| second.to_string());
        let now = self.now().await?;
        let (start, seed) = match engine {
            Engine::Curve => (0, 0),
            Engine::FixedPrice => (now, 0),
            Engine::Weighted => (now + 60, WEIGHTED_SEED),
        };
        let start_arg = start.to_string();
        let seed_arg = seed.to_string();
        let mut identity = vec![
            "--engine",
            name,
            "--launch-salt",
            &salt,
            "--factory-program-account",
            &self.factory,
            "--engine-program-account",
            program,
            "--token-definition",
            &definition,
            "--collateral-definition",
            &collateral,
        ];
        if !matches!(engine, Engine::Curve) {
            identity.extend(["--namespace-program-account", &self.curve]);
        }
        let allowlist = allowlisted
            .then(|| LocalAllowlist::build(self, &salt, &identity))
            .transpose()?;
        let mut args = identity;
        args.extend([
            "--trade-mode",
            "buy-and-sell",
            "--pausable",
            "--creator",
            &creator,
            "--factory-program-path",
            &self.factory_elf,
            "--uri",
            "ipfs://local-sale",
            "--sale-reserve",
            &inventory,
            "--graduation-reserve",
            &reserve,
            "--creator-allocation",
            &allocation,
        ]);
        if let Some(end) = end_arg.as_deref() {
            args.extend(["--ending-policy", "scheduled", "--end-timestamp", end]);
        } else {
            args.extend(["--ending-policy", "depletion"]);
        }
        if let Some(allowlist) = &allowlist {
            args.extend([
                "--allowlist-bundle",
                allowlist
                    .bundle
                    .to_str()
                    .ok_or_else(|| eyre!("invalid scratch path"))?,
            ]);
        }
        match engine {
            Engine::Curve => args.extend([
                "--virtual-token-reserve",
                "2000",
                "--virtual-collateral-reserve",
                "2000",
            ]),
            Engine::FixedPrice => args.extend([
                "--start-now",
                &start_arg,
                "--price-collateral-units",
                "2",
                "--price-token-units",
                "1",
            ]),
            Engine::Weighted => args.extend([
                "--start-at",
                &start_arg,
                "--collateral-seed",
                &seed_arg,
                "--token-weight-start",
                "700000000000000000",
                "--token-weight-end",
                "500000000000000000",
            ]),
        }
        let creator_collateral = self
            .holding(self.fixture.creator, self.fixture.collateral)
            .await?;
        let window = match engine {
            Engine::Curve => 0..=before_end(end),
            Engine::FixedPrice => start..=before_end(end),
            Engine::Weighted => 0..=start,
        };
        let created = self.write_during("create-sale", &args, window).await?;
        assert_eq!(
            created["executed_transaction_hashes"]
                .as_array()
                .unwrap()
                .len(),
            1
        );
        assert_eq!(
            self.holding(self.fixture.creator, token).await?,
            before - DEPOSIT
        );
        assert_eq!(created["funded"], true);
        assert_eq!(created["setup_stage"], stage);
        let pool: AccountId = text(&created["pool"])?.parse()?;
        let info = self.info(pool)?;
        assert_eq!(info["engine"], name);
        assert_eq!(info["setup_stage"], stage);
        assert_eq!(info["pool_observation"]["funded"], true);
        let terms = &info["terms"];
        assert_eq!(terms["pool"], pool.to_string());
        assert_eq!(terms["launch_salt"], salt);
        assert_eq!(
            terms["collateral_definition"],
            self.fixture.collateral.to_string()
        );
        assert_eq!(number(&terms["sale_inventory"])?, INVENTORY);
        assert_eq!(number(&terms["graduation_reserve"])?, GRADUATION_RESERVE);
        assert_eq!(number(&terms["creator_allocation"])?, CREATOR_ALLOCATION);
        assert_eq!(terms["token_definition"], definition);
        assert_eq!(number(&terms["deposit"])?, DEPOSIT);
        assert_eq!(
            number(&terms["total_supply"])?,
            number(&terms["current_total_supply"])?
        );
        assert_eq!(terms.get("mint_authority"), Some(&Value::Null));
        assert_eq!(terms.get("current_mint_authority"), Some(&Value::Null));
        assert_eq!(terms["end_timestamp"], serde_json::json!(end));
        assert_eq!(terms["trade_mode"], "buy-and-sell");
        assert_eq!(terms["pause_policy"], "AuthorityControlled");
        if allowlisted {
            assert!(terms["buy_policy"].get("Allowlist").is_some());
        } else {
            assert_eq!(terms["buy_policy"], "Open");
        }
        match engine {
            Engine::Curve => {}
            Engine::FixedPrice => {
                assert_eq!(info["start_timestamp"], start);
                assert_eq!(info["price"]["collateral_units"], 2);
                assert_eq!(info["price"]["token_units"], 1);
            }
            Engine::Weighted => {
                assert_eq!(info["start_timestamp"], start);
                assert_eq!(number(&info["collateral_seed"])?, seed);
                assert_eq!(
                    number(&info["token_weight_start"])?,
                    700_000_000_000_000_000
                );
                assert_eq!(number(&info["token_weight_end"])?, 500_000_000_000_000_000);
            }
        }
        let launch = text(&terms["factory"])?.parse()?;
        assert_eq!(self.holding(pool, token).await?, INVENTORY);
        assert_eq!(self.holding(pool, self.fixture.collateral).await?, seed);
        assert_eq!(
            self.holding(self.fixture.creator, self.fixture.collateral)
                .await?,
            creator_collateral - seed
        );
        let membership = allowlist
            .map(|bundle| bundle.membership(self.fixture.payer, pool, self.fixture.participant))
            .transpose()?;
        Ok(Sale {
            engine,
            salt,
            launch,
            pool,
            token,
            start,
            end,
            membership,
        })
    }

    fn info(&self, pool: AccountId) -> Result<Value> {
        self.cli(
            "sale-info",
            &["--pool", &pool.to_string(), "--profile", &self.profile],
        )
    }

    async fn holding(&self, owner: AccountId, definition: AccountId) -> Result<u128> {
        balance(self.wallet.client(), owner, definition).await
    }

    pub(super) async fn trade(&self, sale: &Sale, trade: Trade, amount: u128) -> Result<()> {
        let (side, amount_flag, limit_flag, exact_input) = match trade {
            Trade::BuyTokens => ("buy", "--tokens", "--max-collateral", false),
            Trade::BuyCollateral => ("buy", "--collateral", "--min-tokens", true),
            Trade::SellTokens => ("sell", "--tokens", "--min-collateral", true),
            Trade::SellCollateral => ("sell", "--collateral", "--max-tokens", false),
        };
        let participant = self.fixture.participant;
        let collateral = self.fixture.collateral;
        let buy = side == "buy";
        let (input, output) = if buy {
            (collateral, sale.token)
        } else {
            (sale.token, collateral)
        };
        let pool = sale.pool.to_string();
        let amount_arg = amount.to_string();
        let common = [
            "--pool",
            &pool,
            "--profile",
            &self.profile,
            amount_flag,
            &amount_arg,
        ];
        let mut quote_args = common.to_vec();
        let slippage = if matches!(sale.engine, Engine::Weighted) {
            "1000"
        } else {
            "100"
        };
        quote_args.extend(["--slippage-bps", slippage]);
        if !buy {
            quote_args.push("--sell");
        }
        let quote = self.cli("price", &quote_args)?;
        let (exact_side, limit_side) = if exact_input {
            ("amount_in", "min_amount_out")
        } else {
            ("amount_out", "max_amount_in")
        };
        assert_eq!(number(&quote[exact_side])?, amount);
        let limit = number(&quote[limit_side])?;
        assert!(limit > 0);
        let before_input = self.holding(participant, input).await?;
        let before_output = self.holding(participant, output).await?;
        let pool_input = self.holding(sale.pool, input).await?;
        let pool_output = self.holding(sale.pool, output).await?;
        let mut args = common.to_vec();
        let account = participant.to_string();
        let limit_arg = limit.to_string();
        args.extend(["--participant", &account, "--yes", limit_flag, &limit_arg]);
        if buy && let Some(membership) = &sale.membership {
            args.extend([
                "--membership-file",
                membership
                    .to_str()
                    .ok_or_else(|| eyre!("invalid scratch path"))?,
            ]);
        }
        self.write_during(side, &args, sale.trade_window()).await?;
        let spent = before_input - self.holding(participant, input).await?;
        let received = self.holding(participant, output).await? - before_output;
        assert!(spent > 0 && received > 0);
        if exact_input {
            assert_eq!(spent, amount);
            assert!(received >= limit);
        } else {
            assert_eq!(received, amount);
            assert!(spent <= limit);
        }
        assert_eq!(self.holding(sale.pool, input).await?, pool_input + spent);
        assert_eq!(
            self.holding(sale.pool, output).await?,
            pool_output - received
        );
        Ok(())
    }

    fn pool_actor(&self, sale: &Sale) -> Result<Actor> {
        let program = match sale.engine {
            Engine::Curve => &self.curve,
            Engine::FixedPrice | Engine::Weighted => &self.lbp,
        };
        Ok(Actor::new(sale.pool, program.parse()?))
    }

    async fn collateral_state(&self, sale: &Sale) -> Result<(u128, u128)> {
        match sale.engine {
            Engine::Curve => {
                let info = self.info(sale.pool)?;
                let pool = &info["pool_observation"];
                Ok((
                    number(&pool["real_collateral_reserve"])?,
                    number(&pool["fees_accrued"])?,
                ))
            }
            Engine::FixedPrice | Engine::Weighted => {
                let bytes = actor_state(self.wallet.client(), self.pool_actor(sale)?).await?;
                let state =
                    PoolAccount::decode(&bytes).map_err(|err| eyre!("LBP pool: {err:?}"))?;
                Ok((state.recorded_collateral, state.accrued_fees))
            }
        }
    }

    fn creator_args<'a>(&'a self, sale: &'a Sale, creator: &'a str) -> [&'a str; 8] {
        [
            "--launch-salt",
            &sale.salt,
            "--factory-program-account",
            &self.factory,
            "--factory-program-path",
            &self.factory_elf,
            "--creator",
            creator,
        ]
    }

    pub(super) async fn wait_for_open(&self, sale: &Sale) -> Result<()> {
        self.wait_until(sale.start).await
    }

    pub(super) async fn set_paused(
        &self,
        sale: &Sale,
        creator: AccountId,
        paused: bool,
    ) -> Result<()> {
        assert_eq!(self.paused(sale).await?, !paused);
        let command = if paused { "pause-sale" } else { "resume-sale" };
        self.write_during(
            command,
            &self.creator_args(sale, &creator.to_string()),
            sale.trade_window(),
        )
        .await?;
        assert_eq!(self.paused(sale).await?, paused);
        println!("pool={} paused={paused}", sale.pool);
        Ok(())
    }

    async fn paused(&self, sale: &Sale) -> Result<bool> {
        match sale.engine {
            Engine::Curve => {
                let bytes = actor_state(self.wallet.client(), self.pool_actor(sale)?).await?;
                let state = curve_core::PoolAccount::decode(&bytes)
                    .map_err(|err| eyre!("curve pool: {err:?}"))?;
                Ok(state.trade_control.is_paused())
            }
            Engine::FixedPrice | Engine::Weighted => {
                self.info(sale.pool)?["pool_observation"]["paused"]
                    .as_bool()
                    .ok_or_else(|| eyre!("sale-info did not report the pause state"))
            }
        }
    }

    pub(super) async fn handover_creator(&self, sale: &Sale) -> Result<()> {
        ensure!(
            matches!(sale.engine, Engine::Curve),
            "creator handover requires a bonding-curve sale"
        );
        let info = self.info(sale.pool)?;
        let role = text(&info["terms"]["creator_role"])?.parse()?;
        let actor = Actor::new(role, curve_core::AUTHORITY_PROGRAM_ACCOUNT_ID);
        let holder = |state: Vec<u8>| {
            lez_compat_core::authority::current_holder(&state)
                .map_err(|err| eyre!("creator role {role}: {err:?}"))
        };
        let creator = self.fixture.creator.to_string();
        let nominee = self.fixture.successor.to_string();
        let authority_elf = required("LAUNCHPAD_LOCAL_AUTHORITY_ELF")?;
        let args = vec![
            "--launch-salt",
            &sale.salt,
            "--factory-program-account",
            &self.factory,
            "--role-authority-program-path",
            &authority_elf,
            "--nominee",
            &nominee,
        ];
        assert_eq!(
            holder(actor_state(self.wallet.client(), actor).await?)?,
            self.fixture.creator
        );
        let mut nominate = args.clone();
        nominate.extend(["--creator", &creator]);
        self.write("nominate-creator", &nominate).await?;
        assert_eq!(
            holder(actor_state(self.wallet.client(), actor).await?)?,
            self.fixture.creator
        );
        self.write("accept-creator", &args).await?;
        assert_eq!(
            holder(actor_state(self.wallet.client(), actor).await?)?,
            self.fixture.successor
        );
        Ok(())
    }

    pub(super) async fn settle(
        &self,
        sale: &Sale,
        creator: AccountId,
        treasury: AccountId,
    ) -> Result<()> {
        let collateral = self.fixture.collateral;
        let (proceeds, fees) = self.collateral_state(sale).await?;
        let unsold = self.holding(sale.pool, sale.token).await?;
        let creator_tokens = self.holding(creator, sale.token).await?;
        let creator_collateral = self.holding(creator, collateral).await?;
        let treasury_collateral = self.holding(treasury, collateral).await?;
        let creator_arg = creator.to_string();
        let args = self.creator_args(sale, &creator_arg);
        let window = sale.end.unwrap_or(0)..=u64::MAX;
        self.write_during("withdraw", &args, window.clone()).await?;
        let settled = self.info(sale.pool)?;
        match sale.engine {
            Engine::Curve => assert_eq!(settled["settlement_stage"], "complete"),
            Engine::FixedPrice | Engine::Weighted => {
                assert_eq!(settled["settlement_progress"], "manual_complete")
            }
        }
        assert_eq!(self.holding(sale.pool, sale.token).await?, 0);
        assert_eq!(self.holding(sale.pool, collateral).await?, 0);
        assert_eq!(
            self.holding(creator, sale.token).await?,
            creator_tokens + unsold + GRADUATION_RESERVE
        );
        assert_eq!(
            self.holding(creator, collateral).await?,
            creator_collateral + proceeds
        );
        assert_eq!(
            self.holding(treasury, collateral).await?,
            treasury_collateral + fees
        );
        self.write_during("claim", &args, window).await?;
        let claimed = self.info(sale.pool)?;
        let claim_field = match sale.engine {
            Engine::Curve => "creator_allocation_claimed",
            Engine::FixedPrice | Engine::Weighted => "creator_allocation_released",
        };
        assert_eq!(claimed[claim_field], true);
        assert_eq!(
            self.holding(creator, sale.token).await?,
            creator_tokens + unsold + GRADUATION_RESERVE + CREATOR_ALLOCATION
        );
        Ok(())
    }
}

fn text(value: &Value) -> Result<&str> {
    value
        .as_str()
        .ok_or_else(|| eyre!("expected a string, got {value}"))
}

fn number(value: &Value) -> Result<u128> {
    match value {
        Value::Number(amount) => amount.as_u128(),
        _ => None,
    }
    .ok_or_else(|| eyre!("expected an amount, got {value}"))
}
