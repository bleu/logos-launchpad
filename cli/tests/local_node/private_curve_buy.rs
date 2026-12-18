use std::{borrow::Cow, fs::File, path::Path};

use borsh::BorshSerialize;
use common::{HashType, transaction::LeeTransaction};
use curve_core::{
    PoolAccount,
    token_custody::{
        ATA_PROGRAM_ACCOUNT_ID as ATA, TOKEN_PROGRAM_ACCOUNT_ID as TOKEN, ata, holding_address,
        holding_balance, holding_seed, token, token_actor,
    },
};
use eyre::{Result, ensure, eyre};
use launchpad_client::{
    ExactOutputTradeTerms, FactorySale, Trade, TradeClient, TrustedDeployment, build_buy_invocation,
};
use lee::{
    AccountId, Actor, PredictedCrossMessages, error::LeeError,
    native_token::NATIVE_TOKEN_PROGRAM_ID, privacy_preserving_transaction::circuit::ProgramCatalog,
    program::Program,
};
use lee_core::{
    execution_state::Delivery,
    program::{MessageBody, MessageData, StateReply},
};
use sequencer_service_rpc::SequencerClient;
use serde::Deserialize;
use wallet::{
    AccountIdentity, AccountMention, AsyncDelivery, DEFAULT_GAS_LIMIT, ExecutionFailureKind,
    FeeParams, Promotions, WalletCore, WalletSequencerClient, account::AccountIdWithPrivacy,
};

use super::super::signed;
use super::{Engine, Journey, Sale, actor_state, check_receipt, required};
use crate::configure_namespace;

#[cfg(feature = "standalone-test")]
#[path = "private_curve_buy/direct.rs"]
mod direct;
#[cfg(feature = "standalone-test")]
#[path = "private_curve_buy/lost_reply.rs"]
mod lost_reply;
#[path = "../../../methods/guest/src/private_curve_buy_check.rs"]
mod request;

const OUTPUT: u128 = 100;

#[derive(Deserialize)]
struct Profile {
    deployments: Vec<TrustedDeployment>,
}

#[derive(Clone, Copy)]
struct PrivateHoldings {
    launch_return: AccountId,
    collateral_return: AccountId,
}

#[tokio::test]
#[ignore = "requires the disposable standalone fixture from verify/demo-standalone.sh"]
async fn demonstrate_private_curve_buy_on_standalone_lez() -> Result<()> {
    stage("setup")?;
    configure_namespace().await?;
    let mut journey = Journey::from_env()?;
    journey.fixture.seed(&journey.wallet).await?;
    let sale = journey.create_open_curve().await?;
    let (trader, _) = journey.wallet.create_new_account_public(None);
    let before = BuySnapshot::take(&journey, &sale, trader).await?;
    let profile: Profile = serde_json::from_reader(File::open(&journey.profile)?)?;
    let change = 10;
    let cap = quote_debit(&journey, &sale, &profile).await? + change;

    let programs = private_buy_programs(journey.curve.parse()?)?;
    stage("private-setup")?;
    let holdings = prepare_holdings(&mut journey, &sale, cap, &programs).await?;
    stage("mixed-send")?;
    let hash = prepare_private_buy(
        &journey,
        &sale,
        trader,
        cap,
        change,
        holdings,
        &programs,
        Returns::Immediate,
    )
    .await?
    .send(&journey.wallet, &programs)
    .await
    .map_err(redacted_send_error)?;
    stage("verify-returns")?;
    let (transaction, included_at) = check_receipt(&journey.wallet, hash, true).await?;
    ensure!(matches!(transaction, LeeTransaction::PrivacyPreserving(_)));
    ensure!(sale.trade_window().contains(&included_at));
    let debit = before.check(&journey, &sale, trader, cap).await?;
    sync_to_inclusion(&mut journey.wallet, hash).await?;
    check_private_returns(
        &mut journey.wallet,
        holdings,
        sale.token,
        journey.fixture.collateral,
        cap - debit,
    )
    .await?;
    check_deferred_returns(&mut journey, &profile, &programs, change).await?;
    check_rollback(&mut journey, &profile, &programs, change).await?;
    #[cfg(feature = "standalone-test")]
    lost_reply::check(journey, &profile, &programs, change).await?;
    stage("complete")
}

