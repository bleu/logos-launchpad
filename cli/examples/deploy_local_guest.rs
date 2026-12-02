use std::{
    env, fs,
    path::{Path, PathBuf},
};

use clap::Parser;
use eyre::{Result, WrapErr, ensure, eyre};
use lee::{AccountId, ProgramId};
use program_loader_core::{
    MAX_LOAD_SEGMENTS, MAX_LOADABLE_MEMORY, MAX_PROGRAM_SEGMENTS, loadable_memory, segment_count,
};
use risc0_binfmt::ProgramBinary;
use sequencer_service_rpc::{RpcClient, SequencerClient};
use wallet::{
    SUPPRESS_VERBOSE_PRINTS, WalletCore, config::WalletConfig,
    program_facades::program_loader::ProgramLoader, utils::read_password,
};

#[path = "../tests/local_node/wallet_config.rs"]
mod wallet_config;
use wallet_config::local_wallet_config;

#[derive(Parser)]
#[command(about = "Deploy a guest to a standalone LEZ node or an explicit public testnet")]
struct Args {
    /// Guest .bin file.
    guest: PathBuf,
    /// Funded public test account in the wallet (base58).
    #[arg(long)]
    payer: AccountId,
    /// HTTPS endpoint for public testnet deployment.
    #[arg(long, requires_all = ["expected_zone", "test_wallet_home"])]
    public_endpoint: Option<String>,
    /// Trusted zone ID as 64 hex characters, without a prefix.
    #[arg(long, requires = "public_endpoint", value_parser = parse_zone)]
    expected_zone: Option<[u8; 32]>,
    /// Dedicated funded test wallet directory for public deployment.
    #[arg(long, requires = "public_endpoint")]
    test_wallet_home: Option<PathBuf>,
}

fn parse_zone(value: &str) -> Result<[u8; 32], hex::FromHexError> {
    let mut zone = [0; 32];
    hex::decode_to_slice(value, &mut zone)?;
    Ok(zone)
}

fn read_public_config(
    home: &Path,
    endpoint: &str,
    expected_zone: [u8; 32],
) -> Result<WalletConfig> {
    let file = fs::File::open(home.join("wallet_config.json"))
        .wrap_err("open existing test wallet config")?;
    let config: WalletConfig = serde_json::from_reader(file).wrap_err("read test wallet config")?;
    let configured = &config.sequencer.sequencer_addr;
    ensure!(
        endpoint.parse().ok().as_ref() == Some(configured),
        "--public-endpoint must match sequencer.sequencer_addr in the test wallet config"
    );
    ensure!(
        configured.scheme() == "https"
            && configured.username().is_empty()
            && configured.password().is_none()
            && configured.fragment().is_none(),
        "--public-endpoint must be HTTPS without credentials or a URL fragment"
    );
    ensure!(
        config.zone_id.is_none_or(|zone| zone.0 == expected_zone),
        "zone_id in the test wallet config must match --expected-zone"
    );
    Ok(config)
}

async fn preflight_public_target<C>(
    home: &Path,
    endpoint: &str,
    expected_zone: [u8; 32],
    read_target: impl AsyncFnOnce(&WalletConfig) -> Result<([u8; 32], C)>,
) -> Result<(WalletConfig, C)> {
    let config = read_public_config(home, endpoint, expected_zone)?;
    let (actual_zone, client) = read_target(&config).await?;
    ensure!(
        actual_zone == expected_zone,
        "getZoneId did not return --expected-zone"
    );
    Ok((config, client))
}

