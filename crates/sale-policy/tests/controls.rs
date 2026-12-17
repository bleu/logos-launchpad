use sale_policy::{EarlyCloseControl, EarlyCloseError, EarlyClosePolicy, TradeControl};

#[test]
fn early_close_defaults_to_disabled_and_opt_in_is_one_way() {
    let mut disabled = EarlyCloseControl::new(EarlyClosePolicy::default());
    assert_eq!(disabled, EarlyCloseControl::Disabled);
    assert_eq!(disabled.exercise(), Err(EarlyCloseError::Disabled));
    assert_eq!(disabled.policy(), EarlyClosePolicy::Disabled);
    assert!(!disabled.is_exercised());

    let mut available = EarlyCloseControl::new(EarlyClosePolicy::CreatorControlled);
    assert_eq!(available, EarlyCloseControl::Available);
    assert_eq!(available.policy(), EarlyClosePolicy::CreatorControlled);
    assert!(!available.is_exercised());
    assert_eq!(available.exercise(), Ok(()));
    assert_eq!(available, EarlyCloseControl::Exercised);
    assert_eq!(available.exercise(), Err(EarlyCloseError::AlreadyExercised));
    assert_eq!(available.policy(), EarlyClosePolicy::CreatorControlled);
    assert!(available.is_exercised());
}

#[test]
fn repeated_controls_report_only_real_changes() {
    let mut control = TradeControl::Running;
    for (paused, changed) in [
        (false, false),
        (true, true),
        (true, false),
        (false, true),
        (false, false),
    ] {
        assert_eq!(control.set_paused(paused), changed);
        assert_eq!(control.is_paused(), paused);
    }
}