async fn quote_debit(journey: &Journey, sale: &Sale, profile: &Profile) -> Result<u128> {
    let quote = TradeClient::new(journey.wallet.client(), &profile.deployments)
        .quote(sale.pool, Trade::BuyExactOutput { tokens: OUTPUT })
        .await?;
    Ok(quote.amounts.amount_in)
}

struct BuySnapshot {
    state: PoolAccount,
    launch_vault: u128,
    collateral_vault: u128,
}

impl BuySnapshot {
    async fn take(journey: &Journey, sale: &Sale, trader: AccountId) -> Result<Self> {
        let collateral = journey.fixture.collateral;
        ensure!(journey.holding(trader, sale.token).await? == 0);
        ensure!(journey.holding(trader, collateral).await? == 0);
        Ok(Self {
            state: pool(journey, sale).await?,
            launch_vault: journey.holding(sale.pool, sale.token).await?,
            collateral_vault: journey.holding(sale.pool, collateral).await?,
        })
    }

    async fn check(
        &self,
        journey: &Journey,
        sale: &Sale,
        trader: AccountId,
        cap: u128,
    ) -> Result<u128> {
        let after = Self::take(journey, sale, trader).await?;
        let debit = after
            .collateral_vault
            .checked_sub(self.collateral_vault)
            .ok_or_else(|| eyre!("collateral vault fell"))?;
        ensure!(
            debit > 0 && debit < cap,
            "buy must leave positive collateral change"
        );
        ensure!(after.state.pool.real_reserve0 == self.state.pool.real_reserve0 - OUTPUT);
        ensure!(
            after.state.pool.real_reserve1 + after.state.pool.fees_accrued
                == self.state.pool.real_reserve1 + self.state.pool.fees_accrued + debit
        );
        ensure!(after.launch_vault == self.launch_vault - OUTPUT);
        Ok(debit)
    }
}

async fn check_private_returns(
    wallet: &mut WalletCore<SequencerClient>,
    holdings: PrivateHoldings,
    launch: AccountId,
    collateral: AccountId,
    change: u128,
) -> Result<()> {
    ensure!(
        private_holding(wallet, holdings.launch_return, launch)? == OUTPUT,
        "private launch-token return did not settle"
    );
    ensure!(
        private_holding(wallet, holdings.collateral_return, collateral)? == change,
        "private collateral change did not settle"
    );
    let pending = wallet
        .owned_pending_messages()
        .await
        .map_err(|_| eyre!("could not check pending Token returns"))?;
    ensure!(
        !pending
            .iter()
            .any(|message| message.body.to.program_account_id == TOKEN
                && [holdings.launch_return, holdings.collateral_return]
                    .contains(&message.recipient.account_id())),
        "a Token return still needs a claim"
    );
    Ok(())
}

async fn check_deferred_returns(
    journey: &mut Journey,
    profile: &Profile,
    programs: &PrivateBuyPrograms,
    change: u128,
) -> Result<()> {
    stage("deferred-setup")?;
    let sale = journey.create_sale(Engine::Curve, 8, None, false).await?;
    let (trader, _) = journey.wallet.create_new_account_public(None);
    let collateral = journey.fixture.collateral;
    let before = BuySnapshot::take(journey, &sale, trader).await?;
    let cap = quote_debit(journey, &sale, profile).await? + change;
    let holdings = prepare_holdings(journey, &sale, cap, programs).await?;
    stage("deferred-buy")?;
    let hash = prepare_private_buy(
        journey,
        &sale,
        trader,
        cap,
        change,
        holdings,
        programs,
        Returns::Deferred,
    )
    .await?
    .send(&journey.wallet, programs)
    .await
    .map_err(redacted_send_error)?;
    check_receipt(&journey.wallet, hash, true).await?;
    let debit = before.check(journey, &sale, trader, cap).await?;
    sync_to_inclusion(&mut journey.wallet, hash).await?;
    stage("deferred-balances")?;
    ensure!(private_holding(&journey.wallet, holdings.launch_return, sale.token)? == 0);
    ensure!(private_holding(&journey.wallet, holdings.collateral_return, collateral)? == 0);
    for (stage_name, account, definition, amount) in [
        ("claim-output", holdings.launch_return, sale.token, OUTPUT),
        (
            "claim-change",
            holdings.collateral_return,
            collateral,
            cap - debit,
        ),
    ] {
        stage(stage_name)?;
        let pending = journey
            .wallet
            .owned_pending_messages()
            .await
            .map_err(|_| eyre!("cannot read pending returns"))?;
        let credit = token::Internal::IncreaseBalance { definition, amount };
        let message = pending
            .into_iter()
            .find(|m| {
                m.recipient.account_id() == account
                    && m.body.to == token_actor(m.recipient.address())
                    && m.body.to.account_id != account
                    && m.body.from == token_actor(holding_address(trader, definition))
                    && borsh::from_slice::<token::Internal>(&m.body.message)
                        .is_ok_and(|msg| msg == credit)
            })
            .ok_or_else(|| eyre!("missing deferred Token credit"))?;
        let (claim, _) = journey
            .wallet
            .receive_pending_message_with(
                message,
                vec![signed(journey.fixture.payer, NATIVE_TOKEN_PROGRAM_ID)],
                &programs.catalog,
                None,
                AsyncDelivery::default(),
            )
            .await
            .map_err(redacted_send_error)?;
        check_receipt(&journey.wallet, claim, true).await?;
        sync_to_inclusion(&mut journey.wallet, claim).await?;
        ensure!(private_holding(&journey.wallet, account, definition)? == amount);
        if definition == sale.token {
            ensure!(private_holding(&journey.wallet, holdings.collateral_return, collateral)? == 0);
        }
    }
    check_private_returns(
        &mut journey.wallet,
        holdings,
        sale.token,
        collateral,
        cap - debit,
    )
    .await
}

