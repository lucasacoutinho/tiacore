use tiacore_wire::{
    verification::{TiaVerificationOptions, TiaVerificationReceipt},
    TiaError,
};

use super::runner::{validate, verify, verify_with, VerificationCommand};

pub struct TiaVerifier {
    options: TiaVerificationOptions,
}

impl TiaVerifier {
    pub fn new(options: TiaVerificationOptions) -> Result<Self, TiaError> {
        validate(&options)?;
        Ok(Self { options })
    }

    pub fn run(&self) -> Result<TiaVerificationReceipt, TiaError> {
        verify(&self.options)
    }

    pub fn run_with(
        &self,
        execute: impl FnMut(&VerificationCommand<'_>) -> Result<i32, TiaError>,
    ) -> Result<TiaVerificationReceipt, TiaError> {
        verify_with(&self.options, execute)
    }
}
