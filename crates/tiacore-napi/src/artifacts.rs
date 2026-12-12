use std::{
    collections::BTreeMap,
    path::PathBuf,
    sync::{Arc, LazyLock},
};

use chrono::DateTime;
use napi::{
    bindgen_prelude::{block_on, Buffer, Promise},
    threadsafe_function::ThreadsafeFunction,
    Env, Result, Status, Unknown,
};
use napi_derive::napi;
use serde::Deserialize;
use serde_json::{json, Value};
use tiacore_artifacts::{
    archive,
    filesystem::{FilesystemArtifactProvider, TiaFilesystemArtifactOptions},
    github_actions::{GitHubActionsArtifactProvider, TiaGitHubActionsOptions},
    gitlab_ci::{GitLabCiArtifactProvider, GitLabTokenHeader, TiaGitLabCiOptions},
    http::{get_bytes, UreqHttpClient},
    http_manifest::{HttpManifestArtifactProvider, TiaHttpManifestOptions},
    portable_graph,
    publish::{self, TiaArtifactPublisherOptions, TiaFilesystemArtifactSinkOptions},
    restore::{
        self, ArtifactProvider, ArtifactProviderContext, RestoreArtifactsInput,
        TiaArtifactCandidate,
    },
    sink::{self, ArtifactSink, ArtifactSinkInput, ArtifactSinkResult},
    trust::{self, TiaArtifactSigningOptions, TiaArtifactTrustPolicy, VerifyArtifactInput},
};
use tiacore_engine::baseline::LiveBaselines;
use tiacore_store::merge;
use tiacore_wire::{
    artifacts::{
        is_artifact_identifier, parse_artifact_attestation, TiaArtifactId, MAX_ARTIFACT_GRAPH_BYTES,
    },
    runtime_graph::{BaselineSource, TiaRuntimeGraph},
    TiaError,
};

use crate::{
    blocking, call_json, core::decode_retention, decode, encode, encode_optional,
    encode_optional_js, invalid, json_to_js, native_error, store::FILE_STORE, JsonCallback,
};

pub(crate) static HTTP_CLIENT: LazyLock<UreqHttpClient> = LazyLock::new(UreqHttpClient::default);

#[napi]
pub fn read_artifact_archive(
    env: &Env,
    archive: Buffer,
    runner: Option<String>,
) -> Result<Option<Unknown<'_>>> {
    archive::read_artifact_archive(&archive, runner.as_deref())
        .map(|artifact| {
            let mut value =
                json!({ "graph": artifact.graph, "graphSha256": artifact.graph_sha256 });
            if let Some(attestation) = artifact.attestation {
                value["attestation"] = json!(attestation);
            }
            json_to_js(env, value)
        })
        .transpose()
}

#[napi]
pub fn read_archive_attestation(archive: Buffer) -> Result<Option<Value>> {
    encode_optional(archive::read_archive_attestation(&archive))
}

#[napi(object)]
pub struct ArchiveEntryInput {
    pub name: String,
    pub data: Buffer,
}

#[napi]
pub fn write_artifact_archive(entries: Vec<ArchiveEntryInput>) -> Result<Buffer> {
    let entries: Vec<_> = entries
        .iter()
        .map(|entry| (entry.name.as_str(), entry.data.as_ref()))
        .collect();
    archive::write_artifact_archive(&entries)
        .map(Buffer::from)
        .map_err(native_error)
}

#[napi]
pub fn portable_graph_bytes(graph: Value, max_bytes: Option<u32>) -> Result<Buffer> {
    let graph = decode(graph, "runtime graph")?;
    portable_graph::portable_graph_bytes(
        &graph,
        max_bytes.map_or(MAX_ARTIFACT_GRAPH_BYTES, u64::from),
    )
    .map(Buffer::from)
    .map_err(native_error)
}

#[napi]
pub fn parse_artifact_graph(env: &Env, text: String) -> Result<Option<Unknown<'_>>> {
    encode_optional_js(
        env,
        portable_graph::parse_artifact_graph_bytes(text.as_bytes()),
    )
}

#[napi]
pub fn create_artifact_attestation(
    claim: Value,
    key_id: String,
    private_key: String,
) -> Result<Value> {
    let claim = decode(claim, "artifact claim")?;
    encode(
        trust::create_artifact_attestation(
            claim,
            &TiaArtifactSigningOptions {
                key_id,
                private_key,
                expires_in_seconds: None,
            },
        )
        .map_err(native_error)?,
    )
}