async fn check_rollback(
    journey: &mut Journey,
    profile: &Profile,
    programs: &PrivateBuyPrograms,
    change: u128,
) -> Result<()> {
    stage("rollback-setup")?;
    let sale = journey.create_sale(Engine::Curve, 6, None, false).await?;
    let (trader, _) = journey.wallet.create_new_account_public(None);
    let collateral = journey.fixture.collateral;
    let cap = quote_debit(journey, &sale, profile).await? + change;
    let holdings = prepare_holdings(journey, &sale, cap, programs).await?;
    let trader_collateral = token_actor(holding_address(trader, collateral));
    let tracked = [
        Actor::new(sale.launch, journey.factory.parse()?),
        journey.pool_actor(&sale)?,
        token_actor(holding_address(sale.pool, sale.token)),
        token_actor(holding_address(sale.pool, collateral)),
        token_actor(holding_address(trader, sale.token)),
        trader_collateral,
    ];
    let mut before = Vec::new();
    for actor in tracked {
        before.push(actor_state(journey.wallet.client(), actor).await?);
    }
    set_public_fee_payer(&mut journey.wallet, journey.fixture.payer);
    report("rollback-holding", &format!("{trader_collateral:?}"))?;
    stage("rollback-send")?;
    let hash = prepare_private_buy(
        journey,
        &sale,
        trader,
        cap,
        change + 1,
        holdings,
        programs,
        Returns::Predicted,
    )
    .await?
    .send(&journey.wallet, programs)
    .await
    .map_err(redacted_send_error)?;
    stage("rollback-receipt")?;
    let (transaction, included_at) = check_receipt(&journey.wallet, hash, false).await?;
    ensure!(matches!(transaction, LeeTransaction::PrivacyPreserving(_)));
    ensure!(sale.trade_window().contains(&included_at));
    stage("rollback-state")?;
    for (actor, state) in tracked.into_iter().zip(before) {
        ensure!(actor_state(journey.wallet.client(), actor).await? == state);
    }
    sync_to_inclusion(&mut journey.wallet, hash).await?;
    ensure!(private_holding(&journey.wallet, holdings.collateral_return, collateral)? == cap);
    ensure!(private_holding(&journey.wallet, holdings.launch_return, sale.token)? == 0);
    stage("rollback-token-call")?;
    let evidence = Path::new(&required("LAUNCHPAD_LOCAL_DATA")?).join("rollback-included");
    ensure!(
        std::fs::read_to_string(evidence).is_ok_and(|observed| observed == hash.to_string()),
        "no node evidence of the failed Token call"
    );
    Ok(())
}

fn set_public_fee_payer(wallet: &mut WalletCore<impl WalletSequencerClient>, payer: AccountId) {
    wallet.set_fee_params(FeeParams {
        payer: Some(AccountIdWithPrivacy::Public(payer)),
        gas_limit: Some(DEFAULT_GAS_LIMIT),
        ..Default::default()
    });
}

