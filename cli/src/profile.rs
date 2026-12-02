use std::path::Path;

use eyre::{Context, Result, ensure};
use launchpad_client::TrustedDeployment;
use lee::AccountId;
use serde::Deserialize;
use url::Url;

use super::allowlist::read_json;

pub(super) const DEFAULT_FILENAME: &str = "launchpad_profile.json";

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct DeploymentProfile {
    pub(super) sequencer_url: String,
    pub(super) deployments: Vec<TrustedDeployment>,
    pub(super) default_participant: Option<AccountId>,
}

impl DeploymentProfile {
    pub(super) fn load(path: &Path, sequencer_url: &str) -> Result<Self> {
        let description = format!("deployment profile at {}", path.display());
        let profile: Self = read_json(path, &description)?;
        let node = Url::parse(&profile.sequencer_url)
            .context("invalid sequencer_url in deployment profile")?;
        ensure!(
            node.username().is_empty() && node.password().is_none(),
            "deployment profile must not contain sequencer credentials"
        );
        ensure!(
            node == Url::parse(sequencer_url).context("invalid wallet sequencer URL")?,
            "deployment profile sequencer URL does not match the configured wallet node"
        );
        ensure!(
            !profile.deployments.is_empty(),
            "deployment profile has no trusted deployments"
        );
        Ok(profile)
    }
}
