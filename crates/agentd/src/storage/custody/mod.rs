//! Local primary-store custody. This is not enabled by opening a legacy store.
//! The complete opt-in path must mediate admission, source selection and deletion.
//! Keep this private while integrating those paths and the recovery matrix.
mod catalog;
mod command;
