use curve_core::token_custody::{DirectPayment, holding_address, token, token_actor};
use lee_core::program::{ReceiveInput, Response, SyncMessage};

lee_core::actor_entrypoint!(raw handle);

fn handle(input: &ReceiveInput) -> Response {
    assert!(input.from.is_none());
    let DirectPayment {
        pool,
        lbp,
        token_in,
        payment,
        min_output,
        exact_output,
        output,
        change,
        now,
    } = borsh::from_slice(&input.message).expect("expected a direct payment");
    let source = token_actor(input.receiver.account_id);
    assert!(input.grants.contains(&source));
    let debit = token::Message::Transfer {
        to: holding_address(pool.account_id, token_in),
        amount: payment,
    };
    let trade = if lbp {
        SyncMessage::new(
            pool,
            &lbp_core::Message::PrivateTrade {
                token_in,
                payment,
                min_output,
                exact_output,
                output,
                change,
                now,
            },
        )
    } else {
        SyncMessage::new(
            pool,
            &curve_core::Message::PrivateTrade {
                token_in,
                payment,
                min_output,
                exact_output,
                output,
                change,
                now,
            },
        )
    };
    // The pool trusts this guest to send the fixed debit before the trade.
    Response::keep_state()
        .send(SyncMessage::new(source, &debit).with_grants([source]))
        .send(trade)
}
