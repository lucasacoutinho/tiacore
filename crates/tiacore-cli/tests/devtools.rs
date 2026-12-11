mod common;

use std::{
    io::{BufRead, BufReader, Read, Write},
    net::{TcpListener, TcpStream},
    time::Duration,
};

use common::{binary, invoke_with, root};
use serde_json::Value;

#[test]
fn reports_bad_devtools_ports_and_intervals() {
    let root = root();
    for (args, message) in [
        (
            ["devtools", "--port", "70000"],
            "--port must be between 0 and 65535, got 70000\n",
        ),
        (
            ["devtools", "--port", "-1"],
            "--port must be between 0 and 65535, got -1\n",
        ),
        (
            ["devtools", "--interval", "49"],
            "--interval must be at least 50, got 49\n",
        ),
    ] {
        let failed = binary(root.path(), &args);
        assert_eq!(failed.code, 1);
        assert!(failed.stdout.is_empty());
        assert_eq!(failed.stderr, message);
    }
}

#[test]
fn an_unavailable_devtools_server_is_reported_to_injected_stderr() {
    let root = root();
    let socket = TcpListener::bind("127.0.0.1:0").unwrap();
    let address = socket.local_addr().unwrap();
    drop(socket);
    let result = invoke_with(root.path(), &["doctor", "--json"], |io| {
        io.env.insert(
            "TIACORE_DEVTOOLS_URL".into(),
            format!("ws://{address}").into(),
        );
    });
    assert_eq!(result.code, 0);
    assert!(result
        .stderr
        .contains(&format!("no devtools server at ws://{address}")));
    assert_eq!(result.json()["ok"], true);
}

#[test]
fn sends_one_otlp_request_per_signal_and_redacts_credentials_in_doctor() {
    let root = root();
    let collector = TcpListener::bind("127.0.0.1:0").unwrap();
    let address = collector.local_addr().unwrap();
    collector.set_nonblocking(true).unwrap();
    let requests = std::thread::spawn(move || {
        let started = std::time::Instant::now();
        let mut bodies = Vec::new();
        while bodies.len() < 2 {
            match collector.accept() {
                Ok((mut stream, _)) => {
                    stream
                        .set_read_timeout(Some(Duration::from_secs(3)))
                        .unwrap();
                    let mut reader = BufReader::new(&mut stream);
                    let mut request = String::new();
                    reader.read_line(&mut request).unwrap();
                    let path = request.split_whitespace().nth(1).unwrap().to_owned();
                    let mut length = 0;
                    let mut authorized = false;
                    loop {
                        let mut line = String::new();
                        reader.read_line(&mut line).unwrap();
                        if line.trim().is_empty() {
                            break;
                        }
                        let lower = line.to_ascii_lowercase();
                        if let Some(value) = lower.strip_prefix("content-length:") {
                            length = value.trim().parse().unwrap();
                        }
                        authorized |= lower.trim() == "authorization: bearer secret";
                    }
                    let mut body = vec![0; length];
                    reader.read_exact(&mut body).unwrap();
                    let payload: Value = serde_json::from_slice(&body).unwrap();
                    bodies.push((path, authorized, payload));
                    stream
                        .write_all(
                            b"HTTP/1.1 200 OK\r\nContent-Length: 2\r\nConnection: close\r\n\r\n{}",
                        )
                        .unwrap();
                }
                Err(error) if error.kind() == std::io::ErrorKind::WouldBlock => {
                    assert!(
                        started.elapsed() < Duration::from_secs(10),
                        "requests: {bodies:?}"
                    );
                    std::thread::sleep(Duration::from_millis(10));
                }
                Err(error) => panic!("{error}"),
            }
        }
        bodies
    });
    let result = invoke_with(root.path(), &["doctor", "--json"], |io| {
        io.env.insert(
            "TIACORE_OTLP_ENDPOINT".into(),
            format!("http://{address}/otel").into(),
        );
        io.env.insert(
            "TIACORE_OTLP_HEADERS".into(),
            "authorization=Bearer%20secret,x-tenant=a".into(),
        );
    });
    let requests = requests.join().unwrap();
    result.ok();
    assert_eq!(requests[0].0, "/otel/v1/traces");
    assert_eq!(requests[1].0, "/otel/v1/metrics");
    assert!(requests.iter().all(|(_, authorized, _)| *authorized));
    assert!(requests[0].2.to_string().contains("tia.cli.doctor"));
    assert!(requests[1].2.to_string().contains("tia_runs_total"));
    assert!(result.stdout.contains("otlpHeaders=authorization x-tenant"));
    assert!(!result.stdout.contains("secret"));
}

