use curve_core::{
    compute_config_pda,
    token_custody::{
        ATA_PROGRAM_ACCOUNT_ID, TOKEN_PROGRAM_ACCOUNT_ID, ata_actor, holding_address, holding_seed,
        token_actor,
    },
};
use eyre::{Result, WrapErr, bail, ensure};
use lee::{AccountId, Actor, ActorState, program::Program};
use lee_core::execution_state::ExecutionError;
use wallet::{
    AccountIdentity, AccountMention, ExecutionFailureKind, WalletCore, WalletSequencerClient,
};

#[allow(clippy::too_many_arguments)]
pub(super) async fn check_fee_batch_rollback(
    wallet: &mut WalletCore<impl WalletSequencerClient>,
    namespace: AccountId,
    namespace_program: AccountId,
    factory_program: AccountId,
    collateral: AccountId,
    treasury: AccountId,
    payer: AccountId,
    sales: [(AccountId, Actor); 2],
) -> Result<()> {
    let [(first_sale, first_pool), (second_sale, second_pool)] = sales;
    let [first_launch, second_launch] =
        [first_sale, second_sale].map(|sale| Actor::new(sale, factory_program));
    let [first_holding, omitted, treasury_holding] =
        [first_pool.account_id, second_pool.account_id, treasury]
            .map(|owner| token_actor(holding_address(owner, collateral)));
    ensure!(
        first_sale != second_sale,
        "fee rollback needs two distinct sales"
    );
    ensure!(
        first_holding != omitted
            && first_holding != treasury_holding
            && omitted != treasury_holding,
        "fee rollback needs distinct pool and treasury collateral holdings"
    );

    let tracked = [
        first_launch,
        second_launch,
        first_pool,
        second_pool,
        first_holding,
        omitted,
        treasury_holding,
    ];
    let mut before = Vec::with_capacity(tracked.len());
    for actor in tracked {
        let state = actor_state(wallet.client(), actor).await?;
        ensure!(
            actor == treasury_holding || !state.is_empty(),
            "missing fixture state for {actor:?}"
        );
        before.push((actor, state));
    }

    // Omit only the later pool's holding so the first payout can run before the revert.
    let accounts: Vec<_> = [
        first_launch,
        second_launch,
        first_pool,
        second_pool,
        Actor::new(
            compute_config_pda(namespace, namespace_program),
            namespace_program,
        ),
        ata_actor(ATA_PROGRAM_ACCOUNT_ID),
        ata_actor(first_pool.account_id),
        ata_actor(second_pool.account_id),
        token_actor(collateral),
    ]
    .into_iter()
    .map(read_mention)
    .chain([first_pool.account_id, treasury].map(|owner| holding_mention(owner, collateral)))
    .collect();
    let message = Program::serialize_message(factory_core::Message::CollectFees {
        namespace,
        namespace_program,
        sales: vec![first_sale, second_sale],
    })?;

    wallet.set_allow_revert(false);
    let reason = match wallet
        .send_pub_tx_paid_by(accounts.clone(), 0, message.clone(), Some(payer))
        .await
    {
        Err(ExecutionFailureKind::SimulatedRevert(reason)) => reason,
        result => {
            bail!("expected the wallet to refuse a simulated fee batch revert, got {result:?}")
        }
    };
    let expected = ExecutionError::UndeclaredActor { actor: omitted }.to_string();
    ensure!(
        reason.contains(&expected),
        "expected an undeclared collateral holding for sale {second_sale}, got {reason}"
    );
    println!("fee_batch_rollback simulated_revert sale={second_sale} reason={reason}");

    wallet.set_allow_revert(true);
    let sent = wallet
        .send_pub_tx_paid_by(accounts, 0, message, Some(payer))
        .await;
    wallet.set_allow_revert(false);
    let hash = sent.wrap_err("submit reverting fee batch")?;
    println!("fee_batch_rollback admitted_hash={hash}");
    super::check_receipt(wallet, hash, false).await?;

    for (actor, state) in before {
        ensure!(
            actor_state(wallet.client(), actor).await? == state,
            "fee batch revert changed {actor:?}"
        );
    }
    println!("fee_batch_rollback sale, pool and collateral holding state unchanged");
    Ok(())
}

fn read_mention(actor: Actor) -> AccountMention {
    AccountIdentity::PublicNoSign(actor.account_id)
        .select_program_actor_state(actor.program_account_id)
        .without_authorization()
}

fn holding_mention(owner: AccountId, collateral: AccountId) -> AccountMention {
    AccountIdentity::PublicPda {
        program: ATA_PROGRAM_ACCOUNT_ID,
        seed: holding_seed(owner, collateral),
    }
    .select_program_actor_state(TOKEN_PROGRAM_ACCOUNT_ID)
    .without_authorization()
}

async fn actor_state(client: &impl WalletSequencerClient, actor: Actor) -> Result<ActorState> {
    let account = client
        .get_account_view(actor)
        .await
        .wrap_err_with(|| format!("read actor {actor:?}"))?;
    Ok(account.map_or_else(ActorState::empty, |account| {
        account.data.actor_state(actor.program_account_id).clone()
    }))
}
