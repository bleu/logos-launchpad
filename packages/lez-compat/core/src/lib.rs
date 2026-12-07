//! Temporary actor support. See the package README for sources and replacement rules.

pub mod authority;
pub mod clock;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Error {
    InvalidMessage,
    OutsideTimeBounds,
    InvalidState,
    Unauthorized,
    AlreadyInitialized,
    WrongAccount,
    Overflow,
    Renounced,
}