#[cfg(unix)]
#[test]
fn live_devtools_serves_http_receives_cli_spans_and_stops_on_sigint() {
    use std::{
        fs,
        net::Shutdown,
        process::{Child, Stdio},
        time::Instant,
    };

    struct Server(Child);
    impl Drop for Server {
        fn drop(&mut self) {
            let _ = self.0.kill();
            let _ = self.0.wait();
        }
    }
    fn until<T>(mut check: impl FnMut() -> Option<T>) -> T {
        let start = Instant::now();
        loop {
            if let Some(value) = check() {
                return value;
            }
            assert!(
                start.elapsed() < Duration::from_secs(10),
                "server did not reach the expected state"
            );
            std::thread::sleep(Duration::from_millis(20));
        }
    }

    let root = root();
    let log = root.path().join("devtools.log");
    let mut server = Server(
        common::command(root.path())
            .args(["devtools", "--port", "0", "--interval", "50"])
            .stdin(Stdio::null())
            .stdout(fs::File::create(&log).unwrap())
            .spawn()
            .unwrap(),
    );
    let port = until(|| {
        let text = fs::read_to_string(&log).unwrap();
        text.split_once("tiacore devtools ws://localhost:")?
            .1
            .split_whitespace()
            .next()?
            .parse::<u16>()
            .ok()
    });
    let second = binary(root.path(), &["devtools", "--port", &port.to_string()]);
    assert_eq!(second.code, 1);
    assert!(second
        .stderr
        .contains(&format!("cannot listen on localhost:{port}")));

    let client = common::command(root.path())
        .args(["doctor", "--json", "--perf"])
        .env("TIACORE_DEVTOOLS", format!("ws://localhost:{port}"))
        .output()
        .unwrap();
    assert!(
        client.status.success(),
        "{}",
        String::from_utf8_lossy(&client.stderr)
    );
    assert!(client.stderr.is_empty());
    let mut http = TcpStream::connect(("127.0.0.1", port)).unwrap();
    http.set_read_timeout(Some(Duration::from_secs(3))).unwrap();
    http.write_all(b"GET /summary HTTP/1.1\r\nHost: localhost\r\nConnection: close\r\n\r\n")
        .unwrap();
    http.shutdown(Shutdown::Write).unwrap();
    let mut text = String::new();
    http.read_to_string(&mut text).unwrap();
    assert!(text.starts_with("HTTP/1.1 200"), "{text}");
    let summary: Value = serde_json::from_str(text.split_once("\r\n\r\n").unwrap().1).unwrap();
    assert_eq!(summary["connections"], 1);
    for name in ["tia.cli.doctor", "tia.prepare", "tia.commit"] {
        assert!(
            summary["names"]
                .as_array()
                .unwrap()
                .iter()
                .any(|row| row["name"] == name),
            "{summary}"
        );
    }

    rustix::process::kill_process(
        rustix::process::Pid::from_child(&server.0),
        rustix::process::Signal::INT,
    )
    .unwrap();
    assert!(until(|| server.0.try_wait().unwrap()).success());
    let log = fs::read_to_string(log).unwrap();
    assert!(log.contains("Slowest spans"));
    assert!(log.contains("Time by span name"));
    assert!(log.contains("clients 0/1"), "{log}");
}
