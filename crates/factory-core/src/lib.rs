//! Launch setup and mechanism-specific settlement over synchronous actor calls.
use borsh::{BorshDeserialize, BorshSerialize};
pub use curve_core::events;
use eligibility_policy::BuyPolicy;
use events::*;
use lee_core::{
    account::{AccountId, Actor},
    program::{PdaSeed, ReceiveInput, Response, StateReply, SyncMessage},
};
use lez_compat_core::authority;
use serde::{Deserialize, Serialize};

mod curve;
mod fee_collection;
mod lbp_setup;
mod token_creation;
pub use curve_core::{
    AUTHORITY_PROGRAM_ACCOUNT_ID, EarlyClosePolicy, EndingPolicy, SettlementAmounts,
    SettlementError, SettlementProgress, TOKEN_PROGRAM_ACCOUNT_ID,
};
pub use lbp_core::{SettlementReceipt, SettlementReply};
pub use lbp_setup::{
    CreatorAllocationRelease, FixedPrice, FixedPriceInputs, LbpCreationStage, LbpLaunchState,
    LbpSetupMode, SaleStart, WeightedInputs,
};
pub use lbp_setup::{
    LbpCreationStage as FixedPriceCreationStage, LbpLaunchState as FixedPriceLaunchState,
};

use curve_core::CreatorFeeRate;
pub use curve_core::TradeMode;

pub const MAX_FEE_COLLECTION_SALES: usize = 3;

#[derive(Debug, Clone, Copy, PartialEq, Eq, BorshSerialize, BorshDeserialize)]
pub enum CreationStage {
    Depositing,
    Allocated,
    PoolPrepared,
    Active,
}
#[derive(Debug, Clone, Copy, PartialEq, Eq, BorshSerialize, BorshDeserialize)]
pub enum SettlementStage {
    Unstarted,
    Ready,
    Withdrawn { unsold: u128, collateral_due: u128 },
    Complete,
}
impl SettlementStage {
    pub fn progress(self) -> SettlementProgress {
        match self {
            Self::Unstarted | Self::Ready | Self::Withdrawn { .. } => {
                SettlementProgress::Unselected
            }
            Self::Complete => SettlementProgress::ManualComplete,
        }
    }
    pub fn is_manual_settlement_complete(self) -> bool {
        self.progress().is_complete()
    }
}
#[derive(Debug, Clone, PartialEq, Eq, BorshSerialize, BorshDeserialize)]
pub struct FactoryState {
    pub buy_policy: BuyPolicy,
    pub early_close_policy: EarlyClosePolicy,
    pub ending_policy: EndingPolicy,
    pub trade_mode: TradeMode,
    pub creator_fee_bps: u16,
    pub creator_fee_recipient: AccountId,
    pub per_block_token_limit: Option<u128>,
    pub creation_stage: CreationStage,
    pub settlement_stage: SettlementStage,
    pub end_timestamp: Option<u64>,
    pub namespace: AccountId,
    pub launch_salt: [u8; 32],
    pub token_definition_id: AccountId,
    pub collateral_definition_id: AccountId,
    pub sale_reserve: u128,
    pub creator_allocation: u128,
    pub deposit: u128,
    pub total_supply: u128,
    pub mint_authority: Option<AccountId>,
    pub virtual_token_reserve: u128,
    pub virtual_collateral_reserve: u128,
    pub curve_program_id: AccountId,
    pub creator_role_id: AccountId,
    pub name: String,
    pub uri: String,
    pub creator_escrow_id: AccountId,
    pub pool_id: AccountId,
    pub creator_allocation_claimed: bool,
    pending: Option<Pending>,
}
fn launch_event(
    namespace: AccountId,
    factory: AccountId,
    pool: AccountId,
    engine: PricingEngineV1,
    kind: SaleEventKindV1,
) -> lee_core::program::ProgramEvent {
    curve_core::sale_event(SaleEventV1::new(
        *namespace.value(),
        engine,
        EventSubjectV1::Launch {
            factory: *factory.value(),
            pool: *pool.value(),
        },
        kind,
    ))
}

