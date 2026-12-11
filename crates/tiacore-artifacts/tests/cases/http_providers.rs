use std::{
    cell::{Cell, RefCell},
    collections::VecDeque,
    io::{self, BufRead, BufReader, Cursor, Read, Write},
    net::TcpListener,
    rc::Rc,
    thread,
    time::Duration,
};

use serde_json::{json, Value};
use tiacore_artifacts::{
    archive::write_artifact_archive,
    github_actions::{GitHubActionsArtifactProvider, TiaGitHubActionsOptions},
    gitlab_ci::{GitLabCiArtifactProvider, TiaGitLabCiOptions},
    http::{
        get_bytes, Headers, HttpClient, HttpError, HttpResponse, UreqHttpClient, MAX_LISTING_BYTES,
        MAX_REDIRECTS, REQUEST_TIMEOUT_MS,
    },
    http_manifest::{HttpManifestArtifactProvider, TiaHttpManifestOptions},
    portable_graph::portable_graph_bytes,
    restore::{ArtifactProvider, ArtifactProviderContext},
};
use tiacore_wire::{artifacts::TiaArtifactId, canonical::sha256_hex};
use url::Url;

use crate::common::graph;

struct Request {
    url: String,
    headers: Headers,
    remaining: Duration,
}

#[derive(Default)]
struct MockHttp {
    responses: RefCell<VecDeque<Result<HttpResponse, HttpError>>>,
    requests: RefCell<Vec<Request>>,
}

impl MockHttp {
    fn new(responses: impl IntoIterator<Item = HttpResponse>) -> Self {
        Self {
            responses: RefCell::new(responses.into_iter().map(Ok).collect()),
            ..Default::default()
        }
    }

    fn urls(&self) -> Vec<String> {
        self.requests
            .borrow()
            .iter()
            .map(|request| request.url.clone())
            .collect()
    }
}

impl HttpClient for MockHttp {
    fn get(
        &self,
        url: &Url,
        headers: &Headers,
        remaining: Duration,
    ) -> Result<HttpResponse, HttpError> {
        self.requests.borrow_mut().push(Request {
            url: url.to_string(),
            headers: headers.clone(),
            remaining,
        });
        self.responses
            .borrow_mut()
            .pop_front()
            .expect("unexpected HTTP request")
    }
}

fn bytes(body: impl Into<Vec<u8>>) -> HttpResponse {
    HttpResponse {
        status: 200,
        location: None,
        content_length: None,
        body: Some(Box::new(Cursor::new(body.into()))),
    }
}

fn listing(document: Value) -> HttpResponse {
    bytes(serde_json::to_vec(&document).unwrap())
}

fn redirect(status: u16, target: &str) -> HttpResponse {
    HttpResponse {
        status,
        location: Some(target.into()),
        content_length: None,
        body: None,
    }
}

#[test]
fn redirect_strips_every_caller_header_and_keeps_them_stripped_on_return() {
    let client = MockHttp::new([
        redirect(301, "/same"),
        redirect(302, "https://storage.test/temporary"),
        redirect(303, "https://api.test/return"),
        redirect(307, "/another"),
        redirect(308, "/final"),
        bytes(b"download"),
    ]);
    let headers = Headers::from([
        ("Authorization".into(), "Bearer example".into()),
        ("JOB-TOKEN".into(), "example".into()),
        ("X-Custom".into(), "also stripped".into()),
    ]);
    assert_eq!(
        get_bytes(&client, "https://api.test/start", &headers, 8)
            .unwrap()
            .unwrap(),
        b"download"
    );
    let requests = client.requests.borrow();
    assert_eq!(requests[0].headers, headers);
    assert_eq!(requests[1].headers, headers);
    assert!(requests[2..]
        .iter()
        .all(|request| request.headers.is_empty()));
    assert!(requests
        .windows(2)
        .all(|hops| hops[0].remaining >= hops[1].remaining));
    assert!(requests[0].remaining <= Duration::from_millis(REQUEST_TIMEOUT_MS));
    assert_eq!(requests.last().unwrap().url, "https://api.test/final");
}

#[test]
fn redirect_and_transport_failures_have_fixed_messages() {
    let client = MockHttp::new((0..=MAX_REDIRECTS).map(|_| redirect(302, "/again?token=opaque")));
    let headers = Headers::from([("JOB-TOKEN".into(), "opaque".into())]);
    assert_eq!(
        get_bytes(&client, "https://api.test/start", &headers, 8)
            .unwrap_err()
            .to_string(),
        "TIA artifact request failed"
    );
    assert_eq!(client.requests.borrow().len(), MAX_REDIRECTS + 1);
    for (error, reason) in [
        (HttpError::Failed, "TIA artifact request failed"),
        (HttpError::TimedOut, "TIA artifact request timed out"),
    ] {
        let client = MockHttp::default();
        client.responses.borrow_mut().push_back(Err(error));
        assert_eq!(
            get_bytes(&client, "https://api.test/start", &headers, 8)
                .unwrap_err()
                .to_string(),
            reason
        );
    }
    for target in [
        "file:///tmp/invalid",
        "https://secret@api.test/private",
        "http://[",
    ] {
        let client = MockHttp::new([redirect(302, target)]);
        assert!(get_bytes(&client, "https://api.test/start", &headers, 8)
            .unwrap()
            .is_none());
        assert_eq!(client.requests.borrow().len(), 1);
    }
}

