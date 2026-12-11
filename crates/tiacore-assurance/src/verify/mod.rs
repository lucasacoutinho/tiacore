//! Verification passes a private `TIA_CACHE_DIR` and snapshot location to each
//! phase. Runner commands use that directory as their cache and may restore a
//! baseline into the selective cache. Engine snapshot writers can use
//! `TIA_VERIFICATION_DIRECTORY` as usual.

pub mod compare;
mod issues;
pub mod protocol_compare;
pub mod protocol_selection;
pub mod receipt;
pub mod runner;
pub mod selection;
mod selection_report;
pub mod snapshot_read;
pub mod verifier;

pub use runner::{verify, verify_with, VerificationCommand};
pub use tiacore_wire::verification::{TiaVerificationOptions, TiaVerificationReceipt};
pub use verifier::TiaVerifier;

pub type TiaVerificationReceiptV2 = TiaVerificationReceipt;