impl FactoryState {
    fn event(&self, factory: AccountId, kind: SaleEventKindV1) -> lee_core::program::ProgramEvent {
        launch_event(
            self.namespace,
            factory,
            self.pool_id,
            PricingEngineV1::Curve,
            kind,
        )
    }
    fn allocation_event(
        &self,
        response: Response,
        factory: AccountId,
        creator: AccountId,
    ) -> Response {
        if self.creator_allocation == 0 || creator == self.creator_escrow_id {
            return response;
        }
        response.event(self.event(
            factory,
            SaleEventKindV1::AllocationReleased {
                definition: *self.token_definition_id.value(),
                recipient: *creator.value(),
                amount: self.creator_allocation,
                release: AllocationReleaseV1::AfterEnd,
            },
        ))
    }
    fn response(&self) -> Response {
        Response::set_state(borsh::to_vec(self).unwrap())
    }
    fn next(&self) -> Response {
        let pending = self.pending.as_ref().unwrap();
        let read = &pending.reads[pending.values.len()];
        let mut call = SyncMessage::new(read.actor, &());
        call.message = read.message.clone();
        self.response().send(call)
    }
    fn validate_terms(&self) -> Result<(), Error> {
        if required_deposit(self.sale_reserve, self.creator_allocation)
            .map_err(|_| Error::InvalidState)?
            != self.deposit
        {
            return Err(Error::InvalidState);
        }
        validate_creator_fee(
            self.creator_fee_bps,
            self.creator_fee_recipient,
            self.pool_id,
        )
        .map_err(|_| Error::InvalidState)?;
        curve_core::BlockAllocation::new(self.per_block_token_limit)
            .map_err(|_| Error::InvalidState)?;
        validate_curve_policies(self.ending_policy, self.end_timestamp)
            .map_err(|_| Error::InvalidState)
    }
    /// Check canonical factory identity and stored setup terms.
    pub fn validate(&self, actor: Actor) -> Result<(), Error> {
        self.validate_terms()?;
        if actor.account_id
            != compute_factory_pda(self.namespace, actor.program_account_id, self.launch_salt)
            || self.token_definition_id == AccountId::default()
            || self.token_definition_id == self.collateral_definition_id
            || self.creator_role_id
                != compute_curve_creator_role_pda(
                    self.namespace,
                    actor.program_account_id,
                    self.launch_salt,
                )
            || self.creator_escrow_id
                != compute_escrow_pda(self.namespace, actor.program_account_id, self.launch_salt)
            || self.pool_id
                != curve_core::compute_pool_pda(
                    self.namespace,
                    self.curve_program_id,
                    self.token_definition_id,
                    self.collateral_definition_id,
                    actor.account_id,
                )
        {
            return Err(Error::WrongAccount);
        }
        Ok(())
    }
    pub fn decode(bytes: &[u8]) -> Result<Self, Error> {
        let state: Self = borsh::from_slice(bytes).map_err(|_| Error::InvalidState)?;
        state.validate_terms()?;
        Ok(state)
    }
}
#[derive(Debug, Clone, PartialEq, Eq, BorshSerialize, BorshDeserialize)]
pub enum Message {
    CreateFactoryPool {
        buy_policy: BuyPolicy,
        early_close_policy: EarlyClosePolicy,
        ending_policy: EndingPolicy,
        trade_mode: u8,
        creator_fee_bps: u16,
        creator_fee_recipient: AccountId,
        per_block_token_limit: Option<u128>,
        namespace: AccountId,
        launch_salt: [u8; 32],
        token_definition_id: AccountId,
        uri: String,
        sale_reserve: u128,
        creator_allocation: u128,
        virtual_token_reserve: u128,
        virtual_collateral_reserve: u128,
        end_timestamp: Option<u64>,
        curve_program_id: AccountId,
        collateral_definition_id: AccountId,
        creator: AccountId,
        now: u64,
    },
    ContinueCreation {
        creator: AccountId,
        now: u64,
    },
    ClaimCreatorAllocation {
        creator: AccountId,
        now: u64,
    },
    WithdrawFactoryProceeds {
        creator: AccountId,
        now: u64,
    },
    CreateFixedPriceLbp {
        inputs: FixedPriceInputs,
    },
    ContinueFixedPriceCreation {
        expected_stage: LbpCreationStage,
        creator: AccountId,
        now: u64,
    },
    ReadState,
    CreateWeightedLbp {
        inputs: WeightedInputs,
    },
    ContinueWeightedCreation {
        expected_stage: LbpCreationStage,
        creator: AccountId,
    },
    SetWeightedPaused {
        emergency_authority: AccountId,
        paused: bool,
    },
    WithdrawWeightedProceeds {
        creator: AccountId,
    },
    ClaimWeightedAllocation {
        creator: AccountId,
    },
    SetPaused {
        emergency_authority: AccountId,
        paused: bool,
    },
    CollectFees {
        namespace: AccountId,
        namespace_program: AccountId,
        sales: Vec<AccountId>,
    },
    CloseSale {
        creator: AccountId,
    },
    CreateToken {
        token_salt: [u8; 32],
        name: String,
        total_supply: u128,
    },
}
pub type Instruction = Message;
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CreateError {
    InvalidTradeMode,
    SaleReserveZero,
    VirtualTokenReserveNotAboveSaleReserve,
    VirtualReserveZero,
    VirtualReserveAboveBound,
    SaleCostsOneCollateralUnit { minimum: u128 },
    BlockTokenLimitTooLow { minimum: u128 },
    MissingEndOrEarlyClose,
    SupplyOverflow,
    EmptyName,
    EmptyUri,
}
impl std::fmt::Display for CreateError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::SaleCostsOneCollateralUnit { minimum } => write!(
                f,
                "one collateral unit buys the entire sale before fees; increase the sale allocation to at least {minimum}"
            ),
            Self::BlockTokenLimitTooLow { minimum } => write!(
                f,
                "remove the per-block token limit or raise it to at least {minimum}"
            ),
            Self::MissingEndOrEarlyClose => {
                f.write_str("set an end timestamp or allow the creator to close the sale early")
            }
            _ => write!(f, "{self:?}"),
        }
    }
}
impl std::error::Error for CreateError {}
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Error {
    InvalidMessage,
    InvalidState,
    Unauthorized,
    WrongAccount,
    AlreadyInitialized,
    InvalidTerms,
    InvalidDefinition,
    InvalidCustody,
    StaleStage,
    CreationPending,
    NotClosed,
    AlreadyClaimed,
    AlreadySettled,
    Overflow,
    DuplicateFeeCollectionSale(AccountId),
    TooManyFeeCollectionSales,
}
impl std::fmt::Display for Error {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "{self:?}")
    }
}
impl std::error::Error for Error {}
impl From<SettlementError> for Error {
    fn from(error: SettlementError) -> Self {
        match error {
            SettlementError::AlreadySettled => Self::AlreadySettled,
        }
    }
}
impl From<lez_compat_core::Error> for Error {
    fn from(_: lez_compat_core::Error) -> Self {
        Self::Unauthorized
    }
}

