use curve_core::token_custody::{
    TOKEN_PROGRAM_ACCOUNT_ID as TOKEN, ata, ata_actor, create_holding, holding_address, token,
    token_actor,
};
use lee_core::{
    account::AccountId,
    program::{ReceiveInput, Response, StateReply, SyncMessage},
};

#[path = "../private_curve_buy_check.rs"]
mod request;

lee_core::actor_entrypoint!(raw handle);

fn handle(input: &ReceiveInput) -> Response {
    if let Some(from) = input.from {
        assert_eq!(from.program_account_id, TOKEN);
        let reply: StateReply = borsh::from_slice(&input.message).expect("expected a Token reply");
        let Some(token::TokenState::Holding(holding)) = token::TokenState::decode(&reply.state)
        else {
            panic!("expected the public collateral holding");
        };
        assert_eq!(holding.balance, 0, "public collateral change remains");
        return Response::keep_state();
    }

    let buy: request::PrivateCurveBuy = borsh::from_slice(&input.message).expect("expected a buy");
    let trader = buy.curve.account_id;
    let trader_grant = ata_actor(trader);
    let collateral_source = token_actor(input.receiver.account_id);
    let holding = holding_address(trader, buy.collateral);
    Response::keep_state()
        .send(create_holding(trader, buy.collateral))
        .send(
            SyncMessage::new(
                collateral_source,
                &token::Message::Transfer { to: holding, amount: buy.cap },
            )
            .with_grants([collateral_source]),
        )
        .send(SyncMessage::new(buy.curve, &buy.instruction).with_grants([buy.curve, trader_grant]))
        .send(return_tokens(trader, buy.launch, buy.launch_return, buy.output))
        .send(return_tokens(trader, buy.collateral, buy.collateral_return, buy.change))
        // A stale quote must not leave collateral on the public trader.
        .send_sync(token_actor(holding), &token::Message::ReadState)
}

fn return_tokens(
    trader: AccountId,
    definition: AccountId,
    to: AccountId,
    amount: u128,
) -> SyncMessage {
    let owner = ata_actor(trader);
    SyncMessage::new(
        owner,
        &ata::Message::Transfer {
            token_program_id: TOKEN,
            definition,
            to,
            amount,
        },
    )
    .with_grants([owner])
}
