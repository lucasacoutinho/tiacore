use std::env;

use globset::GlobBuilder;
use serde::Deserialize;
use serde_json::Value;
use tiacore_wire::{
    artifacts::{TiaArtifactId, MAX_ARTIFACT_ARCHIVE_BYTES},
    TiaError,
};
use url::form_urlencoded;

use crate::{
    http::{encode_component, get_bytes, get_json, Headers, HttpClient, MAX_LISTING_BYTES},
    restore::{ArtifactProvider, ArtifactProviderContext, TiaArtifactCandidate},
    support::{id_text, nonempty_env},
};

#[derive(Clone, Copy, Default)]
pub enum GitLabTokenHeader {
    #[default]
    JobToken,
    PrivateToken,
}

#[derive(Default)]
pub struct TiaGitLabCiOptions {
    pub api_url: Option<String>,
    pub branch: Option<String>,
    pub job_name: Option<String>,
    pub max_pipelines: Option<usize>,
    pub pipeline_id: Option<TiaArtifactId>,
    pub project_id: Option<TiaArtifactId>,
    pub token_header: GitLabTokenHeader,
    pub token_env: Option<String>,
}

pub struct GitLabCiArtifactProvider<'a, C: HttpClient + ?Sized = dyn HttpClient + 'a> {
    pub options: TiaGitLabCiOptions,
    pub client: &'a C,
}

#[derive(Deserialize)]
struct Pipeline {
    id: i64,
    status: String,
}

#[derive(Deserialize)]
struct Job {
    id: i64,
    name: String,
    status: String,
    artifacts_file: Option<ArtifactsFile>,
}

#[derive(Deserialize)]
struct ArtifactsFile {
    #[serde(rename = "filename")]
    _filename: String,
    size: Option<f64>,
}

fn parse_entries<T: for<'a> Deserialize<'a>>(value: Option<Value>) -> Vec<T> {
    value
        .as_ref()
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
        .filter_map(|entry| T::deserialize(entry).ok())
        .collect()
}

fn explicit_pipeline(id: &TiaArtifactId) -> Option<Pipeline> {
    let id = id_text(id);
    let id = id.trim();
    let number = if id.is_empty() {
        0.0
    } else {
        id.parse::<f64>().ok()?
    };
    (number.fract() == 0.0 && number.abs() <= 9_007_199_254_740_991.0).then(|| Pipeline {
        id: number as i64,
        status: "success".into(),
    })
}

impl<C: HttpClient + ?Sized> ArtifactProvider for GitLabCiArtifactProvider<'_, C> {
    fn name(&self) -> &str {
        "GitLab CI"
    }

    fn load(
        &self,
        context: ArtifactProviderContext<'_>,
    ) -> Result<Vec<TiaArtifactCandidate>, TiaError> {
        let options = &self.options;
        let project = options
            .project_id
            .as_ref()
            .map(id_text)
            .or_else(|| env::var("CI_PROJECT_ID").ok());
        let Some(project) = project.filter(|project| !project.trim().is_empty()) else {
            return Ok(Vec::new());
        };
        let api_url = options
            .api_url
            .clone()
            .or_else(|| env::var("CI_API_V4_URL").ok())
            .unwrap_or_else(|| "https://gitlab.com/api/v4".into());
        let project_url = format!(
            "{}/projects/{}",
            api_url.trim_end_matches('/'),
            encode_component(&project)
        );
        let mut headers = Headers::new();
        if let Some(token) = nonempty_env(options.token_env.as_deref().unwrap_or("CI_JOB_TOKEN")) {
            let header = match options.token_header {
                GitLabTokenHeader::JobToken => "JOB-TOKEN",
                GitLabTokenHeader::PrivateToken => "PRIVATE-TOKEN",
            };
            headers.insert(header.into(), token);
        }
        let json = |url: &str| get_json(self.client, url, &headers, MAX_LISTING_BYTES);
        let pipelines: Vec<Pipeline> = if let Some(id) = &options.pipeline_id {
            explicit_pipeline(id).into_iter().collect()
        } else {
            let mut query = form_urlencoded::Serializer::new(String::new());
            query
                .append_pair("order_by", "updated_at")
                .append_pair(
                    "per_page",
                    &options
                        .max_pipelines
                        .unwrap_or(20)
                        .clamp(1, 100)
                        .to_string(),
                )
                .append_pair("sort", "desc")
                .append_pair("status", "success");
            if let Some(branch) = options
                .branch
                .clone()
                .or_else(|| nonempty_env("CI_COMMIT_REF_NAME"))
                .filter(|branch| !branch.is_empty())
            {
                query.append_pair("ref", &branch);
            }
            parse_entries(json(&format!(
                "{project_url}/pipelines?{}",
                query.finish()
            ))?)
        };
        let current_pipeline = env::var("CI_PIPELINE_ID").ok();
        let Ok(matcher) = GlobBuilder::new(options.job_name.as_deref().unwrap_or("tiacore"))
            .literal_separator(true)
            .build()
        else {
            return Ok(Vec::new());
        };
        let matcher = matcher.compile_matcher();
        let mut candidates = Vec::new();
        for pipeline in pipelines {
            if pipeline.status != "success"
                || current_pipeline
                    .as_ref()
                    .is_some_and(|id| *id == pipeline.id.to_string())
            {
                continue;
            }
            let jobs: Vec<Job> = parse_entries(json(&format!(
                "{project_url}/pipelines/{}/jobs?scope%5B%5D=success&per_page=100",
                pipeline.id,
            ))?);
            for job in jobs {
                if job.status != "success"
                    || !matcher.is_match(&job.name)
                    || !job.artifacts_file.is_some_and(|file| {
                        file.size.unwrap_or_default() <= MAX_ARTIFACT_ARCHIVE_BYTES as f64
                    })
                {
                    continue;
                }
                let Some(bytes) = get_bytes(
                    self.client,
                    &format!("{project_url}/jobs/{}/artifacts", job.id),
                    &headers,
                    MAX_ARTIFACT_ARCHIVE_BYTES,
                )?
                else {
                    continue;
                };
                if let Some(candidate) = TiaArtifactCandidate::from_download(
                    &bytes,
                    context,
                    TiaArtifactId::Int(job.id),
                    Some(TiaArtifactId::Int(pipeline.id)),
                ) {
                    candidates.push(candidate);
                }
            }
        }
        Ok(candidates)
    }
}
