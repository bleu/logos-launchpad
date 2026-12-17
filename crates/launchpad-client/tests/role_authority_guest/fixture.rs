use crate::atomic_creation::upstream_token::issue_collateral;
pub(super) use curve_core::token_custody::TOKEN_PROGRAM_ACCOUNT_ID as TOKEN;
use curve_core::token_custody::{
    ATA_PROGRAM_ACCOUNT_ID as ATA, ata, ata_actor, holding_address, holding_seed, token,
    token_actor,
};
use launchpad_client::{
    ExactInputTradeTerms, ExactOutputTradeTerms, FactorySale, PublicInvocation,
    build_buy_invocation, build_buy_with_collateral_invocation, build_sell_invocation,
};
use lee::{
    AccountId, Actor, PublicAccountEvidence, PublicTransaction, V03State,
    program::Program,
    public_transaction::Message,
    test_utils::{TestSigner, witness_for_zone},
};
use lee_core::{account::Account, execution_state::Authority};
use std::{borrow::Cow, collections::BTreeMap};

pub(super) const AUTHORITY: AccountId = curve_core::AUTHORITY_PROGRAM_ACCOUNT_ID;
pub(super) const CURVE: AccountId = AccountId::new([7; 32]);
pub(super) const FACTORY: AccountId = AccountId::new([17; 32]);
pub(super) const SALT: [u8; 32] = [51; 32];
pub(super) const TREASURY: AccountId = AccountId::new([15; 32]);
pub(super) const ZONE: [u8; 32] = [1; 32];

pub(super) fn holding(owner: AccountId, definition: AccountId) -> Actor {
    token_actor(holding_address(owner, definition))
}

pub(super) fn holding_account(
    owner: AccountId,
    definition: AccountId,
    stored_definition: AccountId,
    balance: u128,
) -> (AccountId, Account) {
    account(
        holding(owner, definition),
        token::TokenState::Holding(token::TokenHolding {
            definition_id: stored_definition,
            balance,
        })
        .encode(),
    )
}

pub(super) fn account(actor: Actor, bytes: Vec<u8>) -> (AccountId, Account) {
    (
        actor.account_id,
        Account::default().with_actor_state(actor.program_account_id, bytes.into()),
    )
}

pub(super) fn balance(state: &V03State, owner: AccountId, definition: AccountId) -> u128 {
    let account = state.get_account_by_id(holding(owner, definition).account_id);
    let bytes = account.data.actor_state(TOKEN);
    if bytes.is_empty() {
        return 0;
    }
    match token::TokenState::decode(bytes) {
        Some(token::TokenState::Holding(holding)) => {
            assert_eq!(holding.definition_id, definition);
            holding.balance
        }
        _ => panic!("expected a Token holding for {owner} and {definition}"),
    }
}

pub(super) fn transfer_tokens(
    state: &mut V03State,
    sender: &TestSigner,
    recipient: AccountId,
    definition: AccountId,
    amount: u128,
) {
    let create = ata_actor(ATA);
    let recipient_holding = holding(recipient, definition);
    execute_with_evidence(
        state,
        create,
        declare(&[create, token_actor(definition), recipient_holding], &[]),
        ata::Message::Create {
            token_program_id: TOKEN,
            owner: recipient,
            definition,
        },
        &[],
        vec![PublicAccountEvidence::Pda {
            program: ATA,
            seed: holding_seed(recipient, definition),
        }],
        1_000,
    )
    .unwrap();
    let owner = id(sender);
    let spender = ata_actor(owner);
    execute(
        state,
        spender,
        declare(&[holding(owner, definition), recipient_holding], &[spender]),
        ata::Message::Transfer {
            token_program_id: TOKEN,
            definition,
            to: recipient_holding.account_id,
            amount,
        },
        &[sender],
    )
    .unwrap();
}

