use std::{
    fs::{self, File},
    io::ErrorKind,
    path::Path,
    process::{Child, Command, Stdio},
    time::Duration,
};

use common::HashType;
use curve_core::{
    compute_pool_pda,
    token_custody::{token, token_actor},
};
use eyre::{Result, WrapErr, ensure, eyre};
use factory_core::{
    compute_definition_pda, compute_escrow_pda, compute_factory_pda, compute_mint_pda,
};
use lee::Actor;
use serde::Deserialize;
use serde_json::{Value, json};
use wallet::HOME_DIR_ENV_VAR;

use super::{
    CREATOR_ALLOCATION, GRADUATION_RESERVE, INVENTORY, Journey, actor_state, number, required,
};
use crate::{check_receipt, launchpad_command, local_wallet_config};

impl Journey {
    pub(in super::super) async fn check_lost_create_reply(&self) -> Result<()> {
        let salt = [4; 32];
        let namespace = self.fixture.payer;
        let factory = self.factory.parse()?;
        let curve = self.curve.parse()?;
        let collateral = self.fixture.collateral;
        let launch = compute_factory_pda(namespace, factory, salt);
        let definition = compute_definition_pda(namespace, factory, salt);
        let mint = compute_mint_pda(namespace, factory, salt);
        let escrow = compute_escrow_pda(namespace, factory, salt);
        let pool = compute_pool_pda(namespace, curve, definition, collateral, launch);
        let client = self.wallet.client();
        for actor in [
            Actor::new(launch, factory),
            Actor::new(pool, curve),
            token_actor(definition),
        ] {
            assert!(actor_state(client, actor).await?.is_empty());
        }
        let allocations = [
            (pool, INVENTORY),
            (escrow, CREATOR_ALLOCATION),
            (mint, GRADUATION_RESERVE),
        ];
        for (owner, _) in allocations {
            assert_eq!(self.holding(owner, definition).await?, 0);
        }

        self.create_with_lost_reply(&[
            "--engine",
            "bonding-curve",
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
            &self.curve,
            "--collateral-definition",
            &collateral.to_string(),
            "--name",
            "Local recovery sale",
            "--uri",
            "ipfs://local-recovery-sale",
            "--sale-reserve",
            &INVENTORY.to_string(),
            "--graduation-reserve",
            &GRADUATION_RESERVE.to_string(),
            "--creator-allocation",
            &CREATOR_ALLOCATION.to_string(),
            "--ending-policy",
            "depletion",
            "--allow-early-close",
            "--virtual-token-reserve",
            "2000",
            "--virtual-collateral-reserve",
            "2000",
        ])
        .await?;
        let info = self.info(pool)?;
        assert_eq!(info["engine"], "bonding-curve");
        assert_eq!(info["setup_stage"], "active");
        assert_eq!(info["pool_observation"]["funded"], true);
        assert_eq!(info["terms"]["factory"], launch.to_string());
        assert_eq!(info["terms"]["token_definition"], definition.to_string());
        let bytes = actor_state(client, token_actor(definition)).await?;
        let token::TokenState::Definition(token) = borsh::from_slice(&bytes)? else {
            return Err(eyre!("recovered sale has no Token definition"));
        };
        assert_eq!(token.total_supply, number(&info["terms"]["total_supply"])?);
        assert_eq!(
            token.total_supply,
            allocations.iter().map(|(_, amount)| amount).sum::<u128>()
        );
        assert!(token.authority.is_none());
        for (owner, amount) in allocations {
            assert_eq!(self.holding(owner, definition).await?, amount);
        }
        assert_eq!(self.holding(pool, collateral).await?, 0);
        Ok(())
    }

