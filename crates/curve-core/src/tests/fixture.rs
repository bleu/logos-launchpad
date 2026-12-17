use crate::{
    Message, PoolAccount, compute_config_pda, compute_pool_pda,
    token_custody::{
        ATA_PROGRAM_ACCOUNT_ID, ata, ata_actor, holding_address,
        token::{TokenDefinition, TokenHolding, TokenState},
        token_actor,
    },
};
use lee_core::account::{AccountId, Actor, ActorState};
use lee_core::program::{PdaSeed, ReceiveInput, Response, StateReply, SyncMessage};

pub(super) const PROGRAM: AccountId = AccountId::new([7; 32]);

pub(super) const NS: AccountId = AccountId::new([51; 32]);

pub(super) const FACTORY: AccountId = AccountId::new([17; 32]);
pub(super) const FACTORY_SEED: [u8; 32] = [3; 32];

pub(super) const HOLDER: AccountId = AccountId::new([91; 32]);

pub(super) const TOKEN0: AccountId = AccountId::new([1; 32]);

pub(super) const TOKEN1: AccountId = AccountId::new([2; 32]);

pub(super) fn owner() -> AccountId {
    AccountId::for_public_pda(&FACTORY, &PdaSeed::new(FACTORY_SEED))
}

pub(super) fn pool_id() -> AccountId {
    compute_pool_pda(NS, PROGRAM, TOKEN0, TOKEN1, owner())
}

pub(super) fn handle(input: &ReceiveInput) -> Result<Response, crate::Error> {
    crate::handle(input, FACTORY)
}

pub(super) fn call(
    receiver: AccountId,
    state: ActorState,
    from: Option<Actor>,
    message: Message,
) -> ReceiveInput {
    ReceiveInput {
        receiver: Actor::new(receiver, PROGRAM),
        pre_state: state,
        from,
        message: borsh::to_vec(&message).unwrap(),
        grants: Default::default(),
    }
}

pub(super) fn namespace() -> ActorState {
    let mut signed = call(
        NS,
        ActorState::empty(),
        None,
        Message::InitializeNamespace {
            namespace: NS,
            protocol_fee_bps: 100,
            treasury: AccountId::new([6; 32]),
        },
    );
    signed.grants.insert(signed.receiver);
    let forward = handle(&signed).unwrap().sync_messages.remove(0);
    handle(&ReceiveInput {
        receiver: forward.to,
        from: Some(signed.receiver),
        grants: Default::default(),
        pre_state: ActorState::empty(),
        message: forward.message,
    })
    .unwrap()
    .post_state
    .unwrap()
}

pub(super) fn create_message() -> Message {
    Message::CreatePool {
        buy_policy: crate::BuyPolicy::Open,
        pause_policy: crate::PausePolicy::Disabled,
        early_close_policy: crate::EarlyClosePolicy::default(),
        ending_policy: crate::EndingPolicy::Scheduled,
        creator_fee_bps: 0,
        creator_fee_recipient: AccountId::default(),
        per_block_token_limit: None,
        namespace: NS,
        token0_definition_id: TOKEN0,
        token1_definition_id: TOKEN1,
        allowed_input_token: None,
        token0_amount: 800,
        token1_amount: 25,
        virtual_reserve0: 1000,
        virtual_reserve1: 100,
        close_timestamp: Some(42),
        close_on_depletion: None,
        factory_seed: FACTORY_SEED,
    }
}

pub(super) fn create_request(message: Message) -> ReceiveInput {
    call(
        pool_id(),
        ActorState::empty(),
        Some(Actor::new(owner(), PROGRAM)),
        message,
    )
}

pub(super) fn reply_to(
    state: ActorState,
    query: &SyncMessage,
    message: Vec<u8>,
) -> Result<Response, crate::Error> {
    handle(&ReceiveInput {
        receiver: Actor::new(pool_id(), PROGRAM),
        from: Some(query.to),
        grants: Default::default(),
        pre_state: state,
        message,
    })
}

pub(super) fn pool_state() -> PoolAccount {
    PoolAccount {
        buy_policy: crate::BuyPolicy::Open,
        trade_control: crate::TradeControl::new(crate::PausePolicy::Disabled),
        early_close: crate::EarlyCloseControl::Disabled,
        allowed_input_token: None,
        funded: true,
        closure_observed: false,
        block_allocation: Default::default(),
        namespace: NS,
        token0_definition_id: TOKEN0,
        token1_definition_id: TOKEN1,
        owner: owner(),
        owner_program: (FACTORY, FACTORY_SEED),
        creator_fee_recipient: AccountId::default(),
        pool: pool::Pool::create(pool::PoolCreateParams {
            token0_amount: 800,
            token1_amount: 100,
            virtual_reserve0: 1000,
            virtual_reserve1: 100,
            ending_policy: pool::EndingPolicy::Scheduled,
            creator_fee_bps: 0,
            close_timestamp: Some(42),
            close_on_depletion: None,
        })
        .unwrap(),
    }
}

