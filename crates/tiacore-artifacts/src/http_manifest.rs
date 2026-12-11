use tiacore_wire::{
    artifacts::{parse_artifact_manifest, MAX_ARTIFACT_ARCHIVE_BYTES, MAX_MANIFEST_BYTES},
    canonical::sha256_hex,
    TiaError,
};
use url::Url;

use crate::{
    http::{get_bytes, get_json, is_web, Headers, HttpClient},
    restore::{ArtifactProvider, ArtifactProviderContext, TiaArtifactCandidate},
    support::nonempty_env,
};

#[derive(Default)]
pub struct TiaHttpManifestOptions {
    pub authorization_scheme: Option<String>,
    pub max_artifacts: Option<usize>,
    pub name: Option<String>,
    pub promoted_only: bool,
    pub token_env: Option<String>,
    pub url: String,
}

pub struct HttpManifestArtifactProvider<'a, C: HttpClient + ?Sized = dyn HttpClient + 'a> {
    pub options: TiaHttpManifestOptions,
    pub client: &'a C,
}

impl<C: HttpClient + ?Sized> ArtifactProvider for HttpManifestArtifactProvider<'_, C> {
    fn name(&self) -> &str {
        self.options
            .name
            .as_deref()
            .unwrap_or("HTTP artifact manifest")
    }

    fn load(
        &self,
        context: ArtifactProviderContext<'_>,
    ) -> Result<Vec<TiaArtifactCandidate>, TiaError> {
        let token = self.options.token_env.as_deref().and_then(nonempty_env);
        self.load_with_token(context, token.as_deref())
    }
}

impl<C: HttpClient + ?Sized> HttpManifestArtifactProvider<'_, C> {
    fn load_with_token(
        &self,
        context: ArtifactProviderContext<'_>,
        token: Option<&str>,
    ) -> Result<Vec<TiaArtifactCandidate>, TiaError> {
        let Some(url) = Url::parse(&self.options.url).ok().filter(is_web) else {
            return Ok(Vec::new());
        };
        let empty_headers = Headers::new();
        let mut headers = Headers::new();
        if let Some(token) = token {
            let scheme = self
                .options
                .authorization_scheme
                .as_deref()
                .unwrap_or("Bearer");
            headers.insert("Authorization".into(), format!("{scheme} {token}"));
        }
        let Some(manifest) = get_json(self.client, url.as_str(), &headers, MAX_MANIFEST_BYTES)?
            .as_ref()
            .and_then(parse_artifact_manifest)
        else {
            return Ok(Vec::new());
        };
        let artifacts = manifest
            .artifacts
            .into_iter()
            .filter(|artifact| {
                artifact
                    .fingerprint
                    .as_deref()
                    .is_none_or(|fp| fp == context.fingerprint)
                    && artifact
                        .runner
                        .as_deref()
                        .is_none_or(|runner| Some(runner) == context.runner)
                    && (!self.options.promoted_only || artifact.promoted == Some(true))
            })
            .take(self.options.max_artifacts.unwrap_or(20).clamp(1, 100));
        let mut candidates = Vec::new();
        for artifact in artifacts {
            let Some(download) = url.join(&artifact.url).ok().filter(is_web) else {
                continue;
            };
            let sent = if download.origin() == url.origin() {
                &headers
            } else {
                &empty_headers
            };
            let Some(bytes) = get_bytes(
                self.client,
                download.as_str(),
                sent,
                MAX_ARTIFACT_ARCHIVE_BYTES,
            )?
            else {
                continue;
            };
            if artifact.size.is_some_and(|size| size != bytes.len() as u64)
                || artifact
                    .sha256
                    .is_some_and(|digest| digest != sha256_hex(&bytes))
            {
                continue;
            }
            if let Some(candidate) =
                TiaArtifactCandidate::from_download(&bytes, context, artifact.id, artifact.group)
            {
                candidates.push(candidate);
            }
        }
        Ok(candidates)
    }
}

#[cfg(test)]
mod tests {
    use std::{cell::RefCell, io::Cursor, time::Duration};

    use serde_json::json;

    use super::*;
    use crate::http::{HttpError, HttpResponse};

    #[test]
    fn forwards_manifest_credentials_only_to_the_manifest_origin() {
        #[derive(Default)]
        struct Client(RefCell<Vec<(String, Headers)>>);

        impl HttpClient for Client {
            fn get(
                &self,
                url: &Url,
                headers: &Headers,
                _: Duration,
            ) -> Result<HttpResponse, HttpError> {
                self.0.borrow_mut().push((url.to_string(), headers.clone()));
                let mut response = HttpResponse {
                    status: 404,
                    location: None,
                    content_length: None,
                    body: None,
                };
                match url.path() {
                    "/manifest.json" => {
                        response.status = 200;
                        response.body = Some(Box::new(Cursor::new(
                            serde_json::to_vec(&json!({
                                "artifacts": [
                                    {"id": 1, "url": "https://storage.test/outside"},
                                    {"id": 2, "url": "./local"},
                                    {"id": 3, "url": "./redirect"}
                                ],
                                "version": 1
                            }))
                            .unwrap(),
                        )));
                    }
                    "/redirect" => {
                        response.status = 302;
                        response.location = Some("https://storage.test/redirected".into());
                    }
                    _ => {}
                }
                Ok(response)
            }
        }

        let client = Client::default();
        let provider = HttpManifestArtifactProvider {
            options: TiaHttpManifestOptions {
                url: "https://api.test/manifest.json".into(),
                authorization_scheme: Some("Token".into()),
                ..Default::default()
            },
            client: &client,
        };
        assert!(provider
            .load_with_token(
                ArtifactProviderContext {
                    fingerprint: "fp",
                    root: None,
                    runner: None
                },
                Some("fixture"),
            )
            .unwrap()
            .is_empty());
        let requests = client.0.borrow();
        let credential = Headers::from([("Authorization".into(), "Token fixture".into())]);
        let empty = Headers::new();
        assert_eq!(
            *requests,
            [
                ("https://api.test/manifest.json".into(), credential.clone()),
                ("https://storage.test/outside".into(), empty.clone()),
                ("https://api.test/local".into(), credential.clone()),
                ("https://api.test/redirect".into(), credential),
                ("https://storage.test/redirected".into(), empty),
            ]
        );
    }
}