async fn pool(journey: &Journey, sale: &Sale) -> Result<PoolAccount> {
    let bytes = actor_state(journey.wallet.client(), journey.pool_actor(sale)?).await?;
    PoolAccount::decode(&bytes).map_err(|_| eyre!("invalid curve pool state"))
}

fn private_holding(
    wallet: &WalletCore<SequencerClient>,
    account: AccountId,
    definition: AccountId,
) -> Result<u128> {
    let state = wallet
        .private_account_state(account)
        .ok_or_else(|| eyre!("private account has no confirmed state"))?;
    holding_balance(state.data.actor_state(TOKEN), definition)
        .ok_or_else(|| eyre!("invalid private Token holding"))
}

fn stage(name: &str) -> Result<()> {
    report("private-stage", name)
}

fn report(file: &str, label: &str) -> Result<()> {
    std::fs::write(
        Path::new(&required("LAUNCHPAD_LOCAL_DATA")?).join(file),
        label,
    )?;
    Ok(())
}

struct PrivateBuyPrograms {
    catalog: ProgramCatalog,
    coordinator: AccountId,
    curve: AccountId,
}

fn private_buy_programs(curve: AccountId) -> Result<PrivateBuyPrograms> {
    buy_programs(curve, "LAUNCHPAD_LOCAL_PRIVATE_BUY_ELF")
}

fn buy_programs(curve: AccountId, guest: &str) -> Result<PrivateBuyPrograms> {
    let coordinator = load_guest(guest)?;
    let coordinator_id = AccountId::for_shadow_program(&coordinator.id());
    let catalog: ProgramCatalog = [
        (coordinator_id, coordinator),
        (TOKEN, load_guest("LAUNCHPAD_LOCAL_TOKEN_ELF")?),
        (ATA, load_guest("LAUNCHPAD_LOCAL_ATA_ELF")?),
        (curve, load_guest("LAUNCHPAD_LOCAL_CURVE_ELF")?),
    ]
    .into_iter()
    .collect();
    Ok(PrivateBuyPrograms {
        catalog: catalog.with_shadow(coordinator_id),
        coordinator: coordinator_id,
        curve,
    })
}

async fn prepare_holdings(
    journey: &mut Journey,
    sale: &Sale,
    cap: u128,
    programs: &PrivateBuyPrograms,
) -> Result<PrivateHoldings> {
    let collateral = journey.fixture.collateral;
    let payer = journey.fixture.payer;
    let (collateral_return, _) = journey.wallet.create_new_account_private(None);
    let (launch_return, _) = journey.wallet.create_new_account_private(None);
    for (account, definition) in [(collateral_return, collateral), (launch_return, sale.token)] {
        let destination = account.to_string().parse()?;
        let mut setup =
            launchpad_client::prepare_private_holding(&journey.wallet, destination, definition)?
                .ok_or_else(|| eyre!("new holding needs setup"))?;
        setup.accounts.push(signed(payer, NATIVE_TOKEN_PROGRAM_ID));
        let hash = send_mixed_message(
            &journey.wallet,
            setup.accounts,
            setup.message,
            &programs.catalog,
            None,
            AsyncDelivery::default(),
        )
        .await
        .map_err(redacted_send_error)?;
        check_receipt(&journey.wallet, hash, true).await?;
        sync(&mut journey.wallet).await?;
        ensure!(private_holding(&journey.wallet, account, definition)? == 0);
        ensure!(
            launchpad_client::prepare_private_holding(&journey.wallet, destination, definition)?
                .is_none(),
            "an existing holding must not require a second setup transaction"
        );
    }

    let funder = journey.fixture.participant;
    let hash = send_mixed(
        &journey.wallet,
        vec![
            signed(funder, ATA),
            public_holding(funder, collateral),
            private_token(collateral_return).without_authorization(),
            signed(payer, NATIVE_TOKEN_PROGRAM_ID),
        ],
        &ata::Message::Transfer {
            token_program_id: TOKEN,
            definition: collateral,
            to: collateral_return,
            amount: cap,
        },
        &programs.catalog,
        None,
        promote_public([0]),
    )
    .await?;
    check_receipt(&journey.wallet, hash, true).await?;
    sync(&mut journey.wallet).await?;
    ensure!(private_holding(&journey.wallet, collateral_return, collateral)? == cap);
    Ok(PrivateHoldings {
        launch_return,
        collateral_return,
    })
}

