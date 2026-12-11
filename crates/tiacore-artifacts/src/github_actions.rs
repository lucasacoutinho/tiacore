use std::env;

use globset::GlobBuilder;
use serde::Deserialize;
use tiacore_core::canonical::cmp_utf16;
use tiacore_wire::{
    artifacts::{TiaArtifactId, MAX_ARTIFACT_ARCHIVE_BYTES},
    TiaError,
};

use crate::{
    http::{encode_component, get_bytes, get_json, Headers, HttpClient, MAX_LISTING_BYTES},
    restore::{ArtifactProvider, ArtifactProviderContext, TiaArtifactCandidate},
    support::{id_text, nonempty_env},
};

#[derive(Default)]
pub struct TiaGitHubActionsOptions {
    pub api_url: Option<String>,
    pub artifact_name: Option<String>,
    pub branch: Option<String>,
    pub max_artifacts: Option<usize>,
    pub repository: Option<String>,
    pub run_id: Option<TiaArtifactId>,
    pub token_env: Option<String>,
}

pub struct GitHubActionsArtifactProvider<'a, C: HttpClient + ?Sized = dyn HttpClient + 'a> {
    pub options: TiaGitHubActionsOptions,
    pub client: &'a C,
}

#[derive(Deserialize)]
struct GitHubArtifact {
    archive_download_url: String,
    created_at: String,
    expired: bool,
    id: i64,
    name: String,
    size_in_bytes: f64,
    workflow_run: Option<WorkflowRun>,
}

#[derive(Deserialize)]
struct WorkflowRun {
    head_branch: Option<String>,
    id: Option<i64>,
}

fn is_pattern(pattern: &str) -> bool {
    let mut escaped = false;
    for character in pattern.chars() {
        if !escaped && matches!(character, '*' | '?' | '[' | '{' | '(') {
            return true;
        }
        escaped = !escaped && character == '\\';
    }
    pattern.starts_with('!')
}

impl<C: HttpClient + ?Sized> ArtifactProvider for GitHubActionsArtifactProvider<'_, C> {
    fn name(&self) -> &str {
        "GitHub Actions"
    }

    fn load(
        &self,
        context: ArtifactProviderContext<'_>,
    ) -> Result<Vec<TiaArtifactCandidate>, TiaError> {
        let options = &self.options;
        let repo = options
            .repository
            .clone()
            .or_else(|| env::var("GITHUB_REPOSITORY").ok());
        let Some((owner, name)) = repo
            .as_deref()
            .and_then(|repo| repo.split_once('/'))
            .filter(|(owner, name)| {
                !owner.is_empty()
                    && !name.is_empty()
                    && !name.contains('/')
                    && !owner.chars().chain(name.chars()).any(char::is_whitespace)
            })
        else {
            return Ok(Vec::new());
        };
        let api_url = options
            .api_url
            .as_deref()
            .unwrap_or("https://api.github.com")
            .trim_end_matches('/');
        let base = format!(
            "{api_url}/repos/{}/{}/actions",
            encode_component(owner),
            encode_component(name)
        );
        let pattern = options.artifact_name.as_deref().unwrap_or("tiacore");
        let Ok(matcher) = GlobBuilder::new(pattern).literal_separator(true).build() else {
            return Ok(Vec::new());
        };
        let matcher = matcher.compile_matcher();
        let name_query = if is_pattern(pattern) {
            String::new()
        } else {
            format!("name={}&", encode_component(pattern))
        };
        let list_url = match &options.run_id {
            Some(run) => format!(
                "{base}/runs/{}/artifacts?{name_query}per_page=100&direction=desc",
                encode_component(&id_text(run))
            ),
            None => format!("{base}/artifacts?{name_query}per_page=100"),
        };
        let mut headers = Headers::from([
            ("Accept".into(), "application/vnd.github+json".into()),
            ("X-GitHub-Api-Version".into(), "2022-11-28".into()),
        ]);
        if let Some(token) = nonempty_env(options.token_env.as_deref().unwrap_or("GITHUB_TOKEN")) {
            headers.insert("Authorization".into(), format!("Bearer {token}"));
        }
        let listing = get_json(self.client, &list_url, &headers, MAX_LISTING_BYTES)?;
        let Some(values) = listing
            .as_ref()
            .and_then(|value| value.get("artifacts"))
            .and_then(serde_json::Value::as_array)
        else {
            return Ok(Vec::new());
        };
        let current_run = env::var("GITHUB_RUN_ID").ok();
        let mut artifacts: Vec<_> = values
            .iter()
            .filter_map(|value| GitHubArtifact::deserialize(value).ok())
            .filter(|entry| {
                let run = entry.workflow_run.as_ref();
                matcher.is_match(&entry.name)
                    && !entry.expired
                    && entry.size_in_bytes <= MAX_ARTIFACT_ARCHIVE_BYTES as f64
                    && options.branch.as_ref().is_none_or(|branch| {
                        run.and_then(|run| run.head_branch.as_ref()) == Some(branch)
                    })
                    && current_run.as_ref().is_none_or(|id| {
                        run.and_then(|run| run.id)
                            .map(|id| id.to_string())
                            .unwrap_or_default()
                            != *id
                    })
            })
            .collect();
        artifacts.sort_by(|left, right| cmp_utf16(&right.created_at, &left.created_at));
        let mut candidates = Vec::new();
        for artifact in artifacts
            .into_iter()
            .take(options.max_artifacts.unwrap_or(20).clamp(1, 100))
        {
            let Some(bytes) = get_bytes(
                self.client,
                &artifact.archive_download_url,
                &headers,
                MAX_ARTIFACT_ARCHIVE_BYTES,
            )?
            else {
                continue;
            };
            let group = artifact
                .workflow_run
                .and_then(|run| run.id)
                .map(TiaArtifactId::Int);
            if let Some(candidate) = TiaArtifactCandidate::from_download(
                &bytes,
                context,
                TiaArtifactId::Int(artifact.id),
                group,
            ) {
                candidates.push(candidate);
            }
        }
        Ok(candidates)
    }
}
