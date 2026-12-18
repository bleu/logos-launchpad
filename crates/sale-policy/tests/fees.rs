use sale_policy::{CollateralSplit, CreatorFeeRate, FeeError, FeeRate, TradeCollateralSplit};

#[test]
fn exact_output_caps_the_creator_fee_before_finding_the_smallest_payment() {
    let rate = CreatorFeeRate::new(500).unwrap();
    let capped = rate.gross_up(1, 9800).unwrap();
    assert_eq!(
        (capped.gross, capped.protocol_fee, capped.creator_fee),
        (10_000, 9800, 199)
    );
    assert_eq!(rate.gross_up(100, 0).unwrap().gross, 106);
}

#[test]
fn trade_fees_round_independently_and_preserve_collateral() {
    for creator_bps in [0, 1, 17, 100, 9_998, 9_999] {
        let rate = CreatorFeeRate::new(creator_bps).unwrap();
        for namespace_bps in [0, 1, 37, 100, 9_998, 9_999, 10_000, u16::MAX] {
            for gross in [0, 1, 2, 3, 97, 100, 10_001, 1_000_000] {
                let result = rate.split(gross, namespace_bps);
                if namespace_bps >= 10_000 {
                    assert_eq!(result, Err(FeeError::RateAboveDenominator));
                    continue;
                }
                let protocol_fee = (gross * u128::from(namespace_bps)).div_ceil(10_000);
                let creator_fee =
                    (gross * u128::from(creator_bps.min(9_999 - namespace_bps))).div_ceil(10_000);
                let total = protocol_fee + creator_fee;
                if total >= gross {
                    assert_eq!(result, Err(FeeError::InputConsumedByFees));
                } else {
                    assert_eq!(
                        result,
                        Ok(TradeCollateralSplit {
                            gross,
                            net: gross - total,
                            protocol_fee,
                            creator_fee,
                        })
                    );
                }
            }
        }
    }
}

#[test]
fn stored_creator_rates_are_valid_without_a_live_namespace_rate() {
    for bps in 0..10_000 {
        assert!(CreatorFeeRate::new(bps).is_ok());
    }
    for bps in 10_000..=u16::MAX {
        assert_eq!(
            CreatorFeeRate::new(bps),
            Err(FeeError::RateAboveDenominator)
        );
    }
    let rate = CreatorFeeRate::new(200).unwrap();
    assert!(rate.split(10_000, 100).is_ok());
    let capped = rate.split(10_000, 9_800).unwrap();
    assert_eq!(
        (capped.protocol_fee, capped.creator_fee, capped.net),
        (9800, 199, 1)
    );
    assert_eq!(rate.split(10_000, 0).unwrap().creator_fee, 200);
}

#[test]
fn zero_creator_fee_preserves_namespace_amounts() {
    let rate = CreatorFeeRate::new(0).unwrap();
    for bps in 0..10_000 {
        for gross in [2, 101, 10_001, u128::MAX] {
            let prior = FeeRate::new(bps).unwrap().split(gross).unwrap();
            let result = rate.split(gross, bps);
            if prior.net == 0 {
                assert_eq!(result, Err(FeeError::InputConsumedByFees));
            } else {
                let split = result.unwrap();
                assert_eq!(split.gross, prior.gross);
                assert_eq!(split.net, prior.net);
                assert_eq!(split.protocol_fee, prior.fee);
                assert_eq!(split.creator_fee, 0);
            }
        }
    }
}

#[test]
fn creator_fees_support_full_width_collateral() {
    let split = CreatorFeeRate::new(333)
        .unwrap()
        .split(u128::MAX, 777)
        .unwrap();
    assert_eq!(
        split.protocol_fee,
        FeeRate::new(777).unwrap().split(u128::MAX).unwrap().fee
    );
    assert_eq!(
        split.creator_fee,
        FeeRate::new(333).unwrap().split(u128::MAX).unwrap().fee
    );
    assert_eq!(
        split.net + split.protocol_fee + split.creator_fee,
        u128::MAX
    );
}

#[test]
fn splits_use_ceiling_fees_and_preserve_collateral() {
    for bps in 0..=10_000 {
        let rate = FeeRate::new(bps).unwrap();
        for gross in [0, 1, 2, 9, 100, 10_001] {
            let split = rate.split(gross).unwrap();
            let fee = (gross * u128::from(bps)).div_ceil(10_000);
            assert_eq!(
                split,
                CollateralSplit {
                    gross,
                    net: gross - fee,
                    fee
                }
            );
        }
    }
}

#[test]
fn gross_up_is_the_smallest_payment_that_covers_net_collateral() {
    for bps in 0..10_000 {
        let rate = FeeRate::new(bps).unwrap();
        for net in [0, 1, 2, 9, 100, 10_001] {
            let split = rate.gross_up(net).unwrap();
            assert!(split.net >= net);
            assert_eq!(split.gross, split.net + split.fee);
            if split.gross > 0 {
                assert!(rate.split(split.gross - 1).unwrap().net < net);
            }
        }
    }
}

#[test]
fn full_width_collateral_does_not_need_a_full_width_product() {
    assert_eq!(
        FeeRate::new(0).unwrap().gross_up(u128::MAX),
        Ok(CollateralSplit {
            gross: u128::MAX,
            net: u128::MAX,
            fee: 0
        })
    );
    assert_eq!(
        FeeRate::new(10_000).unwrap().split(u128::MAX),
        Ok(CollateralSplit {
            gross: u128::MAX,
            net: 0,
            fee: u128::MAX
        })
    );
    let split = FeeRate::new(1).unwrap().split(u128::MAX).unwrap();
    assert_eq!(split.fee, u128::MAX.div_ceil(10_000));
    assert_eq!(split.net + split.fee, u128::MAX);
    assert_eq!(
        FeeRate::new(1).unwrap().gross_up(u128::MAX),
        Err(FeeError::Arithmetic)
    );
}

#[test]
fn invalid_rates_and_fee_consumed_inputs_remain_distinct() {
    assert_eq!(FeeRate::new(10_001), Err(FeeError::RateAboveDenominator));
    let rate = FeeRate::new(10_000).unwrap();
    assert_eq!(rate.gross_up(0), Err(FeeError::InputConsumedByFees));
    assert_eq!(rate.gross_up(1), Err(FeeError::InputConsumedByFees));
    assert_eq!(
        rate.split(1),
        Ok(CollateralSplit {
            gross: 1,
            net: 0,
            fee: 1
        })
    );
}
