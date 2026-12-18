use launchpad_client::LbpSale;
use launchpad_client::{
    AllowlistPolicy, BuyPolicy, FactorySale, MembershipPath, SaleSelection,
    allowlist::{AllowlistBundle, AllowlistMember},
    curve_buy_policy,
};
use lee::AccountId;

fn sale() -> FactorySale {
    FactorySale {
        namespace: AccountId::new([1; 32]),
        factory_program_id: AccountId::new([2; 32]),
        curve_program_id: AccountId::new([3; 32]),
        launch_salt: [4; 32],
        token_definition: AccountId::new([16; 32]),
        collateral_definition: AccountId::new([5; 32]),
    }
}

#[test]
fn generated_bundle_proves_only_the_approved_trading_accounts() {
    let sale = sale();
    let approved = [AccountId::new([6; 32]), AccountId::new([7; 32])];
    let unapproved = AccountId::new([8; 32]);
    let bundle = AllowlistBundle::build(
        SaleSelection::BondingCurve(sale),
        &approved.map(|address| address.to_string()),
    )
    .unwrap();
    let policy = BuyPolicy::Allowlist(bundle.policy.clone());

    assert_eq!(policy, curve_buy_policy(sale, Some(bundle.policy.root)));
    assert_eq!(bundle.members.len(), approved.len());
    for address in approved {
        let member = bundle
            .members
            .iter()
            .find(|entry| entry.address == address)
            .unwrap();
        assert!(policy.admit(address.value(), Some(&member.path)).is_ok());
        assert!(
            policy
                .admit(unapproved.value(), Some(&member.path))
                .is_err()
        );
    }
}

#[test]
fn rebuilding_the_same_roster_uses_fresh_salts_and_positions() {
    let sale = SaleSelection::BondingCurve(sale());
    let roster: Vec<_> = (1..=32)
        .map(|id| AccountId::new([id; 32]).to_string())
        .collect();
    let first = AllowlistBundle::build(sale, &roster).unwrap();
    let second = AllowlistBundle::build(sale, &roster).unwrap();

    let salts: std::collections::HashSet<_> = first
        .members
        .iter()
        .chain(&second.members)
        .map(|member| member.path.salt)
        .collect();
    assert_eq!(salts.len(), 2 * roster.len(), "a salt was reused");

    let positions_by_address = |mut bundle: AllowlistBundle| {
        bundle
            .members
            .sort_unstable_by_key(|member| *member.address.value());
        bundle
            .members
            .into_iter()
            .map(|member| member.path.index)
            .collect::<Vec<_>>()
    };
    let first = positions_by_address(first);
    let second = positions_by_address(second);
    assert_ne!(first, second, "both builds assigned the same positions");
    assert!(
        !first.is_sorted() || !second.is_sorted(),
        "both builds assigned positions in roster order"
    );
}

fn lbp_sale() -> LbpSale {
    let sale = sale();
    LbpSale {
        namespace: sale.namespace,
        factory_program_id: sale.factory_program_id,
        namespace_program_id: AccountId::new([9; 32]),
        lbp_program_id: sale.curve_program_id,
        launch_salt: sale.launch_salt,
        token_definition: sale.token_definition,
        collateral_definition: sale.collateral_definition,
    }
}

#[test]
fn bundle_policy_is_only_available_for_its_bound_sale_and_version() {
    let sale = lbp_sale();
    let fixed_price = SaleSelection::FixedPrice(sale);
    let mut bundle =
        AllowlistBundle::build(fixed_price, &[AccountId::new([6; 32]).to_string()]).unwrap();
    assert_eq!(
        bundle.policy_for(fixed_price).unwrap(),
        BuyPolicy::Allowlist(bundle.policy.clone())
    );

    for wrong_sale in [
        SaleSelection::Weighted(sale),
        SaleSelection::FixedPrice(LbpSale {
            namespace: AccountId::new([10; 32]),
            ..sale
        }),
        SaleSelection::FixedPrice(LbpSale {
            launch_salt: [10; 32],
            ..sale
        }),
    ] {
        assert!(bundle.policy_for(wrong_sale).is_err());
    }

    let pool = bundle.policy.sale_policy_id;
    bundle.policy.sale_policy_id = [11; 32];
    assert!(bundle.policy_for(fixed_price).is_err());
    bundle.policy.sale_policy_id = pool;
    bundle.policy.version += 1;
    assert!(bundle.policy_for(fixed_price).is_err());
}

#[test]
fn one_json_bundle_preserves_the_policy_and_each_members_proof() {
    let sale = SaleSelection::Weighted(lbp_sale());
    let address = AccountId::new([6; 32]);
    let bundle = AllowlistBundle::build(sale, &[address.to_string()]).unwrap();
    let json = serde_json::to_value(&bundle).unwrap();
    assert_eq!(json["sale"]["engine"], "weighted");
    assert_eq!(json["members"][0]["address"], address.to_string());
    let restored: AllowlistBundle = serde_json::from_value(json.clone()).unwrap();
    assert_eq!(
        restored.policy_for(sale).unwrap(),
        BuyPolicy::Allowlist(bundle.policy)
    );
    assert_eq!(restored.members[0].path, bundle.members[0].path);

    let mut malformed = json;
    malformed["members"][0]["path"]["siblings"]
        .as_array_mut()
        .unwrap()
        .pop();
    assert!(serde_json::from_value::<AllowlistBundle>(malformed).is_err());
}

