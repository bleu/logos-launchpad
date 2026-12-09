use sale_policy::{
    EarlyCloseControl, EarlyCloseError, EarlyClosePolicy, PauseError, PausePolicy, TradeControl,
};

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
fn disabled_controls_never_stop_trades_or_change_policy() {
    let mut control = TradeControl::new(PausePolicy::Disabled);
    for paused in [false, true, false] {
        assert_eq!(control.set_paused(paused), Err(PauseError::Disabled));
        assert_eq!(control.policy(), PausePolicy::Disabled);
        assert!(!control.is_paused());
    }
}

#[test]
fn repeated_controls_report_only_real_changes_and_keep_policy() {
    let mut control = TradeControl::new(PausePolicy::AuthorityControlled);
    for (paused, changed) in [
        (false, false),
        (true, true),
        (true, false),
        (false, true),
        (false, false),
    ] {
        assert_eq!(control.set_paused(paused), Ok(changed));
        assert_eq!(control.is_paused(), paused);
        assert_eq!(control.policy(), PausePolicy::AuthorityControlled);
    }
}