    async fn create_with_lost_reply(&self, args: &[&str]) -> Result<HashType> {
        let mut config = local_wallet_config()?;
        let endpoint = &config.sequencer.sequencer_addr;
        ensure!(
            endpoint.port().is_some_and(|port| port != 0)
                && endpoint.username().is_empty()
                && endpoint.password().is_none()
                && endpoint.query().is_none()
                && endpoint.fragment().is_none()
                && config.sequencer.basic_auth.is_none(),
            "use the standalone sequencer with an explicit port and no credentials"
        );

        let scratch = private_scratch()?;
        let signing_home = scratch.path().join("signing");
        fs::create_dir(&signing_home)?;
        let storage = self.wallet.storage_path();
        let copied_storage = signing_home.join("storage.json");
        fs::copy(storage, &copied_storage).wrap_err("copy disposable wallet storage")?;
        match fs::copy(
            storage.with_extension("nullifiers"),
            copied_storage.with_extension("nullifiers"),
        ) {
            Ok(_) => {}
            Err(error) if error.kind() == ErrorKind::NotFound => {}
            Err(error) => return Err(error).wrap_err("copy disposable wallet nullifiers"),
        }

        // Recovery has the original endpoint and no signing storage.
        serde_json::to_writer(
            File::create(scratch.path().join("wallet_config.json"))?,
            &config,
        )?;
        let mut proxy = Proxy::start(endpoint.as_str(), scratch.path())?;
        let port = proxy.wait_for_port(scratch.path()).await?;
        config.sequencer.sequencer_addr = format!("http://127.0.0.1:{port}").parse()?;
        serde_json::to_writer(
            File::create(signing_home.join("wallet_config.json"))?,
            &config,
        )?;

        let output = cli_at(&signing_home)
            .args([
                "--namespace",
                &self.fixture.payer.to_string(),
                "create-sale",
            ])
            .args(args)
            .output()
            .wrap_err("run create-sale through the lost reply proxy")?;
        drop(proxy);

        ensure!(
            output.status.code() == Some(3),
            "expected create-sale to exit pending (3), got {}",
            output.status
        );
        let pending: Value =
            serde_json::from_slice(&output.stdout).wrap_err("read pending JSON")?;
        ensure!(
            pending["status"] == "pending"
                && pending["submission"] == "unknown"
                && pending["executed_transaction_hashes"] == json!([]),
            "expected a pending create with unknown submission and no confirmed writes"
        );
        let hash_arg = pending["transaction_hash"]
            .as_str()
            .ok_or_else(|| eyre!("pending create did not report the original hash"))?;
        let hash: HashType = hash_arg
            .parse()
            .wrap_err("invalid pending transaction hash")?;
        let stderr = String::from_utf8_lossy(&output.stderr);
        let mut signed = stderr
            .lines()
            .filter_map(|line| line.strip_prefix("signed tx_hash="));
        ensure!(
            signed.next() == Some(hash_arg) && signed.next().is_none(),
            "expected one signed hash matching the pending result"
        );
        let state: ProxyState =
            serde_json::from_reader(File::open(scratch.path().join("state.json"))?)
                .wrap_err("read lost reply proxy state")?;
        ensure!(
            state.attempted_sends == 1 && state.forwarded_sends == 1,
            "expected one send with no retries, got {} attempted and {} forwarded",
            state.attempted_sends,
            state.forwarded_sends
        );
        ensure!(
            state.accepted_hash == Some(hash),
            "node did not accept the signed hash"
        );

        check_receipt(&self.wallet, hash, true).await?;
        let output = cli_at(scratch.path())
            .args(["tx-status", hash_arg])
            .output()
            .wrap_err("run tx-status against the standalone sequencer")?;
        ensure!(
            output.status.success(),
            "tx-status exited {}",
            output.status
        );
        let recovered: Value =
            serde_json::from_slice(&output.stdout).wrap_err("read tx-status JSON")?;
        ensure!(
            recovered["status"] == "executed"
                && recovered["transaction_hash"] == hash_arg
                && recovered
                    .get("inclusion_block")
                    .is_some_and(|block| !block.is_null())
                && recovered["lookup_errors"] == json!([]),
            "tx-status did not recover the included and executed transaction {hash}"
        );
        println!("recovered create-sale hash={hash} attempted_sends=1 forwarded_sends=1");
        Ok(hash)
    }
}

fn private_scratch() -> Result<tempfile::TempDir> {
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;

        tempfile::Builder::new()
            .permissions(fs::Permissions::from_mode(0o700))
            .tempdir_in(required("LAUNCHPAD_LOCAL_DATA")?)
            .wrap_err("create private lost reply scratch")
    }
    #[cfg(not(unix))]
    eyre::bail!("the lost reply fixture requires Unix directory permissions");
}

fn cli_at(home: &Path) -> Command {
    let mut cli = launchpad_command();
    cli.env(HOME_DIR_ENV_VAR, home)
        .env("NO_PROXY", "*")
        .env("no_proxy", "*");
    cli
}

#[derive(Deserialize)]
struct ProxyState {
    attempted_sends: u64,
    forwarded_sends: u64,
    accepted_hash: Option<HashType>,
}

struct Proxy(Child);

impl Proxy {
    fn start(endpoint: &str, scratch: &Path) -> Result<Self> {
        let fixture =
            Path::new(env!("CARGO_MANIFEST_DIR")).join("../verify/fixtures/lost-reply-proxy.py");
        let child = Command::new("python3")
            .arg("-I")
            .arg(fixture)
            .arg(endpoint)
            .arg(scratch)
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .spawn()
            .wrap_err("start lost reply proxy")?;
        Ok(Self(child))
    }

    async fn wait_for_port(&mut self, scratch: &Path) -> Result<u16> {
        let marker = scratch.join("port");
        tokio::time::timeout(Duration::from_secs(10), async {
            loop {
                if let Some(status) = self.0.try_wait()? {
                    return Err(eyre!("lost reply proxy exited before ready: {status}"));
                }
                match fs::read_to_string(&marker) {
                    Ok(port) => {
                        let port = port.trim().parse::<u16>().wrap_err("invalid proxy port")?;
                        ensure!(port != 0, "proxy did not report a bound port");
                        return Ok(port);
                    }
                    Err(error) if error.kind() == ErrorKind::NotFound => {}
                    Err(error) => return Err(error).wrap_err("read proxy port"),
                }
                tokio::time::sleep(Duration::from_millis(25)).await;
            }
        })
        .await
        .wrap_err("lost reply proxy did not become ready")?
    }
}

impl Drop for Proxy {
    fn drop(&mut self) {
        let _ = self.0.kill();
        let _ = self.0.wait();
    }
}
