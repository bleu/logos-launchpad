use curve_core::{AUTHORITY_PROGRAM_ACCOUNT_ID, compute_admin_role};
use eyre::{Result, eyre};
use lee::{AccountId, Actor};
use lez_compat_core::authority::current_holder;
use serde_json::{Value, json};

use super::{Journey, actor_state, required};

impl Journey {
    pub(in super::super) async fn update_namespace_fee(&self, protocol_fee_bps: u16) -> Result<()> {
        let mut expected = self.namespace_info()?;
        assert_ne!(expected["protocol_fee_bps"], protocol_fee_bps);
        self.write_namespace_settings(
            "update-fee",
            &[
                "--admin",
                &self.fixture.payer.to_string(),
                "--protocol-fee-bps",
                &protocol_fee_bps.to_string(),
            ],
        )
        .await?;
        expected["protocol_fee_bps"] = json!(protocol_fee_bps);
        assert_eq!(self.namespace_info()?, expected, "saved namespace fee");
        assert_eq!(self.namespace_admin().await?, self.fixture.payer);
        Ok(())
    }

    pub(in super::super) async fn handover_namespace_admin(&self) -> Result<()> {
        let expected = self.namespace_info()?;
        let authority_elf = required("LAUNCHPAD_LOCAL_AUTHORITY_ELF")?;
        let nominee = self.fixture.next_admin.to_string();
        let args = [
            "--curve-program-account",
            &self.curve,
            "--role-authority-program-path",
            &authority_elf,
            "--nominee",
            &nominee,
        ];
        let mut nominate = args.to_vec();
        let admin = self.fixture.payer.to_string();
        nominate.extend(["--admin", &admin]);
        self.write("nominate-admin", &nominate).await?;
        assert_eq!(self.namespace_admin().await?, self.fixture.payer);
        assert_eq!(
            self.namespace_info()?,
            expected,
            "settings after nomination"
        );

        self.write("accept-admin", &args).await?;
        assert_eq!(self.namespace_admin().await?, self.fixture.next_admin);
        assert_eq!(
            self.namespace_info()?,
            expected,
            "settings after acceptance"
        );
        Ok(())
    }

    pub(in super::super) async fn update_namespace_treasury(&self) -> Result<()> {
        let mut expected = self.namespace_info()?;
        let treasury = self.fixture.next_admin.to_string();
        assert_ne!(expected["treasury"], treasury);
        self.write_namespace_settings(
            "update-treasury",
            &["--admin", &treasury, "--treasury", &treasury],
        )
        .await?;
        expected["treasury"] = json!(treasury);
        assert_eq!(self.namespace_info()?, expected, "saved namespace treasury");
        assert_eq!(self.namespace_admin().await?, self.fixture.next_admin);
        Ok(())
    }

    pub(in super::super) async fn freeze_namespace(&self) -> Result<()> {
        self.set_namespace_frozen(true).await
    }

    pub(in super::super) async fn unfreeze_namespace(&self) -> Result<()> {
        self.set_namespace_frozen(false).await
    }

    async fn set_namespace_frozen(&self, frozen: bool) -> Result<()> {
        let mut expected = self.namespace_info()?;
        assert_eq!(expected["frozen"], !frozen);
        let command = if frozen {
            "freeze-namespace"
        } else {
            "unfreeze-namespace"
        };
        self.write_namespace_settings(command, &[]).await?;
        expected["frozen"] = json!(frozen);
        assert_eq!(self.namespace_info()?, expected, "settings after {command}");
        assert_eq!(self.namespace_admin().await?, self.fixture.next_admin);
        Ok(())
    }

    fn namespace_info(&self) -> Result<Value> {
        self.cli("namespace-info", &["--curve-program-account", &self.curve])
    }

    async fn namespace_admin(&self) -> Result<AccountId> {
        let role = compute_admin_role(self.fixture.payer, self.curve.parse()?);
        let state = actor_state(
            self.wallet.client(),
            Actor::new(role, AUTHORITY_PROGRAM_ACCOUNT_ID),
        )
        .await?;
        current_holder(&state).map_err(|err| eyre!("namespace administrator role {role}: {err:?}"))
    }

    async fn write_namespace_settings(&self, command: &str, extra: &[&str]) -> Result<()> {
        let curve_elf = required("LAUNCHPAD_LOCAL_CURVE_ELF")?;
        let mut args = vec![
            "--curve-program-path",
            &curve_elf,
            "--curve-program-account",
            &self.curve,
        ];
        args.extend_from_slice(extra);
        self.write(command, &args).await?;
        Ok(())
    }
}