async fn open_deploy_wallet(args: &Args) -> Result<WalletCore<SequencerClient>> {
    let Some(endpoint) = &args.public_endpoint else {
        let config = local_wallet_config()?;
        let client = WalletCore::client_from_config(&config)
            .map_err(|err| eyre!(err.into_boxed_dyn_error()))?;
        let mut wallet = WalletCore::from_env_with_client(client)
            .map_err(|err| eyre!(err.into_boxed_dyn_error()))?;
        wallet.set_config(config);
        return Ok(wallet);
    };
    let home = args
        .test_wallet_home
        .as_deref()
        .ok_or_else(|| eyre!("public deployment requires --test-wallet-home"))?;
    let expected_zone = args
        .expected_zone
        .ok_or_else(|| eyre!("public deployment requires --expected-zone"))?;
    let (mut config, (client, zone)) =
        preflight_public_target(home, endpoint, expected_zone, async |config| {
            let client = WalletCore::client_from_config(config)
                .map_err(|err| eyre!(err.into_boxed_dyn_error()))?;
            let zone = client.get_zone_id().await.wrap_err("read getZoneId")?;
            Ok((zone.0, (client, zone)))
        })
        .await?;

    let storage_path = home.join("storage.json");
    let password = read_password(&storage_path).map_err(|err| eyre!(err.into_boxed_dyn_error()))?;
    let mut wallet = WalletCore::new_update_chain_with_client(
        home.join("wallet_config.json"),
        storage_path,
        None,
        &password,
        client,
    )
    .map_err(|err| eyre!(err.into_boxed_dyn_error()))?;
    // Sign for the zone that passed preflight, even if the wallet did not pin one.
    config.zone_id = Some(zone);
    wallet.set_config(config);
    ensure!(
        wallet.get_account_initial_key(args.payer).is_some(),
        "--payer must be a public account in the dedicated test wallet"
    );
    let balance = wallet
        .get_account_balance(args.payer)
        .await
        .map_err(|err| eyre!(err.into_boxed_dyn_error()))?;
    ensure!(
        balance > 0,
        "--payer must have test funds in the checked zone"
    );
    Ok(wallet)
}

fn inspect_guest(bytecode: &[u8]) -> Result<(usize, ProgramId)> {
    let binary =
        ProgramBinary::decode(bytecode).map_err(|err| eyre!(err.into_boxed_dyn_error()))?;
    let count = segment_count(binary.user_elf);
    ensure!(
        (1..=MAX_PROGRAM_SEGMENTS).contains(&count),
        "guest needs {count} segments; expected 1 to {MAX_PROGRAM_SEGMENTS}"
    );
    let (loads, memory) = loadable_memory(binary.user_elf)
        .ok_or_else(|| eyre!("guest must have parseable ELF32 program headers"))?;
    ensure!(
        loads <= MAX_LOAD_SEGMENTS,
        "guest has {loads} loadable segments; limit is {MAX_LOAD_SEGMENTS}"
    );
    ensure!(
        memory <= MAX_LOADABLE_MEMORY,
        "guest needs {memory} bytes of loadable memory; limit is {MAX_LOADABLE_MEMORY}"
    );
    let image_id = binary
        .compute_image_id()
        .map_err(|err| eyre!(err.into_boxed_dyn_error()))?
        .into();
    Ok((count, image_id))
}