#[test]
fn bundle_json_rejects_account_ids_longer_than_the_public_format() {
    let sale = SaleSelection::BondingCurve(sale());
    let address = AccountId::new([6; 32]).to_string();
    let bundle = AllowlistBundle::build(sale, &[address]).unwrap();
    let json = serde_json::to_value(bundle).unwrap();
    let long_address = AccountId::default().to_string().repeat(8);

    let mut invalid_member = json.clone();
    invalid_member["members"][0]["address"] = serde_json::json!(long_address);
    assert!(serde_json::from_value::<AllowlistBundle>(invalid_member).is_err());

    let mut invalid_sale = json;
    invalid_sale["sale"]["namespace"] = serde_json::json!(long_address);
    assert!(serde_json::from_value::<AllowlistBundle>(invalid_sale).is_err());
}

#[test]
fn creation_rejects_bundles_that_no_longer_prove_the_full_roster() {
    let sale = SaleSelection::BondingCurve(sale());
    let addresses = [AccountId::new([6; 32]), AccountId::new([7; 32])];
    let mut bundle =
        AllowlistBundle::build(sale, &addresses.map(|address| address.to_string())).unwrap();
    let omitted = bundle.members.pop().unwrap();
    let remaining = &bundle.members[0];
    assert!(
        BuyPolicy::Allowlist(bundle.policy.clone())
            .admit(remaining.address.value(), Some(&remaining.path))
            .is_ok()
    );
    assert!(
        bundle.policy_for(sale).is_err(),
        "a valid remaining path is not proof of a complete roster"
    );
    bundle.members.push(omitted);

    bundle.members[0].path.siblings[0][0] ^= 1;
    assert!(bundle.policy_for(sale).is_err());
    bundle.members[0].path.siblings[0][0] ^= 1;
    bundle.members[0].path.salt[0] ^= 1;
    assert!(bundle.policy_for(sale).is_err());
    bundle.members[0].path.salt[0] ^= 1;

    let position = bundle.members[0].path.index;
    bundle.members[0].path.index = eligibility_policy::CAPACITY;
    assert!(bundle.policy_for(sale).is_err());
    bundle.members[0].path.index = bundle.members[1].path.index;
    assert!(bundle.policy_for(sale).is_err());
    bundle.members[0].path.index = position;
    bundle.members[0].address = addresses[1];
    assert!(bundle.policy_for(sale).is_err());
    bundle.members[0].address = addresses[0];
    bundle.policy.root[0] ^= 1;
    assert!(bundle.policy_for(sale).is_err());
}

#[test]
fn bundle_validation_matches_the_independent_merkle_vector() {
    // Generated with Python hashlib using the version 1 encoding and synthetic inputs.
    let vector: serde_json::Value =
        serde_json::from_str(include_str!("fixtures/allowlist-vector.json")).unwrap();
    let bytes = |field: &str| hex::decode(vector[field].as_str().unwrap()).unwrap();
    let sale = SaleSelection::BondingCurve(FactorySale {
        token_definition: AccountId::new(bytes("tokenDefinitionHex").try_into().unwrap()),
        ..sale()
    });
    let policy: AllowlistPolicy = borsh::from_slice(&bytes("policyHex")).unwrap();
    let bundle = AllowlistBundle {
        sale,
        policy: policy.clone(),
        members: vec![AllowlistMember {
            address: AccountId::new([6; 32]),
            path: borsh::from_slice::<MembershipPath>(&bytes("proofHex")).unwrap(),
        }],
    };

    assert_eq!(
        bundle.policy_for(sale).unwrap(),
        BuyPolicy::Allowlist(policy)
    );
}

#[test]
fn enrollment_accepts_a_roster_at_full_capacity() {
    let sale = SaleSelection::BondingCurve(sale());
    let roster: Vec<_> = (0..eligibility_policy::CAPACITY)
        .map(|index| {
            let mut account = [0; 32];
            account[0..4].copy_from_slice(&index.to_le_bytes());
            AccountId::new(account).to_string()
        })
        .collect();
    let bundle = AllowlistBundle::build(sale, &roster).unwrap();

    assert_eq!(bundle.members.len(), roster.len());
    assert_eq!(
        bundle.policy_for(sale).unwrap(),
        BuyPolicy::Allowlist(bundle.policy)
    );
}

#[test]
fn enrollment_rejects_an_address_longer_than_an_account_id() {
    let sale = SaleSelection::BondingCurve(sale());
    let long_address = AccountId::default().to_string().repeat(8);
    for address in [long_address.clone(), format!("Public/{long_address}")] {
        assert!(matches!(
            AllowlistBundle::build(sale, &[address]),
            Err(launchpad_client::allowlist::AllowlistError::InvalidAddress { entry: 1 })
        ));
    }
}

#[test]
fn enrollment_rejects_rosters_that_are_not_nonempty_sets_of_public_addresses() {
    let sale = SaleSelection::BondingCurve(sale());
    let address = AccountId::new([6; 32]).to_string();
    let cases = [
        ("empty", vec![]),
        ("malformed", vec!["not a trading address".into()]),
        ("private", vec![format!("Private/{address}")]),
        (
            "duplicate",
            vec![address.clone(), format!("Public/{address}")],
        ),
        (
            "oversized",
            vec![address; eligibility_policy::CAPACITY as usize + 1],
        ),
    ];

    for (case, roster) in cases {
        assert!(
            AllowlistBundle::build(sale, &roster).is_err(),
            "{case} roster was accepted"
        );
    }
}