enum Returns {
    Immediate,
    Predicted,
    Deferred,
}

struct PreparedBuy {
    delivery: AsyncDelivery,
    accounts: Vec<AccountMention>,
    message: MessageData,
    predictions: Option<PredictedCrossMessages>,
}

impl PreparedBuy {
    async fn send(
        self,
        wallet: &WalletCore<impl WalletSequencerClient>,
        programs: &PrivateBuyPrograms,
    ) -> std::result::Result<HashType, ExecutionFailureKind> {
        send_mixed_message(
            wallet,
            self.accounts,
            self.message,
            &programs.catalog,
            self.predictions,
            self.delivery,
        )
        .await
    }
}

#[allow(clippy::too_many_arguments)]
async fn prepare_private_buy(
    journey: &Journey,
    sale: &Sale,
    trader: AccountId,
    cap: u128,
    change: u128,
    holdings: PrivateHoldings,
    programs: &PrivateBuyPrograms,
    returns: Returns,
) -> Result<PreparedBuy> {
    let collateral = journey.fixture.collateral;
    let payer = journey.fixture.payer;
    let PrivateHoldings {
        collateral_return,
        launch_return,
    } = holdings;
    let mut launch_salt = [0; 32];
    hex::decode_to_slice(&sale.salt, &mut launch_salt)?;
    let buy = build_buy_invocation(
        FactorySale {
            namespace: payer,
            factory_program_id: journey.factory.parse()?,
            curve_program_id: programs.curve,
            launch_salt,
            token_definition: sale.token,
            collateral_definition: collateral,
        },
        trader,
        ExactOutputTradeTerms {
            amount_out: OUTPUT,
            max_amount_in: cap,
        },
        None,
        journey.now().await?,
    );
    let mut accounts = vec![
        AccountIdentity::PrivateOwned(collateral_return)
            .select_program_actor_state(programs.coordinator)
            .without_authorization(),
        private_token(collateral_return),
        signed(payer, NATIVE_TOKEN_PROGRAM_ID),
    ];
    let (launch_return, collateral_return, delivery) = if matches!(returns, Returns::Deferred) {
        let (output, mut delivery) = launchpad_client::prepare_private_return(
            &journey.wallet,
            launch_return.to_string().parse()?,
            sale.token,
        )?;
        let (refund, change_delivery) = launchpad_client::prepare_private_return(
            &journey.wallet,
            collateral_return.to_string().parse()?,
            collateral,
        )?;
        delivery.recoveries.extend(change_delivery.recoveries);
        (output, refund, delivery)
    } else {
        accounts.push(private_token(launch_return).without_authorization());
        (launch_return, collateral_return, promote_public([0, 1]))
    };
    accounts.extend(buy.account_mentions());
    let request = request::PrivateCurveBuy {
        curve: buy.destination,
        instruction: buy.instruction,
        collateral,
        launch: sale.token,
        collateral_return,
        launch_return,
        cap,
        output: OUTPUT,
        change,
    };
    let predictions = matches!(returns, Returns::Predicted)
        .then(|| predict_returns(&request, programs.coordinator))
        .transpose()?;
    Ok(PreparedBuy {
        delivery,
        accounts,
        message: Program::serialize_message(&request)?,
        predictions,
    })
}

fn predict_returns(
    buy: &request::PrivateCurveBuy,
    coordinator: AccountId,
) -> Result<PredictedCrossMessages> {
    let trader = buy.curve.account_id;
    let launch = token_actor(holding_address(trader, buy.launch));
    let collateral = token_actor(holding_address(trader, buy.collateral));
    let delivery = |from, to, message| Delivery {
        envelope: MessageBody { from, to, message },
        grants: Default::default(),
        pda_seeds: Default::default(),
    };
    let credit = |definition, amount| {
        Program::serialize_message(&token::Internal::IncreaseBalance { definition, amount })
    };
    let state = token::TokenState::Holding(token::TokenHolding {
        definition_id: buy.collateral,
        balance: 0,
    });
    // Predict the two credits and the empty-holding reply. The node still runs Token.
    Ok(vec![
        vec![],
        vec![],
        vec![],
        vec![delivery(
            launch,
            token_actor(buy.launch_return),
            credit(buy.launch, buy.output)?,
        )],
        vec![delivery(
            collateral,
            token_actor(buy.collateral_return),
            credit(buy.collateral, buy.change)?,
        )],
        vec![delivery(
            collateral,
            Actor::new(buy.collateral_return, coordinator),
            Program::serialize_message(&StateReply {
                state: state.encode().into(),
            })?,
        )],
    ])
}