#[derive(Default, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub(crate) struct TrustInput {
    allow_unsigned: bool,
    allowed_baseline_sources: Option<Vec<BaselineSource>>,
    allowed_producers: Option<Vec<String>>,
    max_age_seconds: Option<f64>,
    not_before: Option<String>,
    public_keys: BTreeMap<String, String>,
    require_promoted: bool,
}

impl From<TrustInput> for TiaArtifactTrustPolicy {
    fn from(input: TrustInput) -> Self {
        Self {
            allow_unsigned: input.allow_unsigned,
            allowed_baseline_sources: input.allowed_baseline_sources,
            allowed_producers: input.allowed_producers,
            max_age_seconds: input.max_age_seconds,
            not_before: input.not_before,
            public_keys: input.public_keys,
            require_promoted: input.require_promoted,
        }
    }
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct VerificationInput {
    attestation: Option<Value>,
    graph: TiaRuntimeGraph,
    graph_sha256: Option<String>,
    now_ms: Option<i64>,
    now: Option<String>,
    #[serde(default)]
    invalid_now: bool,
    non_finite_max_age: Option<String>,
    policy: Option<TrustInput>,
    runner: Option<String>,
}

#[napi]
pub fn verify_artifact_attestation(input: Value) -> Result<Value> {
    let input: VerificationInput = decode(input, "artifact verification input")?;
    let now_ms = if input.invalid_now {
        Some(i64::MIN)
    } else {
        match (input.now_ms, input.now) {
            (Some(now), _) => Some(now),
            (None, Some(now)) => Some(
                DateTime::parse_from_rfc3339(&now)
                    .map_err(|_| {
                        invalid("artifact verification time must be an RFC 3339 timestamp")
                    })?
                    .timestamp_millis(),
            ),
            (None, None) => None,
        }
    };
    let attestation = input
        .attestation
        .as_ref()
        .and_then(parse_artifact_attestation);
    let mut policy: Option<TiaArtifactTrustPolicy> = input.policy.map(Into::into);
    if let Some(age) = input.non_finite_max_age {
        let age = match age.as_str() {
            "NaN" => f64::NAN,
            "Infinity" => f64::INFINITY,
            "-Infinity" => f64::NEG_INFINITY,
            _ => return Err(invalid("invalid non-finite maximum attestation age")),
        };
        policy.get_or_insert_with(Default::default).max_age_seconds = Some(age);
    }
    encode(trust::verify_artifact_attestation(VerifyArtifactInput {
        attestation: attestation.as_ref(),
        graph: &input.graph,
        graph_sha256: input.graph_sha256.as_deref(),
        now_ms,
        policy: policy.as_ref(),
        runner: input.runner.as_deref(),
    }))
}

#[derive(Default, Deserialize)]
#[serde(rename_all = "camelCase")]
struct FilesystemSinkInput {
    base_url: Option<String>,
    directory: Option<PathBuf>,
    #[serde(default)]
    retention: Value,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct SigningInput {
    key_id: String,
    private_key: String,
    expires_in_seconds: Option<i64>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct PublishInput {
    artifact_id: TiaArtifactId,
    cache_dir: Option<PathBuf>,
    #[serde(default)]
    filesystem: FilesystemSinkInput,
    group: Option<TiaArtifactId>,
    #[serde(default)]
    parents: Vec<TiaArtifactId>,
    producer: Option<String>,
    #[serde(default)]
    require_coverage: bool,
    root: Option<PathBuf>,
    run_id: String,
    runner: Option<String>,
    signing: SigningInput,
    sink: Option<Value>,
}

impl PublishInput {
    fn into_options(
        self,
        sink: Option<&dyn ArtifactSink>,
    ) -> Result<TiaArtifactPublisherOptions<'_>> {
        if self.sink.is_some() {
            return Err(invalid(
                "native artifact publication requires a filesystem sink",
            ));
        }
        Ok(TiaArtifactPublisherOptions {
            artifact_id: self.artifact_id,
            cache_dir: self.cache_dir,
            filesystem: TiaFilesystemArtifactSinkOptions {
                base_url: self.filesystem.base_url,
                directory: self.filesystem.directory,
                retention: decode_retention(&self.filesystem.retention)?,
            },
            group: self.group,
            parents: self.parents,
            producer: self.producer,
            require_coverage: self.require_coverage,
            root: self.root,
            run_id: self.run_id,
            runner: self.runner,
            sink,
            signing: TiaArtifactSigningOptions {
                key_id: self.signing.key_id,
                private_key: self.signing.private_key,
                expires_in_seconds: self.signing.expires_in_seconds,
            },
        })
    }
}

type SinkCallback =
    ThreadsafeFunction<(Buffer, Value), Promise<Value>, (Buffer, Value), Status, false>;

struct CallbackSink {
    name: String,
    callback: SinkCallback,
}

#[derive(Deserialize)]
struct SinkResult {
    url: String,
    id: Option<TiaArtifactId>,
}

impl ArtifactSink for CallbackSink {
    fn name(&self) -> &str {
        &self.name
    }

