include!("../../../verify/fixtures/launchpad_transport.rs");

mod tests {
    use super::*;
    use lee::public_transaction::{Message, WitnessSet};

    async fn submit(
        transport: &mut FixtureTransport,
        actor: Actor,
        hash: HashType,
        receipt: Option<TransactionReceipt>,
    ) {
        let tx = LeeTransaction::Public(lee::PublicTransaction::new(
            Message::try_new(actor, [], BTreeMap::new(), ()).unwrap(),
            WitnessSet::from_raw_parts(Vec::new()),
        ));
        transport.acknowledge(hash, receipt);
        assert_eq!(transport.send_transaction(tx).await.unwrap(), hash);
    }

    #[tokio::test]
    async fn receipt_updates_only_its_states_for_all_clones_once() {
        let mut transport = FixtureTransport::default();
        let id = AccountId::new([10; 32]);
        let first = Actor::new(id, AccountId::new([20; 32]));
        let second = Actor::new(id, AccountId::new([30; 32]));
        transport.accounts.insert(id, Account::funded(10));
        transport.save(first, vec![1]);
        let reader = transport.clone();
        let first_hash = HashType([1; 32]);
        let second_hash = HashType([2; 32]);
        transport.save_after_receipt(first_hash, first, vec![2]);
        transport.save_after_receipt(first_hash, second, vec![3]);
        transport.save_after_receipt(second_hash, first, vec![4]);
        submit(
            &mut transport,
            first,
            first_hash,
            Some(TransactionReceipt::EXEMPT),
        )
        .await;
        submit(
            &mut transport,
            first,
            second_hash,
            Some(TransactionReceipt::EXEMPT),
        )
        .await;

        let account = reader.get_account_view(first).await.unwrap().unwrap();
        assert_eq!(
            account.data.actor_state(first.program_account_id).as_ref(),
            &[1]
        );
        assert!(
            account
                .data
                .actor_state(second.program_account_id)
                .is_empty()
        );

        reader.get_transaction_receipt(first_hash).await.unwrap();
        let account = transport.get_account(id).await.unwrap().unwrap();
        assert_eq!(
            account.data.actor_state(first.program_account_id).as_ref(),
            &[2]
        );
        assert_eq!(
            account.data.actor_state(second.program_account_id).as_ref(),
            &[3]
        );
        assert_eq!(account.data.native_balance().unwrap(), 10);

        transport
            .get_transaction_receipt(second_hash)
            .await
            .unwrap();
        reader.get_transaction_receipt(first_hash).await.unwrap();
        let account = reader.get_account_view(first).await.unwrap().unwrap();
        assert_eq!(
            account.data.actor_state(first.program_account_id).as_ref(),
            &[4]
        );
        assert_eq!(
            account.data.actor_state(second.program_account_id).as_ref(),
            &[3]
        );
    }

    #[tokio::test]
    async fn missing_and_reverted_receipts_do_not_publish_state() {
        let mut transport = FixtureTransport::default();
        let actor = Actor::new(AccountId::new([10; 32]), AccountId::new([20; 32]));
        let reverted = TransactionReceipt {
            success: false,
            ..TransactionReceipt::EXEMPT
        };
        for (hash, receipt) in [
            (HashType([1; 32]), None),
            (HashType([2; 32]), Some(reverted)),
        ] {
            transport.save_after_receipt(hash, actor, vec![1]);
            submit(&mut transport, actor, hash, receipt).await;
            assert_eq!(
                transport.get_transaction_receipt(hash).await.unwrap(),
                receipt
            );
            assert!(transport.get_account_view(actor).await.unwrap().is_none());
        }
    }

    #[tokio::test]
    async fn write_wallet_can_pin_the_signer_balance_to_zero() {
        let mut empty = FixtureTransport::default();
        empty.set_signer_balance(0);
        for (transport, expected) in [
            (FixtureTransport::default(), DEFAULT_SIGNER_BALANCE),
            (empty, 0),
        ] {
            let home = tempfile::tempdir().unwrap();
            let (wallet, signer) = write_wallet(home.path(), transport, |transport| transport);
            let account = wallet
                .get_account_view(Actor::native_balance(signer))
                .await
                .unwrap()
                .unwrap();
            assert_eq!(account.data.native_balance().unwrap(), expected);
        }
    }
}