fn load_guest(name: &str) -> Result<Program> {
    Program::new(Cow::Owned(std::fs::read(required(name)?)?))
        .map_err(|_| eyre!("could not load guest {name}"))
}

fn private_token(account: AccountId) -> AccountMention {
    AccountIdentity::PrivateOwned(account).select_program_actor_state(TOKEN)
}

fn public_holding(owner: AccountId, definition: AccountId) -> AccountMention {
    AccountIdentity::PublicPda {
        program: ATA,
        seed: holding_seed(owner, definition),
    }
    .select_program_actor_state(TOKEN)
    .without_authorization()
}

fn promote_public(ordinals: impl IntoIterator<Item = u64>) -> AsyncDelivery {
    AsyncDelivery {
        promotions: Promotions {
            public: ordinals.into_iter().collect(),
            listed_only: true,
            ..Default::default()
        },
        ..Default::default()
    }
}

async fn send_mixed(
    wallet: &WalletCore<SequencerClient>,
    accounts: Vec<AccountMention>,
    message: &impl BorshSerialize,
    programs: &ProgramCatalog,
    predictions: Option<PredictedCrossMessages>,
    delivery: AsyncDelivery,
) -> Result<HashType> {
    send_mixed_message(
        wallet,
        accounts,
        Program::serialize_message(message)?,
        programs,
        predictions,
        delivery,
    )
    .await
    .map_err(redacted_send_error)
}

async fn send_mixed_message(
    wallet: &WalletCore<impl WalletSequencerClient>,
    accounts: Vec<AccountMention>,
    message: MessageData,
    programs: &ProgramCatalog,
    predictions: Option<PredictedCrossMessages>,
    delivery: AsyncDelivery,
) -> std::result::Result<HashType, ExecutionFailureKind> {
    wallet
        .send_tx(accounts, 0, message, programs, predictions, delivery)
        .await
        .map(|(hash, _)| hash)
}

fn redacted_send_error(error: ExecutionFailureKind) -> eyre::Report {
    let label = match error {
        ExecutionFailureKind::TransactionBuildError(error) => match error {
            LeeError::InvalidInput(_) => "invalid mixed input",
            LeeError::InvalidProgramBehavior(_) => "execution rules rejected a guest call",
            LeeError::OutOfGas { .. } => "execution budget exceeded",
            LeeError::UnknownProgram { .. } => "unknown guest program",
            LeeError::ProgramExecutionFailed(reason) => [
                "Unauthorized",
                "InvalidMessage",
                "InvalidState",
                "InvalidPool",
                "InvalidToken",
                "Underfunded",
                "expected a buy",
                "assertion failed: input.from.is_none()",
                "assertion failed: input.grants.contains",
                "insufficient balance",
                "WrongAccount",
                "curve operation failed",
                "sender holding must authorize",
                "expected a private buy",
                "ATA owner must authorize",
            ]
            .into_iter()
            .find(|label| reason.contains(label))
            .unwrap_or("guest execution failed"),
            LeeError::ProgramExitedWithCode { .. } => "guest execution failed",
            LeeError::CircuitProvingError(_) | LeeError::ProgramProveFailed(_) => {
                "proof build failed"
            }
            _ => "mixed transaction build failed",
        },
        ExecutionFailureKind::SequencerClientError(_)
        | ExecutionFailureKind::MultiSequencerTransactionSendError => "node rejected submission",
        _ => "wallet could not submit the mixed transaction",
    };
    let _ = report("private-error", label);
    eyre!(label)
}

async fn sync_to_inclusion(wallet: &mut WalletCore<SequencerClient>, hash: HashType) -> Result<()> {
    let (_, block) = wallet
        .poll_transaction(hash)
        .await
        .map_err(|_| eyre!("could not find the inclusion block"))?;
    wallet
        .sync_to_block(block)
        .await
        .map_err(|_| eyre!("wallet sync failed"))?;
    Ok(())
}

async fn sync(wallet: &mut WalletCore<SequencerClient>) -> Result<()> {
    wallet
        .sync_to_latest_block()
        .await
        .map_err(|_| eyre!("wallet sync failed"))?;
    Ok(())
}