    fn put(
        &self,
        input: ArtifactSinkInput<'_>,
    ) -> std::result::Result<ArtifactSinkResult, TiaError> {
        let value = json!({
            "key": input.key, "contentType": input.content_type, "sha256": input.sha256,
        });
        let result = block_on(async {
            self.callback
                .call_async((Buffer::from(input.body.to_vec()), value))
                .await?
                .await
        })
        .map_err(|error| TiaError::Io {
            message: error.reason,
        })?;
        let result: SinkResult = serde_json::from_value(result).map_err(|_| {
            TiaError::Invalid("TIA artifact sink returned an invalid id or url".into())
        })?;
        Ok(ArtifactSinkResult {
            id: result.id,
            url: result.url,
        })
    }
}

#[napi]
pub fn validate_publisher(options: Value) -> Result<()> {
    let options =
        decode::<PublishInput>(options, "artifact publisher options")?.into_options(None)?;
    if let Some(problem) = publish::options_problem(&options) {
        return Err(invalid(problem));
    }
    Ok(())
}

#[napi]
pub fn publish_graph(options: Value, promoted: bool) -> Result<Value> {
    let options =
        decode::<PublishInput>(options, "artifact publisher options")?.into_options(None)?;
    encode(publish::publish_graph(&options, promoted, &*FILE_STORE).map_err(native_error)?)
}

#[napi]
pub async fn publish_graph_async(
    options: Value,
    promoted: bool,
    now_ms: i64,
    name: Option<String>,
    callback: Option<SinkCallback>,
) -> Result<Value> {
    blocking(move || {
        let sink = callback.map(|callback| CallbackSink {
            name: name.unwrap_or_default(),
            callback,
        });
        let options = decode::<PublishInput>(options, "artifact publisher options")?
            .into_options(sink.as_ref().map(|sink| sink as &dyn ArtifactSink))?;
        encode(
            publish::publish_graph_at(&options, promoted, &*FILE_STORE, now_ms)
                .map_err(native_error)?,
        )
    })
    .await
}

#[napi]
pub async fn put_filesystem_artifact(
    options: Value,
    root: String,
    body: Buffer,
    key: String,
    content_type: String,
    sha256: String,
) -> Result<Value> {
    blocking(move || {
        let options: FilesystemSinkInput = decode(options, "artifact filesystem options")?;
        let directory =
            PathBuf::from(root).join(options.directory.unwrap_or_else(|| ".tia-artifacts".into()));
        let result = sink::put_to_directory(
            &directory,
            options.base_url.as_deref(),
            ArtifactSinkInput {
                body: &body,
                content_type: &content_type,
                key: &key,
                sha256: &sha256,
            },
            decode_retention(&options.retention)?,
        )
        .map_err(native_error)?;
        Ok(json!({ "url": result.url }))
    })
    .await
}

#[derive(Clone, Copy, Default, Deserialize)]
pub(crate) enum TokenHeader {
    #[default]
    #[serde(rename = "JOB-TOKEN")]
    Job,
    #[serde(rename = "PRIVATE-TOKEN")]
    Private,
}

#[derive(Deserialize)]
#[serde(
    tag = "provider",
    rename_all = "kebab-case",
    rename_all_fields = "camelCase"
)]
pub(crate) enum BuiltinSource {
    Filesystem {
        group: Option<String>,
        paths: Option<Vec<PathBuf>>,
    },
    GithubActions {
        api_url: Option<String>,
        artifact_name: Option<String>,
        branch: Option<String>,
        max_artifacts: Option<usize>,
        repository: Option<String>,
        run_id: Option<TiaArtifactId>,
        token_env: Option<String>,
    },
    GitlabCi {
        api_url: Option<String>,
        branch: Option<String>,
        job_name: Option<String>,
        max_pipelines: Option<usize>,
        pipeline_id: Option<TiaArtifactId>,
        project_id: Option<TiaArtifactId>,
        #[serde(default)]
        token_header: TokenHeader,
        token_env: Option<String>,
    },
    HttpManifest {
        authorization_scheme: Option<String>,
        max_artifacts: Option<usize>,
        name: Option<String>,
        #[serde(default)]
        promoted_only: bool,
        token_env: Option<String>,
        url: String,
    },
}

