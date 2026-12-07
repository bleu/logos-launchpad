use std::{
    env, fs,
    path::{Path, PathBuf},
};

use clap::{Parser, ValueEnum};
use eyre::{Result, WrapErr, ensure, eyre};
use launchpad_client::{ATA_PROGRAM_ACCOUNT_ID, TOKEN_PROGRAM_ACCOUNT_ID};
use lee::{AccountId, Actor, ProgramId};
use lee_core::program::{PROGRAM_LOADER_ACCOUNT_ID, ProgramHeader};
use program_loader_core::{
    LoaderActorState, MAX_LOAD_SEGMENTS, MAX_LOADABLE_MEMORY, MAX_PROGRAM_SEGMENTS,
    loadable_memory, segment_count,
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
    /// Unused public header account in the wallet (base58). Omit to create one.
    #[arg(long)]
    header: Option<AccountId>,
    /// Guest role. Token and ATA use the build-selected header accounts.
    #[arg(long, value_enum, default_value = "other")]
    kind: GuestKind,
    /// Trusted Token guest binary used to verify the deployed Token header.
    #[arg(long, required_if_eq("kind", "launchpad"))]
    token_guest: Option<PathBuf>,
    /// Trusted ATA guest binary used to verify the deployed ATA header.
    #[arg(long, required_if_eq("kind", "launchpad"))]
    ata_guest: Option<PathBuf>,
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

#[derive(Clone, Copy, PartialEq, Eq, ValueEnum)]
enum GuestKind {
    Other,
    Token,
    Ata,
    Launchpad,
}

impl Args {
    fn selected_header(&self) -> Result<Option<AccountId>> {
        let pinned = match self.kind {
            GuestKind::Token => Some(TOKEN_PROGRAM_ACCOUNT_ID),
            GuestKind::Ata => Some(ATA_PROGRAM_ACCOUNT_ID),
            GuestKind::Other | GuestKind::Launchpad => None,
        };
        if let Some(header) = pinned {
            ensure!(
                self.header.is_none(),
                "omit --header for Token or ATA deployment"
            );
            return Ok(Some(header));
        }
        ensure!(
            ![Some(TOKEN_PROGRAM_ACCOUNT_ID), Some(ATA_PROGRAM_ACCOUNT_ID)].contains(&self.header),
            "use --kind token or --kind ata to deploy to a selected custody header"
        );
        Ok(self.header)
    }

    fn expected_custody_images(&self) -> Result<Option<[ProgramId; 2]>> {
        if self.kind != GuestKind::Launchpad {
            ensure!(
                self.token_guest.is_none() && self.ata_guest.is_none(),
                "--token-guest and --ata-guest require --kind launchpad"
            );
            return Ok(None);
        }
        let token = self
            .token_guest
            .as_deref()
            .ok_or_else(|| eyre!("missing --token-guest"))?;
        let ata = self
            .ata_guest
            .as_deref()
            .ok_or_else(|| eyre!("missing --ata-guest"))?;
        let token = inspect_guest(&read_guest(token)?)?.1;
        let ata = inspect_guest(&read_guest(ata)?)?.1;
        ensure!(
            token != ata,
            "Token and ATA must have different guest images"
        );
        Ok(Some([token, ata]))
    }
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

async fn preflight_header(
    header: AccountId,
    wallet_controls: impl FnOnce(AccountId) -> bool,
    account_exists: impl AsyncFnOnce(AccountId) -> Result<bool>,
) -> Result<()> {
    ensure!(
        wallet_controls(header),
        "--header must be a public account in the deployment wallet"
    );
    ensure!(
        !account_exists(header).await?,
        "--header account {header} is already in use"
    );
    Ok(())
}

async fn check_custody_headers(
    [token, ata]: [ProgramId; 2],
    mut read_header: impl AsyncFnMut(Actor) -> Result<Option<Vec<u8>>>,
) -> Result<()> {
    for (name, account, expected) in [
        ("Token", TOKEN_PROGRAM_ACCOUNT_ID, token),
        ("ATA", ATA_PROGRAM_ACCOUNT_ID, ata),
    ] {
        let actor = Actor::new(account, PROGRAM_LOADER_ACCOUNT_ID);
        let bytes = read_header(actor)
            .await
            .wrap_err_with(|| format!("read {name} header at {account}"))?
            .ok_or_else(|| eyre!("missing {name} header at {account}"))?;
        let header = ProgramHeader::from_loader_actor_state(&bytes)
            .ok_or_else(|| eyre!("invalid {name} header at {account}"))?;
        ensure!(
            header.image_id == expected,
            "{name} image ID mismatch at {account}"
        );
        ensure!(
            header.immutable,
            "{name} header at {account} must be immutable"
        );
    }
    Ok(())
}

fn read_guest(path: &Path) -> Result<Vec<u8>> {
    fs::read(path).wrap_err_with(|| format!("read guest binary {}", path.display()))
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
    let selected_header = args.selected_header()?;
    let expected_custody_images = args.expected_custody_images()?;
    let bytecode = read_guest(&args.guest)?;
    let (count, image_id) = inspect_guest(&bytecode)?;

    let mut wallet = open_deploy_wallet(&args).await?;
    if let Some(images) = expected_custody_images {
        check_custody_headers(images, async |actor| {
            let account = wallet
                .get_account_view(actor)
                .await
                .map_err(|err| eyre!(err.into_boxed_dyn_error()))?;
            Ok(account.map(|account| {
                account
                    .data
                    .actor_state(actor.program_account_id)
                    .as_ref()
                    .to_vec()
            }))
        })
        .await?;
    }
    let header = if let Some(header) = selected_header {
        preflight_header(
            header,
            |account| wallet.get_account_initial_key(account).is_some(),
            async |account| {
                Ok(wallet
                    .get_account_view(Actor::new(account, PROGRAM_LOADER_ACCOUNT_ID))
                    .await
                    .map_err(|err| eyre!(err.into_boxed_dyn_error()))
                    .wrap_err("read preselected header account")?
                    .is_some())
            },
        )
        .await?;
        header
    } else {
        wallet.create_new_account_public(None).0
    };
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
    ensure!(account == header, "unexpected deployed header {account}");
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
    fn custody_guest_kinds_select_only_the_build_pins() {
        let base = [
            "deploy_local_guest",
            "guest.bin",
            "--payer",
            "6iArKUXxhUJqS7kCaPNhwMWt3ro71PDyBj7jwAyE2VQV",
        ];
        for (kind, expected) in [
            ("token", TOKEN_PROGRAM_ACCOUNT_ID),
            ("ata", ATA_PROGRAM_ACCOUNT_ID),
        ] {
            let args = Args::try_parse_from(base.into_iter().chain(["--kind", kind])).unwrap();
            assert_eq!(args.selected_header().unwrap(), Some(expected));
            let address = expected.to_string();
            let header = ["--header", address.as_str()];
            for flags in [
                header.to_vec(),
                ["--kind", kind].into_iter().chain(header).collect(),
            ] {
                let args = Args::try_parse_from(base.into_iter().chain(flags)).unwrap();
                assert!(args.selected_header().is_err());
            }
        }
        let token = ["--token-guest", "trusted-token.bin"];
        let ata = ["--ata-guest", "trusted-ata.bin"];
        let app = base.into_iter().chain(["--kind", "launchpad"]);
        for extra in [token, ata] {
            assert!(Args::try_parse_from(app.clone().chain(extra)).is_err());
        }
        assert!(Args::try_parse_from(app.chain(token).chain(ata)).is_ok());
    }

    #[tokio::test]
    async fn launchpad_dependencies_must_match_both_trusted_images_at_the_selected_headers() {
        let expected = [[1; 8], [2; 8]];
        let header = |image_id, immutable| {
            ProgramHeader {
                image_id,
                program_first_segment: AccountId::new([3; 32]),
                immutable,
            }
            .to_loader_actor_state()
        };
        let valid_token = Some(header(expected[0], true));
        let valid_ata = Some(header(expected[1], true));
        for (token, ata, error) in [
            (valid_token.clone(), valid_ata.clone(), None),
            (
                valid_ata.clone(),
                valid_token.clone(),
                Some("Token image ID mismatch"),
            ),
            (
                valid_token.clone(),
                valid_token.clone(),
                Some("ATA image ID mismatch"),
            ),
            (valid_token.clone(), None, Some("missing ATA header")),
            (
                valid_token.clone(),
                Some(vec![255]),
                Some("invalid ATA header"),
            ),
            (
                Some(header(expected[0], false)),
                valid_ata,
                Some("must be immutable"),
            ),
        ] {
            let result = check_custody_headers(expected, async |actor| {
                assert_eq!(actor.program_account_id, PROGRAM_LOADER_ACCOUNT_ID);
                match actor.account_id {
                    TOKEN_PROGRAM_ACCOUNT_ID => Ok(token.clone()),
                    ATA_PROGRAM_ACCOUNT_ID => Ok(ata.clone()),
                    _ => panic!("unexpected header read"),
                }
            })
            .await;
            match error {
                Some(expected) => assert!(result.unwrap_err().to_string().contains(expected)),
                None => result.unwrap(),
            }
        }
    }

    #[tokio::test]
    async fn preselected_header_must_belong_to_the_wallet() {
        let header = AccountId::new([1; 32]);
        let result = preflight_header(
            header,
            |_| false,
            async |_| panic!("must reject an unknown header before looking it up"),
        )
        .await;
        assert!(
            matches!(result, Err(err) if err.to_string().contains("public account in the deployment wallet"))
        );
    }

    #[tokio::test]
    async fn preselected_header_must_be_unused_in_the_checked_zone() {
        let header = AccountId::new([1; 32]);
        let result = preflight_header(
            header,
            |account| account == header,
            async |account| Ok(account == header),
        )
        .await;
        assert!(matches!(result, Err(err) if err.to_string().contains("already in use")));
        preflight_header(header, |account| account == header, async |_| Ok(false))
            .await
            .unwrap();
        let result = preflight_header(header, |_| true, async |_| Err(eyre!("offline RPC"))).await;
        assert!(matches!(result, Err(err) if err.to_string().contains("offline RPC")));
    }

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
        assert!(Args::try_parse_from(base).unwrap().header.is_none());
        let header = AccountId::new([1; 32]);
        let address = header.to_string();
        let header_flag = ["--header", address.as_str()];
        let local = Args::try_parse_from(base.into_iter().chain(header_flag)).unwrap();
        assert_eq!(local.header, Some(header));
        let public_args =
            Args::try_parse_from(base.into_iter().chain(public).chain(header_flag)).unwrap();
        assert_eq!(public_args.header, Some(header));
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
