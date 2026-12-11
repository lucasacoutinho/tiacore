//! Adapter scenarios run commands that check the fixture and emit one JSON
//! object on stdout with `graph` and `plan`. Stderr is available for diagnostics.
//! `TIA_CERTIFICATION_SCENARIO_PATH` points at the trusted planner input for
//! the scenario, and `TIA_CERTIFICATION_FIXTURE` names the command's fixture.

pub mod executable;
pub mod execute;
pub mod parse;
pub mod receipt;
pub mod spec;

pub use executable::execute_adapter_certification;
pub use parse::{certify_adapter_receipt, parse_adapter_certification_receipt};
pub use tiacore_wire::conformance::{
    TiaAdapterCertification, TiaAdapterCertificationReceipt, TiaExecutableCertificationOptions,
    TiaExecutableScenario,
};

pub type TiaAdapterCertificationV1 = TiaAdapterCertificationReceipt;