#[test]
fn response_body_reads_stop_at_the_limit_and_redirect_bodies_are_discarded() {
    struct Body(Rc<Cell<usize>>);
    impl Read for Body {
        fn read(&mut self, buffer: &mut [u8]) -> io::Result<usize> {
            buffer.fill(b'x');
            self.0.set(self.0.get() + buffer.len());
            Ok(buffer.len())
        }
    }
    let reads = Rc::new(Cell::new(0));
    let mut redirect = redirect(302, "/large");
    redirect.body = Some(Box::new(Body(reads.clone())));
    let mut advertised = bytes(b"");
    advertised.content_length = Some(MAX_LISTING_BYTES + 1);
    advertised.body = Some(Box::new(Body(reads.clone())));
    let client = MockHttp::new([redirect, advertised]);
    assert!(get_bytes(
        &client,
        "https://api.test/start",
        &Headers::new(),
        MAX_LISTING_BYTES
    )
    .unwrap()
    .is_none());
    assert_eq!(reads.get(), 0);

    let streamed = HttpResponse {
        status: 200,
        location: None,
        content_length: None,
        body: Some(Box::new(Body(reads.clone()))),
    };
    let client = MockHttp::new([streamed]);
    assert!(get_bytes(
        &client,
        "https://api.test/streamed",
        &Headers::new(),
        MAX_LISTING_BYTES
    )
    .unwrap()
    .is_none());
    assert_eq!(reads.get() as u64, MAX_LISTING_BYTES + 1);
}

#[test]
fn ureq_exposes_redirect_responses_without_following_them() {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let url = Url::parse(&format!("http://{}/start", listener.local_addr().unwrap())).unwrap();
    let server = thread::spawn(move || {
        let (mut socket, _) = listener.accept().unwrap();
        socket
            .set_read_timeout(Some(Duration::from_secs(2)))
            .unwrap();
        let mut reader = BufReader::new(&socket);
        let mut line = String::new();
        reader.read_line(&mut line).unwrap();
        assert!(line.starts_with("GET /start "));
        loop {
            line.clear();
            if reader.read_line(&mut line).unwrap() == 0 || line == "\r\n" {
                break;
            }
        }
        socket.write_all(b"HTTP/1.1 302 Found\r\nLocation: /next\r\nContent-Length: 0\r\nConnection: close\r\n\r\n").unwrap();
    });
    let response = UreqHttpClient::default()
        .get(&url, &Headers::new(), Duration::from_secs(2))
        .unwrap();
    server.join().unwrap();
    assert_eq!(response.status, 302);
    assert_eq!(response.location.as_deref(), Some("/next"));
}

fn archive(fingerprint: &str) -> Vec<u8> {
    write_artifact_archive(&[(
        "graph.json",
        portable_graph_bytes(&graph(fingerprint), 4096).unwrap(),
    )])
    .unwrap()
}

fn context(fingerprint: &str) -> ArtifactProviderContext<'_> {
    ArtifactProviderContext {
        fingerprint,
        root: None,
        runner: None,
    }
}

#[test]
fn github_filters_glob_branch_expiry_and_size_then_downloads_newest_first() {
    let item = |id: i64, name: &str, branch: &str, expired: bool, size: u64| {
        json!({
            "id": id, "name": name, "created_at": format!("2026-08-{id:02}T00:00:00Z"),
            "archive_download_url": format!("https://api.test/download/{id}"), "expired": expired,
            "size_in_bytes": size, "workflow_run": {"head_branch": branch, "id": id * 10}
        })
    };
    let client = MockHttp::new([
        listing(json!({"artifacts": [
            item(1, "tiacore-one", "main", false, 10),
            item(2, "tiacore-two", "main", false, 10),
            item(3, "tiacore-three", "main", true, 10),
            item(4, "tiacore-four", "dev", false, 10),
            item(5, "tiacore-five", "main", false, 30 * 1024 * 1024),
            item(6, "other", "main", false, 10),
            item(7, "tiacore-seven", "main", false, 10),
            {"bad": true}
        ]})),
        bytes(archive("stale")),
        bytes(archive("gh")),
    ]);
    let provider = GitHubActionsArtifactProvider {
        options: TiaGitHubActionsOptions {
            api_url: Some("https://api.test/".into()),
            artifact_name: Some("tiacore-*".into()),
            branch: Some("main".into()),
            repository: Some("owner/repo".into()),
            max_artifacts: Some(2),
            token_env: Some("TIACORE_ARTIFACTS_TEST_MISSING_TOKEN".into()),
            ..Default::default()
        },
        client: &client,
    };
    let candidates = provider.load(context("gh")).unwrap();
    assert_eq!(candidates.len(), 1);
    assert_eq!(candidates[0].id, TiaArtifactId::Int(2));
    assert_eq!(candidates[0].group, Some(TiaArtifactId::Int(20)));
    assert_eq!(
        client.urls(),
        [
            "https://api.test/repos/owner/repo/actions/artifacts?per_page=100",
            "https://api.test/download/7",
            "https://api.test/download/2",
        ]
    );
    let requests = client.requests.borrow();
    assert_eq!(requests[0].headers["Accept"], "application/vnd.github+json");
    assert_eq!(requests[0].headers["X-GitHub-Api-Version"], "2022-11-28");
    assert!(!requests[0].headers.contains_key("Authorization"));
}