pub(super) fn base_state(namespace: &TestSigner, holders: &[AccountId]) -> (V03State, Vec<Actor>) {
    let namespace_id = id(namespace);
    let mut actors = vec![
        Actor::new(namespace_id, CURVE),
        Actor::new(namespace_id, AUTHORITY),
        Actor::new(curve_core::compute_config_pda(namespace_id, CURVE), CURVE),
        Actor::new(
            curve_core::compute_admin_role(namespace_id, CURVE),
            AUTHORITY,
        ),
        clock_core::clock_actor(),
    ];
    let clock = clock_core::clock_actor();
    for owner in holders {
        actors.extend([Actor::new(*owner, CURVE), Actor::new(*owner, AUTHORITY)]);
    }
    actors.sort();
    actors.dedup();
    let mut state = V03State::new()
        .with_zone(ZONE)
        .with_programs_at(
            [
                (CURVE, guest("LAUNCHPAD_CURVE_ELF")),
                (AUTHORITY, guest("LAUNCHPAD_AUTHORITY_ELF")),
                (clock.program_account_id, guest("LAUNCHPAD_CLOCK_ELF")),
            ]
            .map(|(address, program)| (address, program, true)),
        )
        .with_public_accounts([account(
            clock,
            clock_core::ClockAccountData {
                block_id: 1,
                timestamp: 1_000,
            }
            .to_bytes(),
        )]);
    execute(
        &mut state,
        Actor::new(namespace_id, CURVE),
        declare(
            &actors,
            &[
                Actor::new(namespace_id, CURVE),
                Actor::new(namespace_id, AUTHORITY),
            ],
        ),
        curve_core::Message::InitializeNamespace {
            namespace: namespace_id,
            protocol_fee_bps: 0,
            treasury: TREASURY,
        },
        &[namespace],
    )
    .unwrap();
    (state, actors)
}

pub(super) fn curve_call(
    state: &mut V03State,
    pool: AccountId,
    signer: &TestSigner,
    instruction: curve_core::Message,
) -> Result<(), lee::error::LeeError> {
    curve_call_at(state, pool, signer, instruction, 1_000)
}

pub(super) fn curve_call_at(
    state: &mut V03State,
    pool: AccountId,
    signer: &TestSigner,
    instruction: curve_core::Message,
    inclusion_timestamp_ms: u64,
) -> Result<(), lee::error::LeeError> {
    let saved =
        curve_core::PoolAccount::decode(state.get_account_by_id(pool).data.actor_state(CURVE))
            .unwrap();
    let sale = FactorySale {
        namespace: saved.namespace,
        factory_program_id: FACTORY,
        curve_program_id: CURVE,
        launch_salt: SALT,
        token_definition: saved.token0_definition_id,
        collateral_definition: saved.token1_definition_id,
    };
    let trader = id(signer);
    let call = match instruction {
        curve_core::Message::SwapExactInput {
            token_in,
            membership,
            amount_in,
            min_amount_out,
            now,
        } => {
            let terms = ExactInputTradeTerms {
                amount_in,
                min_amount_out,
            };
            if token_in == sale.collateral_definition {
                build_buy_with_collateral_invocation(sale, trader, terms, membership, now)
            } else {
                assert_eq!(token_in, saved.token0_definition_id);
                assert!(membership.is_none());
                build_sell_invocation(sale, trader, terms, now)
            }
        }
        curve_core::Message::SwapExactOutput {
            token_in,
            membership,
            amount_out,
            max_amount_in,
            now,
        } => {
            let mut call = build_buy_invocation(
                sale,
                trader,
                ExactOutputTradeTerms {
                    amount_out,
                    max_amount_in,
                },
                membership,
                now,
            );
            // Keep the raw exact-output sell for the pause rejection case.
            let curve_core::Message::Execute { instruction, .. } = &mut call.instruction else {
                unreachable!();
            };
            let curve_core::Message::SwapExactOutput {
                token_in: asset, ..
            } = instruction.as_mut()
            else {
                unreachable!();
            };
            *asset = token_in;
            call
        }
        _ => panic!("expected a curve trade"),
    };
    execute_invocation(state, &call, &[signer], inclusion_timestamp_ms)
}

pub(super) fn rejected_without_changes(
    state: &mut V03State,
    operation: impl FnOnce(&mut V03State) -> Result<(), lee::error::LeeError>,
    reason: &str,
) {
    let before = state.clone();
    let result = operation(state);
    assert!(
        matches!(&result, Err(lee::error::LeeError::ProgramExecutionFailed(error)) if error.contains(reason)),
        "expected {reason}, got {result:?}"
    );
    assert!(
        *state == before,
        "rejected operation changed runtime state or nonce"
    );
}

