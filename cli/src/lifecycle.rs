use std::io::Write;

use eyre::Result;
use launchpad_client::{
    BuyPolicy, CreateSaleRequest, CreatorHandoverAction, FactorySale, LbpCreateRequest,
    PublicWriteWallet, SaleSelection,
};
use wallet::WalletSequencerClient;

use super::{
    allowlist::creation_policy,
    args::{CollectFeesArgs, CreateSaleArgs, CreatorHandoverArgs, GraduationArgs, SaleCreatorArgs},
    current_time,
    distribution::read_distribution_configuration,
    load_deployment,
    write_result::{WriteSuccess, sale_addresses},
};

#[cfg(test)]
mod distribution_tests;

impl CreateSaleArgs {
    fn sale_selection(&self, namespace: lee::AccountId) -> Result<SaleSelection> {
        self.engine.selection(
            namespace,
            self.launch.launch_salt,
            self.collateral_definition.account_id(),
            self.factory_program_account,
            self.engine_program_account,
            self.namespace_program_account,
        )
    }

    fn prepared_sale_request(
        &self,
        sale: FactorySale,
        buy_policy: BuyPolicy,
    ) -> Result<CreateSaleRequest> {
        let mut request = self.sale_request();
        request.buy_policy = buy_policy;
        request.total_supply()?;
        request.graduation_hook = self.prepared_graduation_hook(sale.namespace)?;
        Ok(request)
    }

    pub(super) fn prepared_graduation_hook(
        &self,
        namespace: lee::AccountId,
    ) -> Result<Option<launchpad_client::GraduationHook>> {
        let Some(file) = &self.distribution_configuration else {
            return Ok(self.raw_graduation_hook());
        };
        let configuration = read_distribution_configuration(file)?;
        Ok(Some(launchpad_client::distribution::hook(
            &configuration,
            self.graduation_hook_program_id
                .ok_or_else(|| eyre::eyre!("distribution requires --graduation-hook-program-id"))?,
            self.factory_program_account,
            namespace,
            self.launch.launch_salt,
        )?))
    }
}

pub(super) async fn create_sale<C: WalletSequencerClient>(
    namespace: lee::AccountId,
    args: CreateSaleArgs,
    open_wallet: impl FnOnce() -> Result<PublicWriteWallet<C>>,
) -> Result<WriteSuccess> {
    if args.creator.is_private() {
        return Err(launchpad_client::ClientError::UnsupportedPrivateAuthority.into());
    }
    let selection = args.sale_selection(namespace)?;
    let buy_policy = creation_policy(
        selection,
        args.allowlist_bundle.as_deref(),
        args.allowlist_root,
    )?;
    let (receipt, stage) = match selection {
        SaleSelection::BondingCurve(sale) => {
            let request = args.prepared_sale_request(sale, buy_policy)?;
            let factory = load_deployment(&args.factory_program_path, sale.factory_program_id)?;
            let wallet = open_wallet()?;
            let receipt = launchpad_client::FactorySession::new(&wallet, &factory, args.creator)
                .create_sale(sale, request)
                .await?;
            (receipt, "active")
        }
        SaleSelection::FixedPrice(sale) | SaleSelection::Weighted(sale) => {
            let creator = args.creator.account_id();
            let request = match selection {
                SaleSelection::FixedPrice(_) => LbpCreateRequest::FixedPrice(
                    args.fixed_price_request(sale, creator, buy_policy)?,
                ),
                SaleSelection::Weighted(_) => {
                    LbpCreateRequest::Weighted(args.weighted_request(sale, creator, buy_policy)?)
                }
                SaleSelection::BondingCurve(_) => unreachable!(),
            };
            let factory = load_deployment(&args.factory_program_path, sale.factory_program_id)?;
            let wallet = open_wallet()?;
            let receipt = launchpad_client::create_lbp_sale(&wallet, &factory, request).await?;
            (receipt, "complete")
        }
    };
    Ok(WriteSuccess::creation(
        receipt,
        args.launch.launch_salt,
        stage,
        selection.pool_address(),
    ))
}

pub(super) async fn set_sale_paused<C: WalletSequencerClient>(
    namespace: lee::AccountId,
    args: SaleCreatorArgs,
    paused: bool,
    open_wallet: impl FnOnce() -> Result<PublicWriteWallet<C>>,
) -> Result<WriteSuccess> {
    let sale = args.sale;
    let factory = load_deployment(&sale.factory_program_path, sale.factory_program_account)?;
    let wallet = open_wallet()?;
    let salt = sale.launch.launch_salt;
    let hash =
        launchpad_client::set_sale_paused(&wallet, &factory, namespace, salt, args.creator, paused)
            .await?;
    Ok(WriteSuccess::single(hash, Some(salt)))
}

