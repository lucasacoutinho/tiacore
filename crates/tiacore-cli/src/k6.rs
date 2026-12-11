use std::collections::HashSet;

use tiacore_adapters::k6::{self, Options};
use tiacore_wire::TiaError;

use crate::{dispatch::Invocation, io::invalid, runner, CliIo};

pub(crate) fn run(args: &Invocation, io: &mut CliIo<'_>) -> Result<i32, TiaError> {
    let common = runner::options(args, io, Some("run"))?;
    let max_concurrency = runner::max_concurrency(args)?;
    let roots = runner::roots(args, common, "profile-root", Options::default().profiles)?;
    let mut options: Vec<_> = roots
        .into_iter()
        .map(|(profiles, common)| Options {
            common,
            profiles,
            allowed_profiles: None,
            max_concurrency,
        })
        .collect();
    if args.get("allowed-profile").is_some() {
        restrict_profiles(&mut options, args.all("allowed-profile"))?;
    }
    runner::execute(args, io, "k6 profiles", &options, k6::plan, |options| {
        let result = k6::run(options)?;
        Ok((result.plan, result.status))
    })
}

fn restrict_profiles(options: &mut [Options], allowed: &[String]) -> Result<(), TiaError> {
    if let [single] = options {
        single.allowed_profiles = Some(allowed.to_vec());
        return Ok(());
    }
    // Resolve the allowlist across all directories before starting any profile.
    let mut found = HashSet::new();
    for option in options {
        let mut names = Vec::new();
        for suite in k6::discover(option)? {
            if !allowed.contains(&suite.profile) {
                continue;
            }
            if !found.insert(suite.profile.clone()) {
                return Err(invalid(format!("duplicate k6 profile: {}", suite.profile)));
            }
            names.push(suite.profile);
        }
        option.allowed_profiles = Some(names);
    }
    if let Some(name) = allowed.iter().find(|name| !found.contains(*name)) {
        return Err(invalid(format!("unknown k6 profile: {name}")));
    }
    Ok(())
}
