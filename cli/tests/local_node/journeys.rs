use borsh::BorshSerialize;
use curve_core::token_custody::{
    ATA_PROGRAM_ACCOUNT_ID as ATA, TOKEN_PROGRAM_ACCOUNT_ID as TOKEN, holding_address,
    holding_balance, holding_seed, token, token_actor,
};
use eyre::{Result, eyre};
use lee::{AccountId, Actor, program::Program};
use wallet::{
    AccountIdentity, AccountMention, WalletCore, WalletSequencerClient,
    program_facades::{CreditDelivery, native_token_transfer::NativeTokenTransfer},
};

use super::{check_receipt, configure_namespace, local_wallet_config, required};

#[path = "sale_journey.rs"]
mod sales;

use sales::{Engine, Journey, Sale, Trade};

const NAMESPACE_FEE_BPS: u16 = 125;

#[tokio::test]
#[ignore = "requires the disposable standalone fixture from verify/demo-standalone.sh"]
async fn demonstrate_sale_journeys_on_standalone_lez() -> Result<()> {
    local_wallet_config()?;
    configure_namespace().await?;
    let mut journey = Journey::from_env()?;
    let seeded = journey.fixture.seed(&journey.wallet).await?;
    assert_eq!(seeded.participant_collateral, 100_000);
    assert_eq!(seeded.creator_collateral, 100_000);

    journey.update_namespace_fee(NAMESPACE_FEE_BPS).await?;
    journey.check_shared_token_sales().await?;
    // Guest simulation and CLI startup can take longer on shared runners.
    let end = journey.now().await? + 360;
    let weighted = journey.create(Engine::Weighted, end).await?;
    let curve = journey.create(Engine::Curve, end).await?;
    let fixed = journey.create(Engine::FixedPrice, end).await?;
    journey.handover_creator(&curve).await?;
    for (sale, creator) in [
        (&curve, journey.fixture.successor),
        (&fixed, journey.fixture.creator),
        (&weighted, journey.fixture.creator),
    ] {
        exercise_trades(&journey, sale, creator).await?;
    }

    journey.handover_namespace_admin().await?;
    journey.update_namespace_treasury().await?;
    journey.freeze_namespace().await?;
    journey.collect(&[&weighted], false).await?;
    journey.check_failed_fee_batch([&curve, &fixed]).await?;
    journey.collect(&[&curve, &fixed], false).await?;
    journey.collect(&[&curve, &fixed], true).await?;
    journey.unfreeze_namespace().await?;
    journey.trade(&weighted, Trade::BuyTokens, 20).await?;
    journey.check_lost_create_reply().await?;

    journey.wait_until(end).await?;
    let treasury = journey.fixture.next_admin;
    journey
        .settle(&curve, journey.fixture.successor, treasury)
        .await?;
    for sale in [&fixed, &weighted] {
        journey
            .settle(sale, journey.fixture.creator, treasury)
            .await?;
    }
    journey.check_competing_buys().await
}

async fn exercise_trades(journey: &Journey, sale: &Sale, creator: AccountId) -> Result<()> {
    journey.wait_for_open(sale).await?;
    journey.trade(sale, Trade::BuyTokens, 100).await?;
    journey.set_paused(sale, creator, true).await?;
    journey.set_paused(sale, creator, false).await?;
    journey.trade(sale, Trade::BuyCollateral, 100).await?;
    journey.trade(sale, Trade::SellTokens, 20).await?;
    journey.trade(sale, Trade::SellCollateral, 35).await?;
    Ok(())
}

struct Fixture {
    payer: AccountId,
    creator: AccountId,
    participant: AccountId,
    successor: AccountId,
    next_admin: AccountId,
    collateral: AccountId,
    initial_holding: AccountId,
}

struct SeededBalances {
    participant_collateral: u128,
    creator_collateral: u128,
}

impl Fixture {
    fn from_env() -> Result<Self> {
        let account = |name: &str| -> Result<AccountId> { Ok(required(name)?.parse()?) };
        Ok(Self {
            payer: account("LAUNCHPAD_LOCAL_NAMESPACE")?,
            creator: account("LAUNCHPAD_LOCAL_CREATOR")?,
            participant: account("LAUNCHPAD_LOCAL_PARTICIPANT")?,
            successor: account("LAUNCHPAD_LOCAL_SUCCESSOR")?,
            next_admin: account("LAUNCHPAD_LOCAL_NEXT_ADMIN")?,
            collateral: account("LAUNCHPAD_LOCAL_COLLATERAL")?,
            initial_holding: account("LAUNCHPAD_LOCAL_INITIAL_HOLDING")?,
        })
    }