pub fn validate_creator_fee(rate: u16, recipient: AccountId, pool: AccountId) -> Result<(), Error> {
    CreatorFeeRate::new(rate).map_err(|_| Error::InvalidTerms)?;
    if recipient == pool || (rate != 0 && recipient == AccountId::default()) {
        return Err(Error::InvalidTerms);
    }
    Ok(())
}

pub fn required_deposit(sale: u128, allocation: u128) -> Result<u128, CreateError> {
    if sale == 0 {
        return Err(CreateError::SaleReserveZero);
    }
    sale.checked_add(allocation)
        .ok_or(CreateError::SupplyOverflow)
}
pub fn validate_curve_parameters(
    sale: u128,
    token: u128,
    collateral: u128,
) -> Result<(), CreateError> {
    if token <= sale {
        return Err(CreateError::VirtualTokenReserveNotAboveSaleReserve);
    }
    if token == 0 || collateral == 0 {
        return Err(CreateError::VirtualReserveZero);
    }
    if token >= pool::VIRTUAL_RESERVE_BOUND || collateral >= pool::VIRTUAL_RESERVE_BOUND {
        return Err(CreateError::VirtualReserveAboveBound);
    }
    // With the initial invariant, one net collateral unit buys floor(token / (collateral + 1)).
    let minimum = token / (collateral + 1) + 1;
    if sale < minimum {
        return Err(CreateError::SaleCostsOneCollateralUnit { minimum });
    }
    Ok(())
}
pub fn validate_curve_creation(
    sale: u128,
    token: u128,
    collateral: u128,
    per_block_token_limit: Option<u128>,
    end_timestamp: Option<u64>,
    early_close_policy: EarlyClosePolicy,
) -> Result<(), CreateError> {
    validate_curve_parameters(sale, token, collateral)?;
    let minimum = token.div_ceil(collateral);
    if per_block_token_limit.is_some_and(|limit| limit < minimum) {
        return Err(CreateError::BlockTokenLimitTooLow { minimum });
    }
    if end_timestamp.is_none() && early_close_policy == EarlyClosePolicy::Disabled {
        return Err(CreateError::MissingEndOrEarlyClose);
    }
    Ok(())
}
fn seed(namespace: AccountId, tag: &[u8], salt: [u8; 32]) -> PdaSeed {
    use risc0_zkvm::sha::{Impl, Sha256 as _};
    let mut bytes = [0; 96];
    bytes[..tag.len()].copy_from_slice(tag);
    bytes[32..64].copy_from_slice(&salt);
    bytes[64..].copy_from_slice(namespace.value());
    PdaSeed::new(Impl::hash_bytes(&bytes).as_bytes().try_into().unwrap())
}
pub fn compute_factory_seed(namespace: AccountId, salt: [u8; 32]) -> PdaSeed {
    seed(namespace, b"factory", salt)
}
pub fn compute_definition_seed(creator: AccountId, token_salt: [u8; 32]) -> PdaSeed {
    seed(creator, b"definition", token_salt)
}
pub fn compute_initial_holding_seed(creator: AccountId, token_salt: [u8; 32]) -> PdaSeed {
    seed(creator, b"initial-holding", token_salt)
}
pub fn compute_mint_seed(namespace: AccountId, salt: [u8; 32]) -> PdaSeed {
    seed(namespace, b"mint", salt)
}
pub fn compute_metadata_seed(namespace: AccountId, salt: [u8; 32]) -> PdaSeed {
    seed(namespace, b"metadata", salt)
}
pub fn compute_escrow_seed(namespace: AccountId, salt: [u8; 32]) -> PdaSeed {
    seed(namespace, b"escrow", salt)
}
pub fn compute_creator_role_seed(namespace: AccountId, salt: [u8; 32]) -> PdaSeed {
    seed(namespace, b"creator-role", salt)
}
pub fn compute_factory_pda(namespace: AccountId, program: AccountId, salt: [u8; 32]) -> AccountId {
    AccountId::for_public_pda(&program, &compute_factory_seed(namespace, salt))
}
pub fn compute_definition_pda(
    creator: AccountId,
    program: AccountId,
    token_salt: [u8; 32],
) -> AccountId {
    AccountId::for_public_pda(&program, &compute_definition_seed(creator, token_salt))
}
pub fn compute_mint_pda(namespace: AccountId, program: AccountId, salt: [u8; 32]) -> AccountId {
    AccountId::for_public_pda(&program, &compute_mint_seed(namespace, salt))
}
pub fn compute_metadata_pda(namespace: AccountId, program: AccountId, salt: [u8; 32]) -> AccountId {
    AccountId::for_public_pda(&program, &compute_metadata_seed(namespace, salt))
}
pub fn compute_escrow_pda(namespace: AccountId, program: AccountId, salt: [u8; 32]) -> AccountId {
    AccountId::for_public_pda(&program, &compute_escrow_seed(namespace, salt))
}
pub fn compute_creator_role_pda(
    namespace: AccountId,
    program: AccountId,
    salt: [u8; 32],
) -> AccountId {
    AccountId::for_public_pda(&program, &compute_creator_role_seed(namespace, salt))
}
pub fn compute_curve_creator_role_seed(namespace: AccountId, salt: [u8; 32]) -> PdaSeed {
    seed(namespace, b"curve-creator-role", salt)
}
pub fn compute_curve_creator_role_pda(
    namespace: AccountId,
    program: AccountId,
    salt: [u8; 32],
) -> AccountId {
    AccountId::for_public_pda(&program, &compute_curve_creator_role_seed(namespace, salt))
}
#[derive(Debug, Clone, PartialEq, Eq, BorshSerialize, BorshDeserialize)]
struct Pending {
    command: Message,
    proof: bool,
    reads: Vec<Read>,
    values: Vec<Vec<u8>>,
}
#[derive(Debug, Clone, PartialEq, Eq, BorshSerialize, BorshDeserialize)]
struct Read {
    actor: Actor,
    message: Vec<u8>,
}
impl Pending {
    fn pause(
        input: &ReceiveInput,
        command: Message,
        namespace: AccountId,
        program: AccountId,
        emergency_authority: AccountId,
    ) -> Result<Self, Error> {
        if !input
            .grants
            .contains(&Actor::new(emergency_authority, program))
        {
            return Err(Error::Unauthorized);
        }
        Ok(Self {
            command,
            proof: false,
            reads: vec![Read::new(
                Actor::new(curve_core::compute_config_pda(namespace, program), program),
                &curve_core::Message::ReadNamespace { namespace },
            )],
            values: vec![],
        })
    }
}