#[test]
fn github_exact_run_query_encodes_the_run_and_name() {
    let client = MockHttp::new([listing(json!({"artifacts": []}))]);
    let provider = GitHubActionsArtifactProvider {
        options: TiaGitHubActionsOptions {
            api_url: Some("https://api.test/".into()),
            artifact_name: Some("one two".into()),
            repository: Some("owner/repo".into()),
            run_id: Some(TiaArtifactId::Str("run/id".into())),
            token_env: Some("TIACORE_ARTIFACTS_TEST_MISSING_TOKEN".into()),
            ..Default::default()
        },
        client: &client,
    };
    assert!(provider.load(context("gh")).unwrap().is_empty());
    assert_eq!(client.urls(), ["https://api.test/repos/owner/repo/actions/runs/run%2Fid/artifacts?name=one%20two&per_page=100&direction=desc"]);
}

#[test]
fn gitlab_lists_successful_pipelines_and_filters_jobs_with_glob() {
    let job = |id, name, status, size| {
        json!({
            "id": id, "name": name, "status": status, "artifacts_file": {"filename": "artifacts.zip", "size": size}
        })
    };
    let client = MockHttp::new([
        listing(json!([{"id": 15, "status": "running"}, {"id": 16, "status": "success"}])),
        listing(json!([
            job(1, "artifact:linux", "success", 10),
            job(2, "unrelated", "success", 10),
            job(3, "artifact:win", "failed", 10),
            job(4, "artifact:big", "success", 27 * 1024 * 1024),
            {"id": 5, "name": "artifact:missing", "status": "success"}
        ])),
        bytes(archive("gl")),
    ]);
    let provider = GitLabCiArtifactProvider {
        options: TiaGitLabCiOptions {
            api_url: Some("https://gl.test/api/v4/".into()),
            project_id: Some(TiaArtifactId::Str("team/project".into())),
            branch: Some("a b".into()),
            max_pipelines: Some(0),
            job_name: Some("artifact:*".into()),
            token_env: Some("TIACORE_ARTIFACTS_TEST_MISSING_TOKEN".into()),
            ..Default::default()
        },
        client: &client,
    };
    let candidates = provider.load(context("gl")).unwrap();
    assert_eq!(candidates.len(), 1);
    assert_eq!(candidates[0].group, Some(TiaArtifactId::Int(16)));
    assert_eq!(candidates[0].id, TiaArtifactId::Int(1));
    assert_eq!(client.urls(), [
        "https://gl.test/api/v4/projects/team%2Fproject/pipelines?order_by=updated_at&per_page=1&sort=desc&status=success&ref=a+b",
        "https://gl.test/api/v4/projects/team%2Fproject/pipelines/16/jobs?scope%5B%5D=success&per_page=100",
        "https://gl.test/api/v4/projects/team%2Fproject/jobs/1/artifacts",
    ]);
}

#[test]
fn http_manifest_filters_identity_and_checks_archive_size_and_digest() {
    let archive = archive("manifest");
    let client = MockHttp::new([
        listing(json!({"version": 1, "artifacts": [
            {"id": 1, "url": "/other", "promoted": true, "fingerprint": "other"},
            {"id": 2, "url": "/runner", "promoted": true, "runner": "other"},
            {"id": 3, "url": "/ordinary", "promoted": false},
            {"id": 4, "url": "/size", "promoted": true, "size": archive.len() + 1},
            {"id": 5, "url": "/digest", "promoted": true, "sha256": "f".repeat(64)},
            {"id": 6, "url": "./right", "promoted": true, "group": "keepers", "size": archive.len(), "sha256": sha256_hex(&archive)}
        ]})),
        bytes(archive.clone()),
        bytes(archive.clone()),
        bytes(archive),
    ]);
    let provider = HttpManifestArtifactProvider {
        options: TiaHttpManifestOptions {
            url: "https://api.test/path/manifest.json".into(),
            name: Some("fixtures".into()),
            promoted_only: true,
            ..Default::default()
        },
        client: &client,
    };
    let candidates = provider.load(context("manifest")).unwrap();
    assert_eq!(provider.name(), "fixtures");
    assert_eq!(candidates.len(), 1);
    assert_eq!(candidates[0].id, TiaArtifactId::Int(6));
    assert_eq!(
        candidates[0].group,
        Some(TiaArtifactId::Str("keepers".into()))
    );
    assert_eq!(
        client.urls(),
        [
            "https://api.test/path/manifest.json",
            "https://api.test/size",
            "https://api.test/digest",
            "https://api.test/path/right",
        ]
    );
}
