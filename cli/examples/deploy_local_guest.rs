use std::{
    env, fs,
    path::{Path, PathBuf},
};

use clap::{Parser, ValueEnum};
use common::HashType;
use curve_core::AUTHORITY_PROGRAM_ACCOUNT_ID;
use eyre::{Result, WrapErr, ensure, eyre};
use launchpad_client::{ATA_PROGRAM_ACCOUNT_ID, TOKEN_PROGRAM_ACCOUNT_ID};
use lee::{Account, AccountId, Actor, ProgramId};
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

#[path = "deploy_local_guest/public_upload.rs"]
mod public_upload;
#[path = "../tests/local_node/wallet_config.rs"]
mod wallet_config;
use wallet_config::local_wallet_config;

#[derive(Parser)]
#[command(
    about = "Deploy a guest to a standalone node or public testnet, or check a public deployment"
)]
struct Args {
    /// Guest .bin file.
    guest: PathBuf,
    /// Public test payer account (base58). Deployments require its key and test funds.
    #[arg(long)]
    payer: AccountId,
    /// Public header account (base58). Omit for a new account when deploying an unpinned guest.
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
    /// Trusted role authority guest binary. Required for public launchpad guests.
    #[arg(long)]
    authority_guest: Option<PathBuf>,
    /// HTTPS endpoint for public testnet checks or deployment.
    #[arg(long, requires_all = ["expected_zone", "test_wallet_home"])]
    public_endpoint: Option<String>,
    /// Trusted zone ID as 64 hex characters, without a prefix.
    #[arg(long, requires = "public_endpoint", value_parser = parse_zone)]
    expected_zone: Option<[u8; 32]>,
    /// Dedicated test wallet directory with config for the public target.
    #[arg(long, requires = "public_endpoint")]
    test_wallet_home: Option<PathBuf>,
    /// Read the header and payer balance without opening wallet storage. Requires --header for an unpinned guest.
    #[arg(long, requires = "public_endpoint")]
    check_only: bool,
    /// Last submitted segment hash from an interrupted legacy Token upload.
    #[arg(long, requires = "public_endpoint")]
    resume_from: Option<HashType>,
    /// Original attempt directory for a journaled public Launchpad upload.
    #[arg(
        long,
        requires_all = ["public_endpoint", "header"],
        conflicts_with_all = ["resume_from", "attempt_dir"]
    )]
    resume_upload: Option<PathBuf>,
    /// Existing attempt directory for public addresses and signed transaction hashes.
    #[arg(long, requires = "public_endpoint", conflicts_with = "check_only")]
    attempt_dir: Option<PathBuf>,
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
        ensure!(
            self.resume_upload.is_none() || self.kind == GuestKind::Launchpad,
            "--resume-upload requires --kind launchpad"
        );
        if self.resume_from.is_some() {
            ensure!(
                self.kind == GuestKind::Token,
                "--resume-from requires --kind token"
            );
            ensure!(
                self.check_only || self.attempt_dir.is_some(),
                "Token recovery requires --attempt-dir"
            );
        }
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
        ensure!(
            !self.check_only || self.header.is_some(),
            "--check-only requires --header for an unpinned guest"
        );
        Ok(self.header)
    }

    fn expected_dependency_headers(
        &self,
        inspect: impl Fn(&Path) -> Result<ProgramId>,
    ) -> Result<Vec<ExpectedHeader>> {
        if self.kind != GuestKind::Launchpad {
            ensure!(
                self.token_guest.is_none()
                    && self.ata_guest.is_none()
                    && self.authority_guest.is_none(),
                "--token-guest, --ata-guest and --authority-guest require --kind launchpad"
            );
            return Ok(Vec::new());
        }
        ensure!(
            self.public_endpoint.is_none() || self.authority_guest.is_some(),
            "public --kind launchpad requires --authority-guest"
        );
        let token = self
            .token_guest
            .as_deref()
            .ok_or_else(|| eyre!("missing --token-guest"))?;
        let ata = self
            .ata_guest
            .as_deref()
            .ok_or_else(|| eyre!("missing --ata-guest"))?;
        let token = inspect(token)?;
        let ata = inspect(ata)?;
        ensure!(
            token != ata,
            "Token and ATA must have different guest images"
        );
        let mut headers = vec![
            ExpectedHeader {
                name: "Token",
                account: TOKEN_PROGRAM_ACCOUNT_ID,
                image_id: token,
            },
            ExpectedHeader {
                name: "ATA",
                account: ATA_PROGRAM_ACCOUNT_ID,
                image_id: ata,
            },
        ];
        if let Some(authority) = &self.authority_guest {
            headers.push(ExpectedHeader {
                name: "Role authority",
                account: AUTHORITY_PROGRAM_ACCOUNT_ID,
                image_id: inspect(authority)?,
            });
        }
        Ok(headers)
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

async fn deploy_target(args: &Args) -> Result<(WalletConfig, SequencerClient)> {
    let Some(endpoint) = &args.public_endpoint else {
        let config = local_wallet_config()?;
        let client = WalletCore::client_from_config(&config)
            .map_err(|err| eyre!(err.into_boxed_dyn_error()))?;
        return Ok((config, client));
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
    // Sign for the zone that passed preflight, even if the wallet did not pin one.
    config.zone_id = Some(zone);
    Ok((config, client))
}

async fn open_public_wallet<C: wallet::WalletSequencerClient>(
    args: &Args,
    config: WalletConfig,
    client: C,
) -> Result<WalletCore<C>> {
    let home = args
        .test_wallet_home
        .as_deref()
        .ok_or_else(|| eyre!("public deployment requires --test-wallet-home"))?;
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

#[derive(Clone, Copy)]
struct ExpectedHeader {
    name: &'static str,
    account: AccountId,
    image_id: ProgramId,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum DeploymentStatus {
    Missing,
    Installed,
}

impl DeploymentStatus {
    fn report(self, balance: u128, account: AccountId, image_id: ProgramId) -> Result<String> {
        let status = match self {
            Self::Missing => "missing",
            Self::Installed => "installed",
        };
        let image = serde_json::to_string(&image_id)?;
        Ok(format!(
            "deployment_status={status}\npayer_balance={balance}\nrole_authority_pin={AUTHORITY_PROGRAM_ACCOUNT_ID}\nprogram_account={account}\nimage_id={image}"
        ))
    }
}

impl ExpectedHeader {
    fn status(self, account_view: Option<&Account>) -> Result<DeploymentStatus> {
        let Self {
            name,
            account,
            image_id,
        } = self;
        let Some(account_view) = account_view else {
            return Ok(DeploymentStatus::Missing);
        };
        let bytes = account_view.data.actor_state(PROGRAM_LOADER_ACCOUNT_ID);
        ensure!(
            !bytes.is_empty(),
            "{name} account {account} is already in use without a loader header"
        );
        let header = ProgramHeader::from_loader_actor_state(bytes.as_ref())
            .ok_or_else(|| eyre!("invalid {name} header at {account}"))?;
        ensure!(
            header.image_id == image_id,
            "{name} image ID mismatch at {account}"
        );
        ensure!(
            header.immutable,
            "{name} header at {account} must be immutable"
        );
        Ok(DeploymentStatus::Installed)
    }

    async fn read_status(
        self,
        read_account: impl AsyncFnOnce(Actor) -> Result<Option<Account>>,
    ) -> Result<DeploymentStatus> {
        let view = read_account(Actor::new(self.account, PROGRAM_LOADER_ACCOUNT_ID))
            .await
            .wrap_err_with(|| format!("read {} header at {}", self.name, self.account))?;
        self.status(view.as_ref())
    }
}

async fn check_dependency_headers(
    headers: &[ExpectedHeader],
    mut read_account: impl AsyncFnMut(Actor) -> Result<Option<Account>>,
) -> Result<()> {
    for expected in headers {
        ensure!(
            expected.read_status(&mut read_account).await? == DeploymentStatus::Installed,
            "missing {} header at {}",
            expected.name,
            expected.account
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
        args.check_only || env::var_os(SUPPRESS_VERBOSE_PRINTS).is_some(),
        "set {SUPPRESS_VERBOSE_PRINTS}=1 for the disposable LEZ test"
    );
    let selected_header = args.selected_header()?;
    let dependencies =
        args.expected_dependency_headers(|path| Ok(inspect_guest(&read_guest(path)?)?.1))?;
    let bytecode = read_guest(&args.guest)?;
    let (count, image_id) = inspect_guest(&bytecode)?;

    let (config, client) = deploy_target(&args).await?;
    let read_account = async |actor| Ok(client.get_account_view(actor).await?);
    check_dependency_headers(&dependencies, &read_account).await?;
    if args.public_endpoint.is_some() {
        return public_upload::run(
            &args,
            config,
            client,
            selected_header,
            &bytecode,
            count,
            image_id,
        )
        .await;
    }

    let mut wallet = WalletCore::from_env_with_client(client)
        .map_err(|err| eyre!(err.into_boxed_dyn_error()))?;
    wallet.set_config(config);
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
    print_deployment(account, image_id)
}

fn print_deployment(account: AccountId, image_id: ProgramId) -> Result<()> {
    println!("program_account={account}");
    println!("program_account_hex={}", hex::encode(account.value()));
    println!("image_id={}", serde_json::to_string(&image_id)?);
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    const BASE: [&str; 4] = [
        "deploy_local_guest",
        "guest.bin",
        "--payer",
        "6iArKUXxhUJqS7kCaPNhwMWt3ro71PDyBj7jwAyE2VQV",
    ];
    const PUBLIC: [&str; 6] = [
        "--public-endpoint",
        "https://test.example/lez",
        "--expected-zone",
        "0101010101010101010101010101010101010101010101010101010101010101",
        "--test-wallet-home",
        "disposable-wallet",
    ];
    const LAUNCHPAD: [&str; 6] = [
        "--kind",
        "launchpad",
        "--token-guest",
        "trusted-token.bin",
        "--ata-guest",
        "trusted-ata.bin",
    ];
    const AUTHORITY: [&str; 2] = ["--authority-guest", "trusted-authority.bin"];

    fn image_fixture(path: &Path) -> Result<ProgramId> {
        match path.to_str().unwrap() {
            "trusted-token.bin" => Ok([1; 8]),
            "trusted-ata.bin" => Ok([2; 8]),
            "trusted-authority.bin" => Ok([3; 8]),
            _ => panic!("unexpected guest path"),
        }
    }

    fn header_view(image_id: ProgramId, immutable: bool) -> Account {
        let bytes = ProgramHeader {
            image_id,
            program_first_segment: AccountId::new([4; 32]),
            immutable,
        }
        .to_loader_actor_state();
        Account::default().with_actor_state(PROGRAM_LOADER_ACCOUNT_ID, bytes.into())
    }

    #[test]
    fn custody_guest_kinds_select_only_the_build_pins() {
        for (kind, expected) in [
            ("token", TOKEN_PROGRAM_ACCOUNT_ID),
            ("ata", ATA_PROGRAM_ACCOUNT_ID),
        ] {
            let args = Args::try_parse_from(BASE.into_iter().chain(["--kind", kind])).unwrap();
            assert_eq!(args.selected_header().unwrap(), Some(expected));
            let address = expected.to_string();
            let header = ["--header", address.as_str()];
            for flags in [
                header.to_vec(),
                ["--kind", kind].into_iter().chain(header).collect(),
            ] {
                let args = Args::try_parse_from(BASE.into_iter().chain(flags)).unwrap();
                assert!(args.selected_header().is_err());
            }
        }
        let token = ["--token-guest", "trusted-token.bin"];
        let ata = ["--ata-guest", "trusted-ata.bin"];
        let app = BASE.into_iter().chain(["--kind", "launchpad"]);
        for extra in [token, ata] {
            assert!(Args::try_parse_from(app.clone().chain(extra)).is_err());
        }
        assert!(Args::try_parse_from(app.chain(token).chain(ata)).is_ok());
    }

    #[test]
    fn check_only_requires_a_public_target_and_selected_header() {
        let check = ["--check-only"];
        assert!(Args::try_parse_from(BASE.into_iter().chain(check)).is_err());
        let public_check = BASE.into_iter().chain(PUBLIC).chain(check);
        let args = Args::try_parse_from(public_check.clone()).unwrap();
        assert!(args.selected_header().is_err());
        let header = AccountId::new([1; 32]);
        let result = Args::try_parse_from(
            public_check
                .clone()
                .chain(["--header", &header.to_string()]),
        )
        .unwrap();
        assert_eq!(result.selected_header().unwrap(), Some(header));
        for (kind, pin) in [
            ("token", TOKEN_PROGRAM_ACCOUNT_ID),
            ("ata", ATA_PROGRAM_ACCOUNT_ID),
        ] {
            let args = Args::try_parse_from(public_check.clone().chain(["--kind", kind])).unwrap();
            assert_eq!(args.selected_header().unwrap(), Some(pin));
        }
    }

    #[test]
    fn public_launchpad_requires_authority_guest_for_checks_and_writes() {
        let local = Args::try_parse_from(BASE.into_iter().chain(LAUNCHPAD)).unwrap();
        assert_eq!(
            local
                .expected_dependency_headers(image_fixture)
                .unwrap()
                .len(),
            2
        );
        let other = Args::try_parse_from(BASE.into_iter().chain(AUTHORITY)).unwrap();
        assert!(other.expected_dependency_headers(image_fixture).is_err());

        for extra in [vec![], vec!["--check-only", "--header", BASE[3]]] {
            let public = BASE.into_iter().chain(PUBLIC).chain(LAUNCHPAD).chain(extra);
            let args = Args::try_parse_from(public.clone()).unwrap();
            let result = args.expected_dependency_headers(|_| {
                panic!("must reject missing flag before reading guests")
            });
            assert!(
                matches!(result, Err(err) if err.to_string().contains("requires --authority-guest"))
            );
            let args = Args::try_parse_from(public.chain(AUTHORITY)).unwrap();
            let headers = args.expected_dependency_headers(image_fixture).unwrap();
            assert_eq!(headers.len(), 3);
            assert_eq!(headers[2].account, AUTHORITY_PROGRAM_ACCOUNT_ID);
            assert_eq!(headers[2].image_id, [3; 8]);
        }
    }

    #[test]
    fn journal_recovery_requires_a_public_launchpad_header() {
        let resume = BASE.into_iter().chain(["--resume-upload", "attempt"]);
        let header = AccountId::new([1; 32]).to_string();
        let selected = ["--header", header.as_str()];
        assert!(Args::try_parse_from(resume.clone().chain(selected)).is_err());
        assert!(Args::try_parse_from(resume.clone().chain(PUBLIC)).is_err());
        let public = resume.chain(PUBLIC).chain(selected);
        let other = Args::try_parse_from(public.clone()).unwrap();
        assert!(other.selected_header().is_err());
        let launchpad = public.chain(LAUNCHPAD).chain(AUTHORITY);
        let read = Args::try_parse_from(launchpad.clone().chain(["--check-only"])).unwrap();
        assert_eq!(read.resume_upload.as_deref(), Some(Path::new("attempt")));
        assert!(read.selected_header().is_ok());
        assert!(
            Args::try_parse_from(launchpad.clone().chain(["--attempt-dir", "attempt"])).is_err()
        );
        assert!(Args::try_parse_from(launchpad.chain(["--resume-from", &"a".repeat(64)])).is_err());
    }

    #[test]
    fn only_an_exact_immutable_header_is_installed() {
        let expected = ExpectedHeader {
            name: "Selected program",
            account: AccountId::new([1; 32]),
            image_id: [1; 8],
        };
        assert_eq!(expected.status(None).unwrap(), DeploymentStatus::Missing);
        let installed = header_view(expected.image_id, true);
        assert_eq!(
            expected.status(Some(&installed)).unwrap(),
            DeploymentStatus::Installed
        );
        for (view, error) in [
            (Account::default(), "already in use"),
            (
                Account::funded(1).project([PROGRAM_LOADER_ACCOUNT_ID]),
                "already in use",
            ),
            (
                Account::default().with_actor_state(PROGRAM_LOADER_ACCOUNT_ID, vec![255].into()),
                "invalid Selected program header",
            ),
            (header_view(expected.image_id, false), "must be immutable"),
            (header_view([2; 8], true), "image ID mismatch"),
        ] {
            let result = expected.status(Some(&view));
            assert!(matches!(result, Err(err) if err.to_string().contains(error)));
        }
    }

    #[test]
    fn check_report_preserves_decimal_balances_and_json_image_ids() {
        let account: AccountId = BASE[3].parse().unwrap();
        let image_id = [1, 2, 3, 4, 5, 6, 7, u32::MAX];
        for (status, balance, prefix) in [
            (
                DeploymentStatus::Missing,
                0,
                "deployment_status=missing\npayer_balance=0",
            ),
            (
                DeploymentStatus::Installed,
                u128::MAX,
                "deployment_status=installed\npayer_balance=340282366920938463463374607431768211455",
            ),
        ] {
            assert_eq!(
                status.report(balance, account, image_id).unwrap(),
                format!(
                    "{prefix}\nrole_authority_pin={AUTHORITY_PROGRAM_ACCOUNT_ID}\nprogram_account={}\nimage_id=[1,2,3,4,5,6,7,4294967295]",
                    BASE[3]
                )
            );
        }
    }

    #[tokio::test]
    async fn launchpad_dependencies_must_be_installed_at_all_three_pins() {
        let args = Args::try_parse_from(
            BASE.into_iter()
                .chain(PUBLIC)
                .chain(LAUNCHPAD)
                .chain(AUTHORITY),
        )
        .unwrap();
        let headers = args.expected_dependency_headers(image_fixture).unwrap();
        for missing in [
            None,
            Some(TOKEN_PROGRAM_ACCOUNT_ID),
            Some(ATA_PROGRAM_ACCOUNT_ID),
            Some(AUTHORITY_PROGRAM_ACCOUNT_ID),
        ] {
            let result = check_dependency_headers(&headers, async |actor| {
                assert_eq!(actor.program_account_id, PROGRAM_LOADER_ACCOUNT_ID);
                let image_id = match actor.account_id {
                    TOKEN_PROGRAM_ACCOUNT_ID => [1; 8],
                    ATA_PROGRAM_ACCOUNT_ID => [2; 8],
                    AUTHORITY_PROGRAM_ACCOUNT_ID => [3; 8],
                    _ => panic!("unexpected header read"),
                };
                Ok((missing != Some(actor.account_id)).then(|| header_view(image_id, true)))
            })
            .await;
            match missing {
                Some(account) => assert!(
                    result
                        .unwrap_err()
                        .to_string()
                        .contains(&account.to_string())
                ),
                None => result.unwrap(),
            }
        }
        let result = check_dependency_headers(&headers, async |actor| {
            let image_id = if actor.account_id == TOKEN_PROGRAM_ACCOUNT_ID {
                [1; 8]
            } else {
                [2; 8]
            };
            Ok(Some(header_view(image_id, true)))
        })
        .await;
        assert!(
            matches!(result, Err(err) if err.to_string().contains("Role authority image ID mismatch"))
        );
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
    fn recovery_is_public_token_only_and_requires_a_paid_attempt_record() {
        let hash = "11".repeat(32);
        let recovery = ["--resume-from", hash.as_str()];
        let token = ["--kind", "token"];
        let base = BASE.into_iter().chain(recovery);
        assert!(Args::try_parse_from(base.clone().chain(token)).is_err());
        let public = base.chain(PUBLIC);
        let read_only = Args::try_parse_from(public.clone().chain(["--check-only"])).unwrap();
        assert!(read_only.selected_header().is_err());
        let token = public.chain(token);
        let unclaimed = Args::try_parse_from(token.clone()).unwrap();
        assert!(unclaimed.selected_header().is_err());
        for extra in [
            vec!["--check-only"],
            vec!["--attempt-dir", "legacy-attempt"],
        ] {
            let args = Args::try_parse_from(token.clone().chain(extra)).unwrap();
            assert_eq!(
                args.selected_header().unwrap(),
                Some(TOKEN_PROGRAM_ACCOUNT_ID)
            );
        }
    }

    #[test]
    fn public_target_requires_endpoint_zone_and_test_wallet() {
        assert!(Args::try_parse_from(BASE).unwrap().header.is_none());
        let header = AccountId::new([1; 32]);
        let address = header.to_string();
        let header_flag = ["--header", address.as_str()];
        let local = Args::try_parse_from(BASE.into_iter().chain(header_flag)).unwrap();
        assert_eq!(local.header, Some(header));
        let public_args =
            Args::try_parse_from(BASE.into_iter().chain(PUBLIC).chain(header_flag)).unwrap();
        assert_eq!(public_args.header, Some(header));
        for missing in [0, 2, 4] {
            let partial = PUBLIC
                .chunks_exact(2)
                .enumerate()
                .filter(|(index, _)| index * 2 != missing)
                .flat_map(|(_, pair)| pair.iter().copied());
            assert!(Args::try_parse_from(BASE.into_iter().chain(partial)).is_err());
        }
    }
}