pub(super) fn start(state: &PoolAccount, message: Message) -> Result<Response, crate::Error> {
    let sender = if matches!(
        message,
        Message::ActivatePool { .. }
            | Message::SetPaused { .. }
            | Message::WithdrawReserves { .. }
            | Message::CloseEarly
    ) {
        Actor::new(owner(), FACTORY)
    } else {
        Actor::new(HOLDER, PROGRAM)
    };
    let needs_token = matches!(
        message,
        Message::SwapExactInput { .. }
            | Message::SwapExactOutput { .. }
            | Message::SellExactOutput { .. }
    );
    let mut input = call(
        pool_id(),
        borsh::to_vec(state).unwrap().into(),
        Some(sender),
        message,
    );
    if needs_token {
        input.grants.insert(ata_actor(HOLDER));
    }
    handle(&input)
}

pub(super) fn answer_reads(
    mut response: Response,
    state: &PoolAccount,
    config: ActorState,
    balances: [u128; 2],
) -> Result<Response, crate::Error> {
    let mut queued = Vec::new();
    while response
        .post_state
        .as_ref()
        .is_some_and(|s| s.starts_with(b"LZCVPEND"))
    {
        queued.extend(response.sync_messages.drain(..).rev());
        let query = queued.pop().unwrap();
        let is_commit = query.to == Actor::new(pool_id(), PROGRAM);
        if !is_commit {
            assert!(query.grants.is_empty());
        }
        if query.to == clock_core::clock_actor() {
            response.sync_messages.push(query);
            response.sync_messages.extend(queued.into_iter().rev());
            break;
        }
        let (from, bytes) = if is_commit {
            (query.to, query.message)
        } else if query.to == Actor::new(compute_config_pda(NS, PROGRAM), PROGRAM) {
            (
                query.to,
                borsh::to_vec(&StateReply {
                    state: config.clone(),
                })
                .unwrap(),
            )
        } else if [TOKEN0, TOKEN1].map(token_actor).contains(&query.to) {
            (
                query.to,
                token_reply(TokenState::Definition(TokenDefinition {
                    name: "Token".into(),
                    total_supply: 10000,
                    authority: None,
                })),
            )
        } else {
            let side = [TOKEN0, TOKEN1]
                .iter()
                .position(|definition| {
                    query.to == token_actor(holding_address(pool_id(), *definition))
                })
                .expect("expected a canonical vault read");
            (
                query.to,
                token_reply(TokenState::Holding(TokenHolding {
                    definition_id: [TOKEN0, TOKEN1][side],
                    balance: balances[side],
                })),
            )
        };
        response = handle(&ReceiveInput {
            receiver: Actor::new(pool_id(), PROGRAM),
            from: Some(from),
            grants: if is_commit {
                query.grants
            } else {
                Default::default()
            },
            pre_state: response.post_state.unwrap(),
            message: bytes,
        })?;
    }
    let _ = state;
    Ok(response)
}

pub(super) fn ata_transfers(response: &Response) -> Vec<ata::Message> {
    response
        .sync_messages
        .iter()
        .filter(|call| call.to.program_account_id == ATA_PROGRAM_ACCOUNT_ID)
        .map(|call| borsh::from_slice(&call.message).unwrap())
        .filter(|message| matches!(message, ata::Message::Transfer { .. }))
        .collect()
}

pub(super) fn token_reply(state: TokenState) -> Vec<u8> {
    borsh::to_vec(&StateReply {
        state: state.encode().into(),
    })
    .unwrap()
}

pub(super) fn event_kinds(response: &Response) -> Vec<crate::events::SaleEventKindV1> {
    use crate::events::{EventSubjectV1, PricingEngineV1, SaleEventV1};
    use risc0_zkvm::sha::{Impl, Sha256 as _};
    let digest = Impl::hash_bytes(SaleEventV1::SELECTOR_NAME.as_bytes());
    response
        .events
        .iter()
        .map(|event| {
            assert_eq!(event.selector.as_slice(), &digest.as_bytes()[..8]);
            let payload: SaleEventV1 = borsh::from_slice(&event.data).unwrap();
            assert_eq!(payload.version, 1);
            assert_eq!(payload.namespace, *NS.value());
            assert_eq!(payload.engine, PricingEngineV1::Curve);
            assert_eq!(
                payload.subject,
                EventSubjectV1::Pool {
                    pool: *pool_id().value()
                }
            );
            payload.kind
        })
        .collect()
}
