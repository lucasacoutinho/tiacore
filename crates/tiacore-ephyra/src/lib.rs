//! Coverage-guided properties for the public tiacore Rust APIs.
#![forbid(unsafe_code)]

#[cfg(test)]
mod artifacts;
#[cfg(test)]
mod assurance;
#[cfg(test)]
mod canonical;
#[cfg(test)]
mod cycle;
#[cfg(test)]
mod engine;
#[cfg(test)]
mod evidence;
#[cfg(test)]
mod merge;
#[cfg(test)]
mod path;
#[cfg(test)]
mod scalar;
#[cfg(test)]
mod selection;
#[cfg(test)]
mod store;
#[cfg(test)]
mod window;
#[cfg(test)]
mod wire;

#[cfg(test)]
fn coverage_for(kernel_crate: &str) -> ephyra::Config {
    let mut config = ephyra::Config::default();
    config.coverage.filter = kernel_crate.to_owned();
    config.coverage.guided = cfg!(feature = "coverage");
    config
}
