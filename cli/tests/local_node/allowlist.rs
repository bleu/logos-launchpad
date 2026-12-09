use std::{fs, path::PathBuf};

use eyre::{Result, eyre};
use launchpad_client::allowlist::AllowlistBundle;
use lee::AccountId;
use serde_json::json;

use super::{Journey, required};

pub(super) struct LocalAllowlist {
    pub(super) bundle: PathBuf,
    membership: PathBuf,
}

impl LocalAllowlist {
    pub(super) fn build(journey: &Journey, salt: &str, identity: &[&str]) -> Result<Self> {
        let dir = PathBuf::from(required("LAUNCHPAD_LOCAL_DATA")?).join(salt);
        fs::create_dir(&dir)?;
        let addresses = dir.join("addresses.json");
        let bundle = dir.join("allowlist.json");
        fs::write(
            &addresses,
            serde_json::to_vec(&[
                journey.fixture.participant.to_string(),
                journey.fixture.creator.to_string(),
            ])?,
        )?;
        let mut args = identity.to_vec();
        args.extend([
            "--addresses-file",
            addresses
                .to_str()
                .ok_or_else(|| eyre!("invalid scratch path"))?,
            "--output",
            bundle
                .to_str()
                .ok_or_else(|| eyre!("invalid scratch path"))?,
        ]);
        assert_eq!(journey.cli("build-allowlist", &args)?["status"], "written");
        Ok(Self {
            bundle,
            membership: dir.join("membership.json"),
        })
    }

    pub(super) fn membership(
        self,
        namespace: AccountId,
        pool: AccountId,
        participant: AccountId,
    ) -> Result<PathBuf> {
        let bundle: AllowlistBundle = serde_json::from_slice(&fs::read(&self.bundle)?)?;
        assert_eq!(bundle.policy.namespace, *namespace.value());
        assert_eq!(bundle.policy.sale_policy_id, *pool.value());
        let member = bundle
            .members
            .into_iter()
            .find(|entry| entry.address == participant)
            .ok_or_else(|| eyre!("allowlist did not include the fixture participant"))?;
        fs::write(
            &self.membership,
            serde_json::to_vec(&json!({
                "version": 1,
                "namespace": namespace.to_string(),
                "pool": pool.to_string(),
                "address": participant.to_string(),
                "path": member.path,
            }))?,
        )?;
        Ok(self.membership)
    }
}
