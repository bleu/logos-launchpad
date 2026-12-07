// Copyright (c) 2026 mmlado. Modified by Launchpad to keep only slot errors.

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum AuthorityError {
    /// The slot holds nobody yet.
    NotInstalled,
    /// The slot already holds someone.
    AlreadyInstalled,
    /// No nominee is pending.
    NoNomination,
    /// The caller is not the pending nominee.
    NotNominee,
    /// A nominee reached through a program did not prove itself with the seed that derives it.
    SeedProofFailed,
    /// The slot was renounced, for good.
    Renounced,
    /// The caller is not the holder.
    NotHolder,
    /// The caller is the holder's account but reached its actor through the wrong program.
    ViaNotAllowed,
}