#[derive(Deserialize)]
pub(crate) struct CandidateSource {
    name: Option<String>,
    candidates: Vec<Value>,
}

#[derive(Deserialize)]
#[serde(untagged)]
pub(crate) enum SourceInput {
    Builtin(BuiltinSource),
    Callback {
        name: String,
        #[serde(rename = "callbackIndex")]
        callback_index: usize,
    },
    Custom(CandidateSource),
    Candidates(Vec<Value>),
}

#[derive(Deserialize)]
#[serde(try_from = "Value")]
pub(crate) struct SourcesInput(Vec<SourceInput>);

impl TryFrom<Value> for SourcesInput {
    type Error = serde_json::Error;

    fn try_from(value: Value) -> std::result::Result<Self, Self::Error> {
        match value {
            Value::Array(entries) if entries.is_empty() => Ok(Self(Vec::new())),
            Value::Array(entries) => {
                let is_source = |entry: &Value| {
                    entry.is_array()
                        || entry.get("provider").is_some()
                        || entry.get("candidates").is_some()
                        || entry.get("callbackIndex").is_some()
                };
                if entries.iter().any(is_source) {
                    entries
                        .into_iter()
                        .map(serde_json::from_value)
                        .collect::<std::result::Result<Vec<_>, _>>()
                        .map(Self)
                } else {
                    Ok(Self(vec![SourceInput::Candidates(entries)]))
                }
            }
            value => Ok(Self(vec![serde_json::from_value(value)?])),
        }
    }
}

struct PreloadedProvider {
    name: String,
    candidates: Vec<Value>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct CandidateInput {
    attestation: Option<Value>,
    graph: Value,
    graph_sha256: Option<String>,
    group: Option<TiaArtifactId>,
    id: Value,
}

impl CandidateInput {
    fn into_candidate(self) -> Option<TiaArtifactCandidate> {
        if !is_artifact_identifier(&self.id) {
            return None;
        }
        let graph = portable_graph::parse_artifact_graph(&self.graph)?;
        Some(TiaArtifactCandidate {
            attestation: self
                .attestation
                .as_ref()
                .and_then(parse_artifact_attestation),
            graph,
            graph_sha256: self.graph_sha256,
            group: self.group,
            id: serde_json::from_value(self.id).ok()?,
        })
    }
}

impl ArtifactProvider for PreloadedProvider {
    fn name(&self) -> &str {
        &self.name
    }

