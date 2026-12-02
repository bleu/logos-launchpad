use std::{
    fs::File,
    io::{BufReader, BufWriter, Write},
    path::{Path, PathBuf},
};

use clap::Args;
use eyre::{Context, Result};
use launchpad_client::{
    BuyPolicy, SaleSelection, allowlist::AllowlistBundle, curve_buy_policy, lbp_buy_policy,
};
use lee::AccountId;
use serde::de::DeserializeOwned;

use super::sale_info::SaleIdentityArgs;

#[derive(Debug, Args)]
pub(super) struct BuildAllowlistArgs {
    #[command(flatten)]
    sale: SaleIdentityArgs,
    /// JSON array of public trading addresses.
    #[arg(long)]
    addresses_file: PathBuf,
    /// New path for the private bundle. An existing file is not replaced.
    #[arg(long)]
    output: PathBuf,
}

pub(super) fn build(
    namespace: AccountId,
    args: BuildAllowlistArgs,
    json: bool,
    output: &mut impl Write,
) -> Result<()> {
    if json && args.output.to_str().is_none() {
        eyre::bail!("--json requires a UTF-8 output path");
    }
    let sale = args.sale.selection(namespace)?;
    let addresses = read_json::<Vec<String>>(&args.addresses_file, "allowlist address file")?;
    let bundle = AllowlistBundle::build(sale, &addresses)?;
    write_bundle(&args.output, &bundle)?;
    if json {
        writeln!(
            output,
            "{}",
            serde_json::json!({"status": "written", "path": args.output})
        )?;
    } else {
        writeln!(
            output,
            "Wrote private allowlist bundle to {}",
            args.output.display()
        )?;
    }
    Ok(())
}

pub(super) fn creation_policy(
    sale: SaleSelection,
    bundle: Option<&Path>,
    root: Option<[u8; 32]>,
) -> Result<BuyPolicy> {
    if let Some(path) = bundle {
        return Ok(read_json::<AllowlistBundle>(path, "allowlist bundle")?.policy_for(sale)?);
    }
    Ok(match sale {
        SaleSelection::BondingCurve(sale) => curve_buy_policy(sale, root),
        SaleSelection::FixedPrice(sale) | SaleSelection::Weighted(sale) => {
            lbp_buy_policy(sale, root)
        }
    })
}

pub(super) fn read_json<T: DeserializeOwned>(path: &Path, description: &str) -> Result<T> {
    let file = File::open(path).wrap_err_with(|| format!("opening {description}"))?;
    serde_json::from_reader(BufReader::new(file)).map_err(|error| {
        eyre::eyre!(
            "invalid {description} JSON at line {}, column {}",
            error.line(),
            error.column()
        )
    })
}

fn write_bundle(path: &Path, bundle: &AllowlistBundle) -> Result<()> {
    let parent = path
        .parent()
        .filter(|parent| !parent.as_os_str().is_empty())
        .unwrap_or(Path::new("."));
    let mut temp =
        tempfile::NamedTempFile::new_in(parent).context("creating private allowlist file")?;
    {
        let mut writer = BufWriter::new(temp.as_file_mut());
        serde_json::to_writer(&mut writer, bundle)
            .map_err(|_| eyre::eyre!("writing allowlist bundle JSON"))?;
        writer.flush().context("writing allowlist bundle")?;
    }
    temp.as_file()
        .sync_all()
        .context("syncing allowlist bundle")?;
    temp.persist_noclobber(path)
        .map_err(|error| error.error)
        .context("saving new allowlist bundle")?;
    Ok(())
}