pub(super) fn key(byte: u8) -> TestSigner {
    TestSigner::new(byte)
}

pub(super) fn id(key: &TestSigner) -> AccountId {
    key.account_id()
}

pub(super) fn role_holder(state: &V03State, role: AccountId) -> AccountId {
    lez_compat_core::authority::current_holder(
        state.get_account_by_id(role).data.actor_state(AUTHORITY),
    )
    .unwrap()
}

pub(super) fn signed_role_call(
    state: &mut V03State,
    actors: &[Actor],
    signer: &TestSigner,
    instruction: lez_compat_core::authority::Message,
) -> Result<(), lee::error::LeeError> {
    let seat = Actor::new(id(signer), AUTHORITY);
    execute(
        state,
        seat,
        declare(actors, &[seat]),
        instruction,
        &[signer],
    )
}

pub(super) fn declare(actors: &[Actor], grants: &[Actor]) -> Vec<(Actor, Authority)> {
    actors
        .iter()
        .copied()
        .filter(|actor| !grants.contains(actor))
        .map(|actor| (actor, Authority::None))
        .chain(
            grants
                .iter()
                .copied()
                .map(|actor| (actor, Authority::Signer)),
        )
        .collect()
}

pub(super) fn declare_mentions(mentions: &[wallet::AccountMention]) -> Vec<(Actor, Authority)> {
    mentions
        .iter()
        .map(|mention| {
            let authority = if mention.authorizes {
                Authority::Signer
            } else {
                Authority::None
            };
            (mention.actor(), authority)
        })
        .collect()
}

pub(super) fn invocation_evidence(
    state: &V03State,
    mentions: &[wallet::AccountMention],
) -> Vec<PublicAccountEvidence> {
    mentions
        .iter()
        .filter(|mention| {
            state
                .get_account_by_id_ref(mention.actor().account_id)
                .is_none()
        })
        .filter_map(|mention| match mention.identity {
            wallet::AccountIdentity::PublicPda { program, seed } => {
                Some(PublicAccountEvidence::Pda { program, seed })
            }
            _ => None,
        })
        .collect()
}

pub(super) fn execute_invocation(
    state: &mut V03State,
    call: &PublicInvocation<impl borsh::BorshSerialize>,
    signers: &[&TestSigner],
    inclusion_timestamp_ms: u64,
) -> Result<(), lee::error::LeeError> {
    let mentions = call.account_mentions();
    let nonces = signers
        .iter()
        .map(|signer| (id(signer), state.get_account_by_id(id(signer)).nonce))
        .collect();
    let message = Message::new(
        call.destination,
        call.message_bytes().unwrap(),
        declare_mentions(&mentions),
        nonces,
        None,
        invocation_evidence(state, &mentions),
    );
    let witnesses = witness_for_zone(&message, &state.zone(), signers);
    state
        .transition_from_public_transaction(
            &PublicTransaction::new(message, witnesses),
            1,
            inclusion_timestamp_ms,
        )
        .map(|_| ())
}

pub(super) fn guest(variable: &str) -> Program {
    let path = std::env::var(variable)
        .unwrap_or_else(|_| panic!("set {variable} to a freshly built guest ELF"));
    Program::new(Cow::Owned(
        std::fs::read(&path).unwrap_or_else(|error| panic!("cannot read {path}: {error}")),
    ))
    .unwrap()
}

pub(super) fn execute(
    state: &mut V03State,
    receiver: Actor,
    actors: Vec<(Actor, Authority)>,
    instruction: impl borsh::BorshSerialize,
    keys: &[&TestSigner],
) -> Result<(), lee::error::LeeError> {
    execute_at(state, receiver, actors, instruction, keys, 1_000)
}

