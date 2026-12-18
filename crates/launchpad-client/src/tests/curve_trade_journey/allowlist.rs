use super::*;

#[tokio::test]
async fn an_allowlisted_buy_can_be_quoted_but_not_prepared_without_membership() {
    let sale = sale();
    let mut transport = trade_fixture();
    let (mut state, mut pool) = trade_state();
    let policy = crate::AllowlistPolicy {
        version: 1,
        namespace: *sale.namespace.value(),
        sale_policy_id: *state.pool_id.value(),
        root: [19; 32],
    };
    state.buy_policy = crate::BuyPolicy::Allowlist(policy);
    pool.buy_policy = state.buy_policy.clone();
    save_trade_state(&mut transport, &state, &pool);
    let trade = Trade::BuyExactOutput { tokens: 400 };
    assert_eq!(
        trade_client(&transport)
            .quote(pool_address(), trade)
            .await
            .unwrap()
            .bound,
        TradeBound::MaxInput(272)
    );
    let participant = AccountId::new([99; 32]);
    let result = trade_client(&transport)
        .prepare(pool_address(), trade, participant)
        .await;
    assert!(
        matches!(result, Err(ClientError::TradeMembershipRequired)),
        "{result:?}"
    );
}

fn allowlisted_trade_fixture(approved: AccountId) -> (FixtureTransport, TradeMembership) {
    let mut transport = trade_fixture();
    let (mut state, mut pool) = trade_state();
    let selected_sale = SaleSelection::BondingCurve(sale());
    let bundle = AllowlistBundle::build(selected_sale, &[approved.to_string()]).unwrap();
    state.buy_policy = crate::BuyPolicy::Allowlist(bundle.policy);
    pool.buy_policy = state.buy_policy.clone();
    save_trade_state(&mut transport, &state, &pool);
    let member = bundle.members.into_iter().next().unwrap();
    let membership = TradeMembership {
        version: 1,
        namespace: sale().namespace,
        pool: state.pool_id,
        address: member.address,
        path: member.path,
    };
    (transport, membership)
}

#[tokio::test]
async fn approved_participant_submits_an_exact_output_buy_with_membership() {
    let approved = public_account_id(&PublicAccountSecret::new([1; 32]));
    let (mut transport, membership) = allowlisted_trade_fixture(approved);
    let hash = HashType([44; 32]);
    transport.deploy(CURVE_PROGRAM_ID, ENGINE_IMAGE_ID);
    transport.acknowledge(hash, Some(TransactionReceipt::EXEMPT));
    let home = tempfile::tempdir().unwrap();
    let (wallet, participant) = write_wallet(home.path(), transport.clone(), WriteTransport::new);
    let expected_path = membership.path.clone();
    let pool_id = membership.pool;

    let prepared = trade_client(wallet.client())
        .prepare(
            pool_address(),
            Trade::BuyExactOutput { tokens: 400 },
            TradeParticipant {
                account: participant,
                membership: Some(membership),
            },
        )
        .await
        .unwrap();
    assert_eq!(prepared.quote().bound, TradeBound::MaxInput(272));
    assert_eq!(prepared.submit(&wallet).await.unwrap(), hash);

    let Some((LeeTransaction::Public(tx), _)) = transport.get_transaction(hash).await.unwrap()
    else {
        panic!("expected a signed public transaction");
    };
    assert_eq!(tx.check_stateless().unwrap(), [participant]);
    let head = V03State::new().with_zone(TEST_ZONE);
    authenticate_transaction_at_head(&tx, &head, |_, _| None).unwrap();
    let bytes = tx.message.execution.root.message.as_ref();
    let curve_core::Message::Execute { pool, instruction } = borsh::from_slice(bytes).unwrap()
    else {
        panic!("expected a signed curve trade");
    };
    assert_eq!(pool, pool_id);
    assert!(matches!(
        *instruction,
        curve_core::Message::SwapExactOutput {
            amount_out: 400,
            max_amount_in: 272,
            membership: Some(path),
            ..
        } if path == expected_path
    ));
}

#[tokio::test]
async fn membership_file_version_and_sale_must_match() {
    let participant = AccountId::new([60; 32]);
    let (transport, membership) = allowlisted_trade_fixture(participant);
    let wrong_id = AccountId::new([61; 32]);
    for invalid in [
        TradeMembership {
            version: 2,
            ..membership.clone()
        },
        TradeMembership {
            namespace: wrong_id,
            ..membership.clone()
        },
        TradeMembership {
            pool: wrong_id,
            ..membership
        },
    ] {
        let version = invalid.version;
        let result = trade_client(&transport)
            .prepare(
                pool_address(),
                Trade::BuyExactOutput { tokens: 400 },
                TradeParticipant {
                    account: participant,
                    membership: Some(invalid),
                },
            )
            .await;
        assert!(matches!(
            (version, result),
            (2, Err(ClientError::TradeMembershipVersion))
                | (1, Err(ClientError::TradeMembershipSaleMismatch))
        ));
    }
}

#[tokio::test]
async fn membership_address_must_match_the_selected_trader() {
    let participant = AccountId::new([60; 32]);
    let (transport, mut membership) = allowlisted_trade_fixture(participant);
    membership.address = AccountId::new([61; 32]);
    let result = trade_client(&transport)
        .prepare(
            pool_address(),
            Trade::BuyExactOutput { tokens: 400 },
            TradeParticipant {
                account: participant,
                membership: Some(membership),
            },
        )
        .await;
    assert!(matches!(
        result,
        Err(ClientError::TradeMembershipTraderMismatch)
    ));
}