#[tokio::main]
async fn main() -> Result<()> {
    let args = Args::parse();
    ensure!(
        env::var_os(SUPPRESS_VERBOSE_PRINTS).is_some(),
        "set {SUPPRESS_VERBOSE_PRINTS}=1 for the disposable LEZ test"
    );
    let bytecode = fs::read(&args.guest)
        .wrap_err_with(|| format!("read guest binary {}", args.guest.display()))?;
    let (count, image_id) = inspect_guest(&bytecode)?;

    let mut wallet = open_deploy_wallet(&args).await?;
    let (header, _) = wallet.create_new_account_public(None);
    let segments: Vec<_> = (0..count)
        .map(|_| wallet.create_new_account_public(None).0)
        .collect();
    wallet
        .store_persistent_data()
        .map_err(|err| eyre!(err.into_boxed_dyn_error()))?;

    let loader = ProgramLoader(&wallet);
    let account = loader
        .deploy(header, &segments, bytecode, true, Some(args.payer))
        .await
        .map_err(|err| eyre!(err.into_boxed_dyn_error()))?;
    let installed = loader
        .program(account)
        .await
        .map_err(|err| eyre!(err.into_boxed_dyn_error()))?
        .ok_or_else(|| eyre!("no program at {account}"))?;
    ensure!(installed.id() == image_id, "image ID mismatch at {account}");
    println!("program_account={account}");
    println!("program_account_hex={}", hex::encode(account.value()));
    println!("image_id={}", serde_json::to_string(&image_id)?);
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn public_wallet_requires_an_existing_config_for_the_exact_https_target() {
        let home = tempfile::tempdir().unwrap();
        let endpoint = "https://test.example:8443/lez";
        let path = home.path().join("wallet_config.json");
        assert!(read_public_config(home.path(), endpoint, [1; 32]).is_err());
        assert!(!path.exists());

        let mut config = WalletConfig::default();
        config.sequencer.sequencer_addr = endpoint.parse().unwrap();
        fs::write(&path, serde_json::to_vec(&config).unwrap()).unwrap();
        assert!(read_public_config(home.path(), endpoint, [1; 32]).is_ok());
        for other in [
            "https://other.example:8443/lez",
            "https://test.example/lez",
            "https://test.example:8443/other",
        ] {
            assert!(read_public_config(home.path(), other, [1; 32]).is_err());
        }

        let endpoint = "http://test.example:8443/lez";
        config.sequencer.sequencer_addr = endpoint.parse().unwrap();
        fs::write(&path, serde_json::to_vec(&config).unwrap()).unwrap();
        assert!(read_public_config(home.path(), endpoint, [1; 32]).is_err());
    }

    #[test]
    fn public_wallet_requires_any_configured_zone_to_match() {
        let home = tempfile::tempdir().unwrap();
        let endpoint = "https://test.example/lez";
        let mut config = WalletConfig::default();
        config.sequencer.sequencer_addr = endpoint.parse().unwrap();
        config.zone_id = serde_json::from_value(serde_json::json!(hex::encode([2; 32]))).unwrap();
        fs::write(
            home.path().join("wallet_config.json"),
            serde_json::to_vec(&config).unwrap(),
        )
        .unwrap();
        assert!(read_public_config(home.path(), endpoint, [2; 32]).is_ok());
        let result = read_public_config(home.path(), endpoint, [1; 32]);
        assert!(matches!(result, Err(err) if err.to_string().contains("zone_id")));
    }

    #[tokio::test]
    async fn public_preflight_checks_rpc_even_when_the_wallet_zone_matches() {
        let home = tempfile::tempdir().unwrap();
        let endpoint = "https://test.example/lez";
        let mut config = WalletConfig::default();
        config.sequencer.sequencer_addr = endpoint.parse().unwrap();
        config.zone_id = serde_json::from_value(serde_json::json!(hex::encode([1; 32]))).unwrap();
        fs::write(
            home.path().join("wallet_config.json"),
            serde_json::to_vec(&config).unwrap(),
        )
        .unwrap();

        let result =
            preflight_public_target(home.path(), endpoint, [1; 32], async |_| Ok(([2; 32], ())))
                .await;
        assert!(matches!(result, Err(err) if err.to_string().contains("getZoneId")));
        let result = preflight_public_target(home.path(), endpoint, [1; 32], async |_| {
            Err::<([u8; 32], ()), _>(eyre!("offline RPC"))
        })
        .await;
        assert!(matches!(result, Err(err) if err.to_string().contains("offline RPC")));
        let (_, checked_client) =
            preflight_public_target(home.path(), endpoint, [1; 32], async |_| {
                Ok(([1; 32], "checked client"))
            })
            .await
            .unwrap();
        assert_eq!(checked_client, "checked client");
    }

    #[test]
    fn guest_preflight_rejects_release_loader_limits() {
        for (loads, memory, error) in [
            (9, 0_u32, "loadable segments"),
            (1, 4_194_305, "loadable memory"),
        ] {
            let mut elf = vec![0; 52 + 32 * loads];
            elf[28..32].copy_from_slice(&52_u32.to_le_bytes());
            elf[42..44].copy_from_slice(&32_u16.to_le_bytes());
            elf[44..46].copy_from_slice(&(loads as u16).to_le_bytes());
            for header in elf[52..].chunks_exact_mut(32) {
                header[..4].copy_from_slice(&1_u32.to_le_bytes());
                header[20..24].copy_from_slice(&memory.to_le_bytes());
            }
            let bytecode = ProgramBinary::new(&elf, &[0]).encode();
            let err = inspect_guest(&bytecode).unwrap_err();
            assert!(err.to_string().contains(error), "{err}");
        }
    }

    #[test]
    fn public_target_requires_endpoint_zone_and_test_wallet() {
        let base = [
            "deploy_local_guest",
            "guest.bin",
            "--payer",
            "6iArKUXxhUJqS7kCaPNhwMWt3ro71PDyBj7jwAyE2VQV",
        ];
        let public = [
            "--public-endpoint",
            "https://test.example/lez",
            "--expected-zone",
            "0101010101010101010101010101010101010101010101010101010101010101",
            "--test-wallet-home",
            "disposable-wallet",
        ];
        assert!(Args::try_parse_from(base).is_ok());
        let result = Args::try_parse_from(base.into_iter().chain(public));
        assert!(result.is_ok(), "{}", result.err().unwrap());
        for missing in [0, 2, 4] {
            let partial = public
                .chunks_exact(2)
                .enumerate()
                .filter(|(index, _)| index * 2 != missing)
                .flat_map(|(_, pair)| pair.iter().copied());
            assert!(Args::try_parse_from(base.into_iter().chain(partial)).is_err());
        }
    }
}