pub(super) fn execute_at(
    state: &mut V03State,
    receiver: Actor,
    actors: Vec<(Actor, Authority)>,
    instruction: impl borsh::BorshSerialize,
    keys: &[&TestSigner],
    inclusion_timestamp_ms: u64,
) -> Result<(), lee::error::LeeError> {
    execute_with_evidence(
        state,
        receiver,
        actors,
        instruction,
        keys,
        vec![],
        inclusion_timestamp_ms,
    )
}

pub(super) fn execute_with_evidence(
    state: &mut V03State,
    receiver: Actor,
    actors: Vec<(Actor, Authority)>,
    instruction: impl borsh::BorshSerialize,
    keys: &[&TestSigner],
    evidence: Vec<lee::PublicAccountEvidence>,
    inclusion_timestamp_ms: u64,
) -> Result<(), lee::error::LeeError> {
    execute_with_evidence_events(
        state,
        receiver,
        actors,
        instruction,
        keys,
        evidence,
        inclusion_timestamp_ms,
    )
    .map(|_| ())
}

fn execute_with_evidence_events(
    state: &mut V03State,
    receiver: Actor,
    actors: Vec<(Actor, Authority)>,
    instruction: impl borsh::BorshSerialize,
    keys: &[&TestSigner],
    evidence: Vec<lee::PublicAccountEvidence>,
    inclusion_timestamp_ms: u64,
) -> Result<Vec<lee_core::program::TransactionEvent>, lee::error::LeeError> {
    let nonces = keys
        .iter()
        .map(|key| (id(key), state.get_account_by_id(id(key)).nonce))
        .collect::<BTreeMap<_, _>>();
    let mut message = Message::try_new(receiver, actors, nonces, instruction).unwrap();
    message.admission_evidence.extend(evidence);
    let witnesses = witness_for_zone(&message, &state.zone(), keys);
    state.transition_from_public_transaction(
        &PublicTransaction::new(message, witnesses),
        1,
        inclusion_timestamp_ms,
    )
}

pub(super) struct FactoryFixture {
    pub(super) state: V03State,
    pub(super) inclusion_timestamp_ms: u64,
    pub(super) actors: Vec<Actor>,
    pub(super) namespace: AccountId,
    pub(super) factory: AccountId,
    pub(super) pool: AccountId,
    pub(super) definition: AccountId,
    pub(super) collateral: AccountId,
    evidence: Vec<PublicAccountEvidence>,
}

impl FactoryFixture {
    pub(super) fn handoff_creator(&mut self, current: &TestSigner, next: &TestSigner) {
        use lez_compat_core::authority::Message;

        let role = factory_core::compute_curve_creator_role_pda(self.namespace, FACTORY, SALT);
        signed_role_call(
            &mut self.state,
            &self.actors,
            current,
            Message::Nominate {
                role,
                next: id(next),
            },
        )
        .unwrap();
        signed_role_call(
            &mut self.state,
            &self.actors,
            next,
            Message::Accept {
                role,
                pda_seed: None,
            },
        )
        .unwrap();
    }

    pub(super) fn include_holding(&mut self, owner: AccountId, definition: AccountId) {
        self.actors
            .extend([ata_actor(owner), holding(owner, definition)]);
        self.evidence.push(PublicAccountEvidence::Pda {
            program: ATA,
            seed: curve_core::token_custody::holding_seed(owner, definition),
        });
    }

    pub(super) fn sale(&self) -> FactorySale {
        FactorySale {
            namespace: self.namespace,
            factory_program_id: FACTORY,
            curve_program_id: CURVE,
            launch_salt: SALT,
            token_definition: self.definition,
            collateral_definition: self.collateral,
        }
    }

    pub(super) fn call(
        &mut self,
        signer: &TestSigner,
        command: factory_core::Message,
    ) -> Result<(), lee::error::LeeError> {
        self.call_with_events(signer, command).map(|_| ())
    }