#[tokio::test]
async fn only_allowlisted_buys_accept_membership() {
    let participant = AccountId::new([60; 32]);
    let (allowlisted, membership) = allowlisted_trade_fixture(participant);
    let open = trade_fixture();
    for (transport, trade) in [
        (&open, Trade::BuyExactOutput { tokens: 400 }),
        (&allowlisted, Trade::SellExactOutput { collateral: 40 }),
    ] {
        assert!(matches!(
            trade_client(transport)
                .prepare(
                    pool_address(),
                    trade,
                    TradeParticipant {
                        account: participant,
                        membership: Some(membership.clone()),
                    },
                )
                .await,
            Err(ClientError::TradeMembershipUnexpected)
        ));
    }
}

#[tokio::test]
async fn membership_path_must_match_the_current_root() {
    let participant = AccountId::new([60; 32]);
    let (mut transport, membership) = allowlisted_trade_fixture(participant);
    let (mut state, mut pool) = trade_state();
    state.buy_policy = crate::curve_buy_policy(sale(), Some([19; 32]));
    pool.buy_policy = state.buy_policy.clone();
    save_trade_state(&mut transport, &state, &pool);
    assert!(matches!(
        trade_client(&transport)
            .prepare(
                pool_address(),
                Trade::BuyExactOutput { tokens: 400 },
                TradeParticipant {
                    account: participant,
                    membership: Some(membership)
                }
            )
            .await,
        Err(ClientError::TradeMembershipInvalid)
    ));
}

#[tokio::test]
async fn valid_membership_does_not_give_the_wallet_trader_authority() {
    let approved = public_account_id(&PublicAccountSecret::new([2; 32]));
    let (mut transport, membership) = allowlisted_trade_fixture(approved);
    transport.deploy(CURVE_PROGRAM_ID, ENGINE_IMAGE_ID);
    let home = tempfile::tempdir().unwrap();
    let (wallet, other_trader) = write_wallet(home.path(), transport.clone(), WriteTransport::new);
    assert_ne!(approved, other_trader);

    let prepared = trade_client(wallet.client())
        .prepare(
            pool_address(),
            Trade::BuyExactOutput { tokens: 400 },
            TradeParticipant {
                account: approved,
                membership: Some(membership),
            },
        )
        .await
        .unwrap();
    let result = prepared.submit(&wallet).await;
    assert!(
        matches!(result, Err(ClientError::PublicWritePreparation(_))),
        "{result:?}"
    );
    assert_eq!(transport.sent_count(), 0);
}

#[tokio::test]
async fn a_wallet_cannot_use_the_proof_with_another_public_account_it_controls() {
    let approved = public_account_id(&PublicAccountSecret::new([1; 32]));
    let (transport, membership) = allowlisted_trade_fixture(approved);
    let home = tempfile::tempdir().unwrap();
    let (mut wallet, _) = write_wallet(home.path(), transport.clone(), WriteTransport::new);
    let (other, _) = wallet.create_new_account_public(None);
    assert_ne!(other, approved);
    assert!(matches!(
        trade_client(wallet.client())
            .prepare(
                pool_address(),
                Trade::BuyExactOutput { tokens: 400 },
                TradeParticipant {
                    account: other,
                    membership: Some(membership)
                }
            )
            .await,
        Err(ClientError::TradeMembershipTraderMismatch)
    ));
    assert_eq!(transport.sent_count(), 0);
}

#[tokio::test]
async fn the_same_membership_can_be_used_for_a_later_exact_input_buy() {
    let approved = public_account_id(&PublicAccountSecret::new([1; 32]));
    let (mut transport, membership) = allowlisted_trade_fixture(approved);
    transport.deploy(CURVE_PROGRAM_ID, ENGINE_IMAGE_ID);
    let hashes = [HashType([45; 32]), HashType([46; 32])];
    for hash in hashes {
        transport.acknowledge(hash, Some(TransactionReceipt::EXEMPT));
    }
    let home = tempfile::tempdir().unwrap();
    let (wallet, participant) = write_wallet(home.path(), transport.clone(), WriteTransport::new);
    for (trade, hash) in [
        (Trade::BuyExactOutput { tokens: 400 }, hashes[0]),
        (Trade::BuyExactInput { collateral: 270 }, hashes[1]),
    ] {
        let prepared = trade_client(wallet.client())
            .prepare(
                pool_address(),
                trade,
                TradeParticipant {
                    account: participant,
                    membership: Some(membership.clone()),
                },
            )
            .await
            .unwrap();
        assert_eq!(prepared.submit(&wallet).await.unwrap(), hash);
    }
    assert_eq!(transport.sent_count(), 2);
    let (first, _) = transport.get_transaction(hashes[0]).await.unwrap().unwrap();
    let (second, _) = transport.get_transaction(hashes[1]).await.unwrap().unwrap();
    assert_ne!(first.hash(), second.hash());
    let (_, bytes) = second.public_call().unwrap();
    let curve_core::Message::Execute { instruction, .. } = borsh::from_slice(bytes).unwrap() else {
        panic!("expected a signed curve trade");
    };
    assert!(matches!(
        *instruction,
        curve_core::Message::SwapExactInput {
            amount_in: 270,
            min_amount_out: 396,
            membership: Some(path),
            ..
        } if path == membership.path
    ));
}
