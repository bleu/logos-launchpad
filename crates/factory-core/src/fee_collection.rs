use super::*;

pub(super) fn begin(
    input: &ReceiveInput,
    namespace: AccountId,
    namespace_program: AccountId,
    sales: Vec<AccountId>,
) -> Result<Response, Error> {
    let receiver = input.receiver;
    let Some((&first, rest)) = sales.split_first() else {
        return Err(Error::InvalidTerms);
    };
    if sales.len() > MAX_FEE_COLLECTION_SALES {
        return Err(Error::TooManyFeeCollectionSales);
    }
    if let Some((_, &sale)) = sales
        .iter()
        .enumerate()
        .find(|(index, sale)| sales[..*index].contains(sale))
    {
        return Err(Error::DuplicateFeeCollectionSale(sale));
    }
    if first != receiver.account_id {
        return Err(Error::WrongAccount);
    }
    if input.from.is_some_and(|from| {
        from.program_account_id != receiver.program_account_id
            || from == receiver
            || !rest.is_empty()
    }) {
        return Err(Error::Unauthorized);
    }

    let command = Message::CollectFees {
        namespace,
        namespace_program,
        sales: vec![first],
    };
    let mut response = if let Ok(state) = LbpLaunchState::decode(&input.pre_state) {
        lbp_setup::begin_fee_collection(input, state, command)?
    } else {
        curve::begin_fee_collection(input, command)?
    };
    for &sale in rest {
        response = response.send_sync(
            Actor::new(sale, receiver.program_account_id),
            &Message::CollectFees {
                namespace,
                namespace_program,
                sales: vec![sale],
            },
        );
    }
    Ok(response)
}

pub(super) fn pool_read(command: Message, pool: Actor, read: &impl BorshSerialize) -> Pending {
    Pending {
        command,
        proof: false,
        reads: vec![Read::new(pool, read)],
        values: vec![],
    }
}