    async fn seed(
        &self,
        wallet: &WalletCore<impl WalletSequencerClient>,
    ) -> Result<SeededBalances> {
        for recipient in [
            self.creator,
            self.participant,
            self.successor,
            self.next_admin,
        ] {
            let amount = 10_000_000_000;
            println!("seed native fees recipient={recipient} amount={amount}");
            let (hash, _) = NativeTokenTransfer(wallet)
                .transfer(
                    AccountIdentity::Public(self.payer),
                    AccountIdentity::Public(recipient),
                    amount,
                    CreditDelivery::Automatic,
                )
                .await?;
            check_receipt(wallet, hash, true).await?;
            assert_eq!(
                wallet.client().get_account_balance(recipient).await?,
                amount
            );
        }

        let amount = 100_000;
        self.call(
            wallet,
            "issue collateral",
            vec![
                signed(self.collateral, TOKEN),
                signed(self.initial_holding, TOKEN),
            ],
            token::Message::NewDefinition {
                name: "Local collateral".into(),
                total_supply: 2 * amount,
                mint_authority: None,
                holding: self.initial_holding,
            },
        )
        .await?;
        for owner in [self.participant, self.creator] {
            let holding = AccountIdentity::PublicPda {
                program: ATA,
                seed: holding_seed(owner, self.collateral),
            }
            .select_program_actor_state(TOKEN)
            .without_authorization();
            self.call(
                wallet,
                "create collateral ATA",
                vec![
                    read(ATA, ATA),
                    read(self.collateral, TOKEN),
                    holding.clone(),
                ],
                curve_core::token_custody::ata::Message::Create {
                    token_program_id: TOKEN,
                    owner,
                    definition: self.collateral,
                },
            )
            .await?;
            self.call(
                wallet,
                "fund collateral ATA",
                vec![signed(self.initial_holding, TOKEN), holding],
                token::Message::Transfer {
                    to: holding_address(owner, self.collateral),
                    amount,
                },
            )
            .await?;
        }
        Ok(SeededBalances {
            participant_collateral: balance(wallet.client(), self.participant, self.collateral)
                .await?,
            creator_collateral: balance(wallet.client(), self.creator, self.collateral).await?,
        })
    }

    async fn call(
        &self,
        wallet: &WalletCore<impl WalletSequencerClient>,
        label: &str,
        accounts: Vec<AccountMention>,
        message: impl BorshSerialize,
    ) -> Result<()> {
        println!("{label}");
        let hash = wallet
            .send_pub_tx_paid_by(
                accounts,
                0,
                Program::serialize_message(message)?,
                Some(self.payer),
            )
            .await?;
        check_receipt(wallet, hash, true).await?;
        Ok(())
    }
}

fn signed(account: AccountId, program: AccountId) -> AccountMention {
    AccountIdentity::Public(account).select_program_actor_state(program)
}

fn read(account: AccountId, program: AccountId) -> AccountMention {
    AccountIdentity::PublicNoSign(account)
        .select_program_actor_state(program)
        .without_authorization()
}

async fn actor_state(client: &impl WalletSequencerClient, actor: Actor) -> Result<Vec<u8>> {
    let account = client.get_account_view(actor).await?;
    Ok(account.map_or_else(Vec::new, |account| {
        account
            .data
            .actor_state(actor.program_account_id)
            .as_ref()
            .to_vec()
    }))
}

async fn balance(
    client: &impl WalletSequencerClient,
    owner: AccountId,
    definition: AccountId,
) -> Result<u128> {
    let actor = token_actor(holding_address(owner, definition));
    let bytes = actor_state(client, actor).await?;
    let amount = if bytes.is_empty() {
        println!("holding owner={owner} definition={definition} absent");
        0
    } else {
        let amount = holding_balance(&bytes, definition).ok_or_else(|| {
            eyre!(
                "invalid Token holding at {} for {definition}",
                actor.account_id
            )
        })?;
        println!("holding owner={owner} definition={definition} amount={amount}");
        amount
    };
    Ok(amount)
}
