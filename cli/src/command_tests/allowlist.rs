use std::{ffi::OsString, fs, path::Path};

use clap::Parser;
use launchpad_client::{PublicWriteWallet, allowlist::AllowlistBundle};
use serde_json::json;

use super::{FixtureTransport, id, sale_args};
use crate::{args::Cli, run_command};

fn build_args(addresses: &Path, output: &Path) -> Vec<String> {
    let mut args = sale_args("bonding-curve");
    *args.iter_mut().find(|arg| *arg == "sale-info").unwrap() = "build-allowlist".into();
    args.extend([
        "--addresses-file".into(),
        addresses.to_str().unwrap().into(),
        "--output".into(),
        output.to_str().unwrap().into(),
    ]);
    args
}

pub(super) async fn run_offline(args: Vec<impl Into<OsString> + Clone>) -> (u8, Vec<u8>, Vec<u8>) {
    let cli = Cli::try_parse_from(args).unwrap();
    let mut output = Vec::new();
    let mut errors = Vec::new();
    let code = run_command(
        cli,
        || -> eyre::Result<FixtureTransport> {
            panic!("allowlist preparation must not connect to a node")
        },
        || -> eyre::Result<PublicWriteWallet<FixtureTransport>> {
            panic!("allowlist preparation must not open a wallet")
        },
        &mut output,
        &mut errors,
        |_| panic!("allowlist preparation must not ask for trade approval"),
    )
    .await
    .unwrap();
    (code, output, errors)
}

#[tokio::test]
async fn build_allowlist_rejects_invalid_input_without_printing_the_roster() {
    let dir = tempfile::tempdir().unwrap();
    let roster = dir.path().join("approved.json");
    let bundle_path = dir.path().join("allowlist.json");
    let address = id(23).to_string();
    let private = format!("Private/{address}");
    for (input, message) in [
        (
            json!({ "address": address }),
            "invalid allowlist address file JSON",
        ),
        (
            json!([address, private]),
            "expected a public trading address at entry 2",
        ),
    ] {
        fs::write(&roster, serde_json::to_vec(&input).unwrap()).unwrap();
        let (code, output, errors) = run_offline(build_args(&roster, &bundle_path)).await;
        assert_eq!(code, 1);
        assert!(!bundle_path.exists());
        assert!(!String::from_utf8_lossy(&output).contains(&address));
        assert!(!String::from_utf8_lossy(&errors).contains(&address));
        let result: serde_json::Value = serde_json::from_slice(&output).unwrap();
        assert_eq!(result["status"], "error");
        assert!(
            result["error"]["message"]
                .as_str()
                .unwrap()
                .contains(message),
            "{result}"
        );
    }
}

#[cfg(unix)]
#[tokio::test]
async fn build_allowlist_json_requires_a_path_it_can_report() {
    use std::os::unix::ffi::OsStringExt;

    let dir = tempfile::tempdir().unwrap();
    let roster = dir.path().join("approved.json");
    fs::write(&roster, serde_json::to_vec(&[id(23).to_string()]).unwrap()).unwrap();
    let path = dir.path().join(OsString::from_vec(vec![0xff]));
    let mut args: Vec<_> = build_args(&roster, Path::new("unused.json"))
        .into_iter()
        .map(OsString::from)
        .collect();
    *args.last_mut().unwrap() = path.clone().into_os_string();

    let (code, output, errors) = run_offline(args).await;
    assert_eq!(code, 1);
    assert!(errors.is_empty());
    assert!(!path.exists());
    let result: serde_json::Value = serde_json::from_slice(&output).unwrap();
    assert_eq!(result["status"], "error");
    assert_eq!(
        result["error"]["message"],
        "--json requires a UTF-8 output path"
    );
}

#[tokio::test]
async fn build_allowlist_writes_one_private_bundle_without_a_wallet_or_node() {
    let dir = tempfile::tempdir().unwrap();
    let roster = dir.path().join("approved.json");
    let bundle_path = dir.path().join("allowlist.json");
    let address = id(23).to_string();
    fs::write(&roster, serde_json::to_vec(&json!([address])).unwrap()).unwrap();
    let (code, output, errors) = run_offline(build_args(&roster, &bundle_path)).await;
    assert_eq!(code, 0, "{}", String::from_utf8_lossy(&output));
    assert!(errors.is_empty());
    assert!(!String::from_utf8_lossy(&output).contains(&address));

    let bytes = fs::read(&bundle_path).unwrap();
    let bundle: AllowlistBundle = serde_json::from_slice(&bytes).unwrap();
    assert_eq!(bundle.members.len(), 1);
    assert_eq!(bundle.members[0].address, id(23));
    assert!(bundle.policy_for(bundle.sale).is_ok());
    assert_eq!(fs::read_dir(dir.path()).unwrap().count(), 2);
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        assert_eq!(
            fs::metadata(&bundle_path).unwrap().permissions().mode() & 0o777,
            0o600
        );
    }

    let (code, _, _) = run_offline(build_args(&roster, &bundle_path)).await;
    assert_eq!(code, 1);
    assert_eq!(fs::read(&bundle_path).unwrap(), bytes);
}
