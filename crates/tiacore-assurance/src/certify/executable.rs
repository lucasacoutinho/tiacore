use tiacore_wire::{
    conformance::{TiaAdapterCertificationReceipt, TiaExecutableCertificationOptions},
    TiaError,
};

use super::execute::run_certification;

pub fn execute_adapter_certification(
    options: &TiaExecutableCertificationOptions,
) -> Result<TiaAdapterCertificationReceipt, TiaError> {
    Ok(run_certification(options)?.receipt)
}