    fn load(
        &self,
        _context: ArtifactProviderContext<'_>,
    ) -> std::result::Result<Vec<TiaArtifactCandidate>, TiaError> {
        Ok(self
            .candidates
            .iter()
            .filter_map(|value| CandidateInput::deserialize(value).ok()?.into_candidate())
            .collect())
    }
}

fn preloaded(name: Option<String>, candidates: Vec<Value>) -> Box<dyn ArtifactProvider + Send> {
    Box::new(PreloadedProvider {
        name: name.unwrap_or_else(|| "custom artifacts".into()),
        candidates,
    })
}

impl From<SourceInput> for Box<dyn ArtifactProvider + Send> {
    fn from(source: SourceInput) -> Self {
        match source {
            SourceInput::Builtin(BuiltinSource::Filesystem { group, paths }) => {
                Box::new(FilesystemArtifactProvider {
                    options: TiaFilesystemArtifactOptions { group, paths },
                    store: &*FILE_STORE,
                })
            }
            SourceInput::Builtin(BuiltinSource::GithubActions {
                api_url,
                artifact_name,
                branch,
                max_artifacts,
                repository,
                run_id,
                token_env,
            }) => Box::new(GitHubActionsArtifactProvider {
                options: TiaGitHubActionsOptions {
                    api_url,
                    artifact_name,
                    branch,
                    max_artifacts,
                    repository,
                    run_id,
                    token_env,
                },
                client: &*HTTP_CLIENT,
            }),
            SourceInput::Builtin(BuiltinSource::GitlabCi {
                api_url,
                branch,
                job_name,
                max_pipelines,
                pipeline_id,
                project_id,
                token_header,
                token_env,
            }) => Box::new(GitLabCiArtifactProvider {
                options: TiaGitLabCiOptions {
                    api_url,
                    branch,
                    job_name,
                    max_pipelines,
                    pipeline_id,
                    project_id,
                    token_header: match token_header {
                        TokenHeader::Job => GitLabTokenHeader::JobToken,
                        TokenHeader::Private => GitLabTokenHeader::PrivateToken,
                    },
                    token_env,
                },
                client: &*HTTP_CLIENT,
            }),
            SourceInput::Builtin(BuiltinSource::HttpManifest {
                authorization_scheme,
                max_artifacts,
                name,
                promoted_only,
                token_env,
                url,
            }) => Box::new(HttpManifestArtifactProvider {
                options: TiaHttpManifestOptions {
                    authorization_scheme,
                    max_artifacts,
                    name,
                    promoted_only,
                    token_env,
                    url,
                },
                client: &*HTTP_CLIENT,
            }),
            SourceInput::Callback { name, .. } => preloaded(Some(name), Vec::new()),
            SourceInput::Custom(source) => preloaded(source.name, source.candidates),
            SourceInput::Candidates(candidates) => preloaded(None, candidates),
        }
    }
}

struct CallbackProvider {
    name: String,
    index: usize,
    callback: Arc<JsonCallback>,
}

fn callback_context(context: ArtifactProviderContext<'_>) -> Value {
    let mut value = json!({ "fingerprint": context.fingerprint });
    if let Some(root) = context.root {
        value["root"] = json!(root);
    }
    if let Some(runner) = context.runner {
        value["runner"] = json!(runner);
    }
    value
}

impl ArtifactProvider for CallbackProvider {
    fn name(&self) -> &str {
        &self.name
    }

    fn load(
        &self,
        context: ArtifactProviderContext<'_>,
    ) -> std::result::Result<Vec<TiaArtifactCandidate>, TiaError> {
        let candidates = call_json(
            &self.callback,
            json!({
                "index": self.index,
                "context": callback_context(context),
            }),
        )?;
        Ok(candidates
            .as_array()
            .into_iter()
            .flatten()
            .filter_map(|value| CandidateInput::deserialize(value).ok()?.into_candidate())
            .collect())
    }
}

#[cfg(test)]
mod provider_context_tests {
    use super::*;

    #[test]
    fn callback_context_omits_absent_optional_fields() {
        assert_eq!(
            callback_context(ArtifactProviderContext {
                fingerprint: "fp",
                root: None,
                runner: None,
            }),
            json!({ "fingerprint": "fp" })
        );
        assert_eq!(
            callback_context(ArtifactProviderContext {
                fingerprint: "fp",
                root: Some(std::path::Path::new("/work")),
                runner: Some("node"),
            }),
            json!({ "fingerprint": "fp", "root": "/work", "runner": "node" })
        );
    }
}

impl SourcesInput {
    pub(crate) fn with_callback(
        self,
        callback: Option<JsonCallback>,
    ) -> Result<Vec<Box<dyn ArtifactProvider + Send>>> {
        let callback = callback.map(Arc::new);
        self.0
            .into_iter()
            .map(|source| match source {
                SourceInput::Callback {
                    name,
                    callback_index,
                } => {
                    let callback = callback
                        .as_ref()
                        .ok_or_else(|| invalid("TIA artifact provider callback is required"))?;
                    Ok(Box::new(CallbackProvider {
                        name,
                        index: callback_index,
                        callback: Arc::clone(callback),
                    }) as Box<dyn ArtifactProvider + Send>)
                }
                source => Ok(source.into()),
            })
            .collect()
    }

