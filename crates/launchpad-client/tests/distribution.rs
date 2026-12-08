use curve_core::token_custody::{
    ATA_PROGRAM_ACCOUNT_ID, ata_actor, holding_address, holding_seed, token_actor,
};
use launchpad_client::distribution::*;
use lee_core::account::AccountId;
fn id(n: u8) -> AccountId {
    AccountId::new([n; 32])
}
#[test]
fn destination_admission_covers_holdings_and_never_grants_signatures() {
    let call = initialize(id(9), id(7), id(40), [3; 32], GraduationIntentKind::Curve);
    let custody = call.destination.account_id;
    let config = Configuration {
        version: VERSION,
        launch_rules: vec![
            Rule {
                destination: id(80),
                bps: 5000,
            },
            Rule {
                destination: id(81),
                bps: 5000,
            },
        ],
        collateral_rules: vec![Rule {
            destination: id(80),
            bps: 10000,
        }],
    };
    let call = admit_destinations(call, &config, custody, [id(30), id(31)]).unwrap();
    assert!(call.signer_grants().is_empty());
    assert!(call.actors.contains(&ata_actor(ATA_PROGRAM_ACCOUNT_ID)));
    assert!(call.actors.contains(&ata_actor(custody)));
    assert!(!call.actors.contains(&ata_actor(id(80))));
    for (owner, asset) in [
        (id(80), id(30)),
        (id(81), id(30)),
        (id(80), id(31)),
        (custody, id(30)),
        (custody, id(31)),
    ] {
        assert!(
            call.actors
                .contains(&token_actor(holding_address(owner, asset)))
        );
        assert!(
            call.pda_accounts
                .contains(&(ATA_PROGRAM_ACCOUNT_ID, holding_seed(owner, asset)))
        );
    }
    assert_eq!(
        Configuration::decode(&encode_configuration(&config).unwrap()).unwrap(),
        config
    );
    let plan = config.plan([101, 11]).unwrap();
    assert_eq!(
        plan.iter().map(|p| p.amount).collect::<Vec<_>>(),
        [50, 51, 11]
    );
}
#[test]
fn initialization_wire_matches_the_factory_contract() {
    let call = initialize(
        id(9),
        id(7),
        id(40),
        [3; 32],
        GraduationIntentKind::Weighted,
    );
    assert_eq!(
        call.message_bytes().unwrap(),
        borsh::to_vec(&factory_core::AdapterMessage::Initialize {
            factory_program_id: id(7),
            namespace: id(40),
            launch_salt: [3; 32],
            accepted_intent: GraduationIntentKind::Weighted
        })
        .unwrap()
    );
    assert_eq!(
        call.pda_accounts,
        vec![(
            id(9),
            factory_core::compute_graduation_seed(factory_core::compute_factory_pda(
                id(40),
                id(7),
                [3; 32]
            ))
        )]
    );
}

#[test]
fn sale_hook_rejects_custody_in_either_asset_before_creation() {
    let custody = initialize(id(9), id(7), id(40), [3; 32], GraduationIntentKind::Curve)
        .destination
        .account_id;
    for side in 0..2 {
        let mut configuration = Configuration {
            version: VERSION,
            launch_rules: vec![Rule {
                destination: id(80),
                bps: 10000,
            }],
            collateral_rules: vec![Rule {
                destination: id(81),
                bps: 10000,
            }],
        };
        if side == 0 {
            configuration.launch_rules[0].destination = custody;
        } else {
            configuration.collateral_rules[0].destination = custody;
        }
        // The generic encoder alone cannot enforce a sale-specific restriction.
        assert!(encode_configuration(&configuration).is_ok());
        assert!(matches!(
            hook(&configuration, id(9), id(7), id(40), [3; 32]),
            Err(launchpad_client::ClientError::Distribution(
                DistributionError::InvalidConfiguration
            ))
        ));
    }
}

#[test]
fn sale_hook_preserves_external_recipients_and_validates_percentages() {
    let mut configuration = Configuration {
        version: VERSION,
        launch_rules: vec![Rule {
            destination: id(80),
            bps: 10000,
        }],
        collateral_rules: vec![Rule {
            destination: id(81),
            bps: 10000,
        }],
    };
    let saved = hook(&configuration, id(9), id(7), id(40), [3; 32]).unwrap();
    assert_eq!(saved.program_id, id(9));
    assert_eq!(
        Configuration::decode(&saved.configuration).unwrap(),
        configuration
    );
    configuration.launch_rules[0].bps = 9999;
    assert!(hook(&configuration, id(9), id(7), id(40), [3; 32]).is_err());
}