pub(super) async fn close_sale<C: WalletSequencerClient>(
    namespace: lee::AccountId,
    args: SaleCreatorArgs,
    open_wallet: impl FnOnce() -> Result<PublicWriteWallet<C>>,
) -> Result<WriteSuccess> {
    let sale = args.sale;
    let factory = load_deployment(&sale.factory_program_path, sale.factory_program_account)?;
    let wallet = open_wallet()?;
    let salt = sale.launch.launch_salt;
    let hash =
        launchpad_client::close_sale(&wallet, &factory, namespace, salt, args.creator).await?;
    Ok(WriteSuccess::single(hash, Some(salt)))
}

pub(super) async fn creator_handover<C: WalletSequencerClient>(
    namespace: lee::AccountId,
    args: CreatorHandoverArgs,
    action: CreatorHandoverAction,
    open_wallet: impl FnOnce() -> Result<PublicWriteWallet<C>>,
) -> Result<WriteSuccess> {
    let authority_image = launchpad_client::load_program(&args.role_authority_program_path)?;
    let wallet = open_wallet()?;
    let salt = args.launch.launch_salt;
    let hash = launchpad_client::submit_creator_handover(
        &wallet,
        args.factory_program_account,
        namespace,
        salt,
        &authority_image,
        action,
    )
    .await?;
    Ok(WriteSuccess::single(hash, Some(salt)))
}

pub(super) async fn withdraw_factory_proceeds<C: WalletSequencerClient>(
    namespace: lee::AccountId,
    args: SaleCreatorArgs,
    open_wallet: impl FnOnce() -> Result<PublicWriteWallet<C>>,
) -> Result<WriteSuccess> {
    let sale = args.sale;
    let factory = load_deployment(&sale.factory_program_path, sale.factory_program_account)?;
    let wallet = open_wallet()?;
    let salt = sale.launch.launch_salt;
    let receipt = launchpad_client::withdraw_factory_proceeds(
        &wallet,
        &factory,
        namespace,
        salt,
        args.creator,
        current_time()?,
    )
    .await?;
    Ok(WriteSuccess::lifecycle(receipt, salt))
}

pub(super) async fn graduate<C: WalletSequencerClient>(
    namespace: lee::AccountId,
    args: GraduationArgs,
    open_wallet: impl FnOnce() -> Result<PublicWriteWallet<C>>,
) -> Result<WriteSuccess> {
    let sale = args.sale;
    let factory = load_deployment(&sale.factory_program_path, sale.factory_program_account)?;
    let wallet = open_wallet()?;
    let salt = sale.launch.launch_salt;
    let receipt = launchpad_client::graduate(
        &wallet,
        &factory,
        launchpad_client::GraduationRequest {
            namespace,
            launch_salt: salt,
            creator_hint: args.creator_hint,
            fee_payer: args.fee_payer,
            distribution: args.distribution,
        },
    )
    .await?;
    Ok(WriteSuccess::graduation(receipt, salt))
}

pub(super) async fn claim_creator_allocation<C: WalletSequencerClient>(
    namespace: lee::AccountId,
    args: SaleCreatorArgs,
    open_wallet: impl FnOnce() -> Result<PublicWriteWallet<C>>,
) -> Result<WriteSuccess> {
    let sale = args.sale;
    let factory = load_deployment(&sale.factory_program_path, sale.factory_program_account)?;
    let wallet = open_wallet()?;
    let salt = sale.launch.launch_salt;
    let hash = launchpad_client::claim_creator_allocation(
        &wallet,
        &factory,
        namespace,
        salt,
        args.creator,
        current_time()?,
    )
    .await?;
    Ok(WriteSuccess::single(hash, Some(salt)))
}

pub(super) async fn collect_fees<C: WalletSequencerClient>(
    namespace: lee::AccountId,
    args: CollectFeesArgs,
    open_wallet: impl FnOnce() -> Result<PublicWriteWallet<C>>,
    errors: &mut impl Write,
) -> Result<WriteSuccess> {
    let factory = load_deployment(&args.factory_program_path, args.factory_program_account)?;
    let wallet = open_wallet()?;
    writeln!(
        errors,
        "collect-fees sales={}",
        sale_addresses(&args.sales).join(",")
    )?;
    errors.flush()?;
    let receipt = launchpad_client::collect_fees(
        &wallet,
        &factory,
        namespace,
        args.namespace_program_account,
        &args.sales,
        args.fee_payer,
    )
    .await?;
    Ok(WriteSuccess::fee_collection(receipt))
}