    pub(super) fn call_with_events(
        &mut self,
        signer: &TestSigner,
        command: factory_core::Message,
    ) -> Result<Vec<lee_core::program::TransactionEvent>, lee::error::LeeError> {
        let grants = match &command {
            factory_core::Message::CreateFactoryPool { .. } => {
                vec![Actor::new(id(signer), AUTHORITY), ata_actor(id(signer))]
            }
            factory_core::Message::ContinueCreation { .. }
            | factory_core::Message::ClaimCreatorAllocation { .. }
            | factory_core::Message::WithdrawFactoryProceeds { .. }
            | factory_core::Message::SetPaused { .. }
            | factory_core::Message::CloseSale { .. } => {
                vec![Actor::new(id(signer), AUTHORITY)]
            }
            _ => vec![],
        };
        execute_with_evidence_events(
            &mut self.state,
            Actor::new(self.factory, FACTORY),
            declare(&self.actors, &grants),
            command,
            &[signer],
            self.evidence.clone(),
            self.inclusion_timestamp_ms,
        )
    }
}

pub(super) fn factory_fixture() -> FactoryFixture {
    factory_fixture_with_supply(450)
}

pub(super) fn factory_fixture_with_supply(supply: u128) -> FactoryFixture {
    let namespace = key(47);
    let holders = [id(&key(48)), id(&key(49))];
    let (state, actors) = base_state(&namespace, &holders);
    let mut state = state.with_programs_at(
        [
            (FACTORY, guest("LAUNCHPAD_FACTORY_ELF")),
            (TOKEN, guest("LAUNCHPAD_UPSTREAM_TOKEN_ELF")),
            (ATA, guest("LAUNCHPAD_ATA_ELF")),
        ]
        .map(|(address, program)| (address, program, true)),
    );
    let collateral = issue_collateral(&mut state, &holders.map(|owner| (owner, 1_000)));
    let token_salt = [90; 32];
    let issue = launchpad_client::build_create_token_invocation(
        FACTORY,
        holders[0],
        token_salt,
        "BLUE".into(),
        supply,
    )
    .unwrap();
    execute_invocation(&mut state, &issue, &[&key(48)], 1_000).unwrap();
    let definition = launchpad_client::token_definition_id(FACTORY, holders[0], token_salt);
    assert_eq!(balance(&state, holders[0], definition), supply);
    curve_sale_fixture(
        state,
        actors,
        id(&namespace),
        definition,
        collateral,
        &holders,
    )
}

pub(super) fn curve_sale_fixture(
    state: V03State,
    mut actors: Vec<Actor>,
    namespace: AccountId,
    definition: AccountId,
    collateral: AccountId,
    holders: &[AccountId],
) -> FactoryFixture {
    let factory = factory_core::compute_factory_pda(namespace, FACTORY, SALT);
    let pool = curve_core::compute_pool_pda(namespace, CURVE, definition, collateral, factory);
    let mint = factory_core::compute_mint_pda(namespace, FACTORY, SALT);
    let escrow = factory_core::compute_escrow_pda(namespace, FACTORY, SALT);
    actors.extend([
        Actor::new(factory, FACTORY),
        Actor::new(factory, CURVE),
        Actor::new(pool, CURVE),
        Actor::new(
            factory_core::compute_curve_creator_role_pda(namespace, FACTORY, SALT),
            AUTHORITY,
        ),
        token_actor(definition),
        token_actor(collateral),
        ata_actor(ATA),
    ]);
    let mut fixture = FactoryFixture {
        state,
        inclusion_timestamp_ms: 1_000,
        actors,
        namespace,
        factory,
        pool,
        definition,
        collateral,
        evidence: [
            factory_core::compute_factory_seed(namespace, SALT),
            factory_core::compute_curve_creator_role_seed(namespace, SALT),
            factory_core::compute_mint_seed(namespace, SALT),
            factory_core::compute_escrow_seed(namespace, SALT),
        ]
        .map(|seed| PublicAccountEvidence::Pda {
            program: FACTORY,
            seed,
        })
        .into_iter()
        .chain([PublicAccountEvidence::Pda {
            program: CURVE,
            seed: curve_core::compute_pool_pda_seed(namespace, definition, collateral, factory),
        }])
        .collect(),
    };
    fixture.include_holding(mint, definition);
    fixture.include_holding(escrow, definition);
    fixture.include_holding(TREASURY, collateral);
    for owner in [factory, pool].into_iter().chain(holders.iter().copied()) {
        fixture.include_holding(owner, definition);
        fixture.include_holding(owner, collateral);
    }
    fixture
}
