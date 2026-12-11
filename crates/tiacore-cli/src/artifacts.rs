use std::path::PathBuf;

use tiacore_artifacts::{
    publish::{publish_graph, TiaArtifactPublisherOptions, TiaFilesystemArtifactSinkOptions},
    trust::TiaArtifactSigningOptions,
};
use tiacore_core::retention::{Retention, RetentionOptions};
use tiacore_store::FileGraphStore;
use tiacore_wire::{artifacts::TiaArtifactId, TiaError};

use crate::{
    dispatch::{js_number, Action, Invocation},
    io::invalid,
    CliIo,
};

pub(crate) fn run(args: &Invocation, io: &mut CliIo<'_>) -> Result<(), TiaError> {
    let key_env = args
        .get("signing-key-env")
        .unwrap_or("TIA_ARTIFACT_PRIVATE_KEY");
    let secret = io
        .env(key_env)
        .filter(|value| !value.trim().is_empty())
        .ok_or_else(|| {
            invalid(format!(
                "TIA artifact signing key is missing from {key_env}"
            ))
        })?;
    let expiry = js_number(args.get("trust-expires-in").unwrap_or("604800"))
        .filter(|expiry| expiry.fract() == 0.0 && (1.0..=31_536_000.0).contains(expiry))
        .ok_or_else(|| {
            invalid("TIA artifact signing expiry must be between 1 second and 1 year")
        })?;
    let retention = if args.enabled("prune", true) {
        Retention::Options(RetentionOptions {
            keep: args.number("keep"),
            max_age_days: args.number("max-age-days"),
        })
    } else {
        Retention::Disabled
    };
    let options = TiaArtifactPublisherOptions {
        artifact_id: TiaArtifactId::Str(args.get("artifact-id").unwrap().into()),
        cache_dir: args.get("cache-dir").map(PathBuf::from),
        filesystem: TiaFilesystemArtifactSinkOptions {
            base_url: args.get("base-url").map(str::to_owned),
            directory: args.get("output-dir").map(PathBuf::from),
            retention,
        },
        group: args
            .get("group")
            .map(|value| TiaArtifactId::Str(value.into())),
        parents: args
            .all("parent")
            .iter()
            .cloned()
            .map(TiaArtifactId::Str)
            .collect(),
        producer: args.get("producer").map(str::to_owned),
        require_coverage: args.enabled("require-coverage", false),
        root: Some(io.path(args.get("root").unwrap_or("."))),
        run_id: args.get("run-id").unwrap().into(),
        runner: args.get("runner").map(str::to_owned),
        sink: None,
        signing: TiaArtifactSigningOptions {
            expires_in_seconds: Some(expiry as i64),
            key_id: args.get("signing-key-id").unwrap().into(),
            private_key: secret.into(),
        },
    };
    let receipt = publish_graph(
        &options,
        args.action() == Action::Promote,
        &FileGraphStore::new(),
    )?;
    io.emit_json(&receipt, args.get("receipt"))
}