fn verify_emergency(
    reply: &StateReply,
    namespace: AccountId,
    signer: AccountId,
) -> Result<(), Error> {
    let config = curve_core::Config::decode(&reply.state).map_err(|_| Error::InvalidState)?;
    if config.namespace != namespace || config.emergency.authority() != signer {
        return Err(Error::Unauthorized);
    }
    Ok(())
}

impl Read {
    fn new<T: BorshSerialize>(actor: Actor, message: &T) -> Self {
        Self {
            actor,
            message: borsh::to_vec(message).unwrap(),
        }
    }
}

fn token_read(address: AccountId) -> Read {
    use curve_core::token_custody::{token, token_actor};
    Read::new(token_actor(address), &token::Message::ReadState)
}

fn launch_definition(
    bytes: &[u8],
    deposit: u128,
) -> Result<curve_core::token_custody::token::TokenDefinition, Error> {
    use curve_core::token_custody::token::TokenState;
    match borsh::from_slice(bytes) {
        Ok(TokenState::Definition(token)) if token.total_supply >= deposit => Ok(token),
        _ => Err(Error::InvalidDefinition),
    }
}

fn deposit_call(
    input: &ReceiveInput,
    creator: AccountId,
    marker: [u8; 8],
) -> Result<SyncMessage, Error> {
    let grants = [
        Actor::new(creator, AUTHORITY_PROGRAM_ACCOUNT_ID),
        curve_core::token_custody::ata_actor(creator),
    ];
    if !grants.iter().all(|grant| input.grants.contains(grant)) {
        return Err(Error::Unauthorized);
    }
    Ok(SyncMessage::new(input.receiver, &marker).with_grants(grants))
}