    pub(crate) fn into_providers(self) -> Vec<Box<dyn ArtifactProvider + Send>> {
        self.0.into_iter().map(Into::into).collect()
    }
}

#[napi]
pub async fn artifact_http_get_async(
    url: String,
    headers: BTreeMap<String, String>,
    maximum_bytes: u32,
) -> Result<Option<Buffer>> {
    blocking(move || {
        get_bytes(&*HTTP_CLIENT, &url, &headers, u64::from(maximum_bytes))
            .map(|bytes| bytes.map(Buffer::from))
            .map_err(native_error)
    })
    .await
}

#[napi]
pub async fn load_artifact_source_async(source: Value, context: Value) -> Result<Value> {
    #[derive(Deserialize)]
    struct Context {
        fingerprint: String,
        root: Option<PathBuf>,
        runner: Option<String>,
    }
    blocking(move || {
        let source: SourceInput = decode(source, "artifact source")?;
        let context: Context = decode(context, "artifact provider context")?;
        let provider: Box<dyn ArtifactProvider + Send> = source.into();
        let candidates = provider
            .load(ArtifactProviderContext {
                fingerprint: &context.fingerprint,
                root: context.root.as_deref(),
                runner: context.runner.as_deref(),
            })
            .map_err(native_error)?;
        Ok(Value::Array(
            candidates
                .into_iter()
                .map(|candidate| {
                    let mut result = json!({"graph": candidate.graph, "id": candidate.id});
                    if let Some(value) = candidate.attestation {
                        result["attestation"] = json!(value);
                    }
                    if let Some(value) = candidate.graph_sha256 {
                        result["graphSha256"] = json!(value);
                    }
                    if let Some(value) = candidate.group {
                        result["group"] = json!(value);
                    }
                    result
                })
                .collect(),
        ))
    })
    .await
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct RestoreInput {
    cache_dir: String,
    #[serde(default)]
    coverage_requested: bool,
    fingerprint: String,
    #[serde(default)]
    log: bool,
    root: Option<PathBuf>,
    runner: Option<String>,
    #[serde(alias = "artifacts", alias = "providers")]
    sources: Option<SourcesInput>,
    candidates: Option<Vec<Value>>,
    trust: Option<TrustInput>,
}

fn merge_fragments(fragments: &[&TiaRuntimeGraph]) -> Option<restore::PartitionMerge> {
    let fragments: Vec<_> = fragments.iter().map(|graph| (*graph).clone()).collect();
    let result = merge::merge_partitioned_fragments(&fragments).ok()??;
    Some(restore::PartitionMerge {
        graph: result.graph,
        used: result.used,
    })
}

#[napi]
pub fn restore_graph_from_sources(input: Value) -> Result<Value> {
    let mut input: RestoreInput = decode(input, "artifact restore input")?;
    let providers = input
        .sources
        .take()
        .map(SourcesInput::into_providers)
        .unwrap_or_default();
    restore_with_providers(input, providers)
}

#[napi]
pub async fn restore_graph_from_sources_async(
    input: Value,
    callback: Option<JsonCallback>,
) -> Result<Value> {
    blocking(move || {
        let mut input: RestoreInput = decode(input, "artifact restore input")?;
        let providers = input
            .sources
            .take()
            .map(|sources| sources.with_callback(callback))
            .transpose()?
            .unwrap_or_default();
        restore_with_providers(input, providers)
    })
    .await
}

fn restore_with_providers(
    input: RestoreInput,
    mut providers: Vec<Box<dyn ArtifactProvider + Send>>,
) -> Result<Value> {
    if let Some(candidates) = input.candidates {
        providers.push(preloaded(None, candidates));
    }
    let providers: Vec<&dyn ArtifactProvider> = providers
        .iter()
        .map(|provider| provider.as_ref() as &dyn ArtifactProvider)
        .collect();
    let trust = input.trust.map(Into::into);
    encode(
        restore::restore_graph(
            &RestoreArtifactsInput {
                cache_dir: &input.cache_dir,
                coverage_requested: input.coverage_requested,
                fingerprint: &input.fingerprint,
                log: input.log,
                providers: &providers,
                root: input.root.as_deref(),
                runner: input.runner.as_deref(),
                trust: trust.as_ref(),
            },
            &*FILE_STORE,
            &LiveBaselines,
            &merge_fragments,
        )
        .map_err(native_error)?,
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn empty_sources_do_not_enable_artifact_restore() {
        let sources: SourcesInput = serde_json::from_value(json!([])).unwrap();
        assert!(sources.into_providers().is_empty());

        let sources: SourcesInput = serde_json::from_value(json!([[]])).unwrap();
        assert_eq!(sources.into_providers().len(), 1);
    }
}