fn ata_read(owner: AccountId, definition: AccountId) -> Read {
    token_read(curve_core::token_custody::holding_address(
        owner, definition,
    ))
}

fn ata_balance(bytes: &[u8], definition: AccountId) -> Result<u128, Error> {
    curve_core::token_custody::holding_balance(bytes, definition).ok_or(Error::InvalidCustody)
}

fn validate_window(
    ending: EndingPolicy,
    start: Option<u64>,
    end: Option<u64>,
) -> Result<(), Error> {
    ending
        .validate(start, end)
        .map_err(|_| Error::InvalidTerms)?;
    let _ = curve_core::with_time_bounds(Response::keep_state(), start, end)
        .map_err(|_| Error::InvalidTerms)?;
    Ok(())
}
pub fn validate_curve_policies(ending: EndingPolicy, end: Option<u64>) -> Result<(), Error> {
    if ending == EndingPolicy::Manual {
        return Err(Error::InvalidTerms);
    }
    validate_window(ending, None, end)
}

pub fn validate_curve_expiry(end: Option<u64>, now: u64) -> Result<(), Error> {
    if end.is_some_and(|end| now >= end) {
        return Err(Error::InvalidTerms);
    }
    Ok(())
}

pub fn handle(input: &ReceiveInput) -> Result<Response, Error> {
    if let Some(result) = token_creation::resume(input) {
        return result;
    }
    let saved = FactoryState::decode(&input.pre_state).ok();
    let command = saved
        .as_ref()
        .and_then(|state| {
            state
                .pending
                .as_ref()
                .map(|pending| pending.command.clone())
        })
        .or_else(|| borsh::from_slice::<Message>(&input.message).ok());
    let expiry = match command {
        Some(Message::CreateFactoryPool {
            end_timestamp, now, ..
        }) => {
            validate_curve_expiry(end_timestamp, now)?;
            end_timestamp
        }
        Some(Message::ContinueCreation { now, .. }) => {
            let end = saved.as_ref().and_then(|state| state.end_timestamp);
            validate_curve_expiry(end, now)?;
            end
        }
        _ => None,
    };
    let mut response = handle_inner(input)?;
    if let Some(end) = expiry {
        let upper = curve_core::timestamp_millis(end).map_err(|_| Error::InvalidTerms)?;
        let upper = response
            .validity
            .timestamps
            .end()
            .map_or(upper, |existing| existing.min(upper));
        response = match response.validity.timestamps.start() {
            Some(start) => response
                .try_timestamp_window(start..upper)
                .map_err(|_| Error::InvalidTerms)?,
            None => response.timestamp_window(..upper),
        };
    }
    Ok(response)
}

fn handle_inner(input: &ReceiveInput) -> Result<Response, Error> {
    if let Some(result) = lez_compat_core::clock::resume(input) {
        return result.map_err(|error| match error {
            lez_compat_core::Error::Unauthorized => Error::Unauthorized,
            lez_compat_core::Error::InvalidMessage => Error::InvalidMessage,
            lez_compat_core::Error::OutsideTimeBounds => Error::InvalidTerms,
            _ => Error::InvalidState,
        });
    }

    if let Some(result) = curve::resume(input) {
        return result;
    }
    if let Some(result) = lbp_setup::resume(input) {
        return result;
    }
    let message: Message = borsh::from_slice(&input.message).map_err(|_| Error::InvalidMessage)?;
    if matches!(
        message,
        Message::ContinueCreation { .. }
            | Message::ContinueFixedPriceCreation { .. }
            | Message::ContinueWeightedCreation { .. }
    ) && input.from != Some(input.receiver)
    {
        return Err(Error::Unauthorized);
    }
    match message {
        Message::CreateToken {
            token_salt,
            name,
            total_supply,
        } => token_creation::begin(input, token_salt, name, total_supply),
        Message::CollectFees {
            namespace,
            namespace_program,
            sales,
        } => fee_collection::begin(input, namespace, namespace_program, sales),
        command @ (Message::SetPaused { .. } | Message::CloseSale { .. }) => {
            if LbpLaunchState::decode(&input.pre_state).is_ok() {
                lbp_setup::begin_payout(input, command)
            } else {
                curve::begin_control(input, command)
            }
        }
        message @ (Message::ClaimCreatorAllocation { .. }
        | Message::WithdrawFactoryProceeds { .. })
            if FixedPriceLaunchState::decode(&input.pre_state).is_ok() =>
        {
            lbp_setup::begin_payout(input, message)
        }
        message @ Message::ClaimCreatorAllocation { .. } => curve::begin_claim(input, message),
        message @ Message::WithdrawFactoryProceeds { .. } => {
            curve::begin_settlement(input, message)
        }
        message @ Message::ContinueCreation { .. } => curve::begin(input, message),
        message @ Message::CreateFactoryPool { .. } => curve::create(input, message),
        Message::ReadState => {
            if let Ok(state) = LbpLaunchState::decode(&input.pre_state) {
                if input.receiver.account_id
                    != compute_factory_pda(
                        state.namespace,
                        input.receiver.program_account_id,
                        state.launch_salt,
                    )
                {
                    return Err(Error::WrongAccount);
                }
            } else {
                FactoryState::decode(&input.pre_state)?.validate(input.receiver)?;
            }
            Ok(Response::keep_state().send_sync(
                input.from.ok_or(Error::Unauthorized)?,
                &StateReply::from(input),
            ))
        }
        Message::ContinueFixedPriceCreation {
            expected_stage,
            creator,
            now,
        } => lbp_setup::begin(input, expected_stage, creator, now, false),
        Message::CreateFixedPriceLbp { inputs } => lbp_setup::create_fixed(input, inputs),
        command @ (Message::SetWeightedPaused { .. }
        | Message::WithdrawWeightedProceeds { .. }
        | Message::ClaimWeightedAllocation { .. }) => lbp_setup::begin_payout(input, command),
        Message::CreateWeightedLbp { inputs } => lbp_setup::create_weighted(input, inputs),
        Message::ContinueWeightedCreation {
            expected_stage,
            creator,
        } => lbp_setup::begin(input, expected_stage, creator, 0, true),
    }
}
