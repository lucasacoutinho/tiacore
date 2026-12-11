//! Local HTTP snapshots and the Effect devtools WebSocket protocol.

mod protocol;

use std::io::{self, Cursor, Read, Write};
use std::net::{Ipv4Addr, Shutdown, SocketAddr, TcpListener, TcpStream, ToSocketAddrs};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use std::thread::{self, JoinHandle};
use std::time::{Duration, Instant};

use tiacore_wire::TiaError;
use tungstenite::protocol::WebSocketConfig;
use tungstenite::{accept_with_config, client_tls_with_config, Error, Message, WebSocket};
use url::Url;

use crate::metrics::MetricsRegistry;
use crate::span_book::{FinishedSpan, SpanBook};

const LOCALHOST: Ipv4Addr = Ipv4Addr::LOCALHOST;
const POLL: Duration = Duration::from_millis(25);
const HTTP_TIMEOUT: Duration = Duration::from_secs(2);
const MAX_HEADER: usize = 16 * 1024;
const MAX_MESSAGE: usize = 2 * 1024 * 1024;
const MAX_CLIENTS: usize = 32;
const MIN_ASK_GAP: Duration = Duration::from_millis(250);

pub const DEFAULT_DEVTOOLS_PORT: u16 = 34_437;

pub struct DevtoolsServerOptions {
    pub port: u16,
    pub book: SpanBook,
    pub metrics: MetricsRegistry,
    pub metrics_interval: Duration,
}

impl DevtoolsServerOptions {
    pub fn new(port: u16, book: SpanBook, metrics: MetricsRegistry) -> Self {
        Self {
            port,
            book,
            metrics,
            metrics_interval: Duration::from_secs(2),
        }
    }
}

/// Owns the listener and its connection workers. Closing wakes and joins them.
pub struct DevtoolsServer {
    address: SocketAddr,
    worker: Option<JoinHandle<()>>,
    stop: Arc<AtomicBool>,
}

impl DevtoolsServer {
    pub fn start(options: DevtoolsServerOptions) -> Result<Self, TiaError> {
        let failure = |error| TiaError::Io {
            message: format!("cannot listen on {LOCALHOST}:{}: {error}", options.port),
        };
        let listener = TcpListener::bind((LOCALHOST, options.port)).map_err(failure)?;
        let address = listener.local_addr().map_err(failure)?;
        listener.set_nonblocking(true).map_err(failure)?;
        let stop = Arc::new(AtomicBool::new(false));
        let shutdown = stop.clone();
        let worker = thread::Builder::new()
            .name("tiacore-devtools".into())
            .spawn(move || serve(listener, &options, shutdown))
            .map_err(|error| TiaError::Io {
                message: format!("cannot start devtools on {address}: {error}"),
            })?;
        Ok(Self {
            address,
            worker: Some(worker),
            stop,
        })
    }

    pub fn address(&self) -> SocketAddr {
        self.address
    }

    pub fn port(&self) -> u16 {
        self.address.port()
    }

    pub fn websocket_url(&self) -> String {
        format!("ws://{}", self.address)
    }

    pub fn close(&mut self) {
        if let Some(worker) = self.worker.take() {
            self.stop.store(true, Ordering::Relaxed);
            worker.thread().unpark();
            let _ = worker.join();
        }
    }
}

impl Drop for DevtoolsServer {
    fn drop(&mut self) {
        self.close();
    }
}

struct Connection {
    socket: TcpStream,
    worker: JoinHandle<()>,
}

fn serve(listener: TcpListener, options: &DevtoolsServerOptions, stop: Arc<AtomicBool>) {
    let mut connections: Vec<Connection> = Vec::new();
    while !stop.load(Ordering::Relaxed) {
        let mut index = 0;
        while index < connections.len() {
            if connections[index].worker.is_finished() {
                let _ = connections.swap_remove(index).worker.join();
            } else {
                index += 1;
            }
        }
        match listener.accept() {
            Ok((socket, _)) if connections.len() < MAX_CLIENTS => {
                if let Ok(control) = socket.try_clone() {
                    let book = options.book.clone();
                    let metrics = options.metrics.clone();
                    let interval = options.metrics_interval.max(POLL);
                    let client_stop = stop.clone();
                    if let Ok(worker) = thread::Builder::new()
                        .name("tiacore-devtools-client".into())
                        .spawn(move || handle(socket, &book, &metrics, interval, client_stop))
                    {
                        connections.push(Connection {
                            socket: control,
                            worker,
                        });
                    }
                }
            }
            Ok(_) => {}
            Err(error) if error.kind() == io::ErrorKind::WouldBlock => thread::park_timeout(POLL),
            Err(error) if error.kind() == io::ErrorKind::Interrupted => {}
            Err(_) => break,
        }
    }
    drop(listener);
    stop.store(true, Ordering::Relaxed);
    for connection in &connections {
        let _ = connection.socket.shutdown(Shutdown::Read);
    }
    for connection in connections {
        let _ = connection.worker.join();
    }
}

fn socket_config() -> WebSocketConfig {
    WebSocketConfig::default()
        .read_buffer_size(4096)
        .write_buffer_size(4096)
        .max_write_buffer_size(MAX_MESSAGE + 8192)
        .max_message_size(Some(MAX_MESSAGE))
        .max_frame_size(Some(MAX_MESSAGE))
}

fn handle(
    mut socket: TcpStream,
    book: &SpanBook,
    metrics: &MetricsRegistry,
    interval: Duration,
    stop: Arc<AtomicBool>,
) {
    if socket.set_nonblocking(false).is_err()
        || socket.set_write_timeout(Some(HTTP_TIMEOUT)).is_err()
    {
        return;
    }
    let Ok(prefix) = read_headers(&mut socket) else {
        return;
    };
    let mut headers = [httparse::EMPTY_HEADER; 64];
    let mut request = httparse::Request::new(&mut headers);
    if !request
        .parse(&prefix)
        .is_ok_and(|result| result.is_complete())
    {
        let _ = http_response(socket, "400 Bad Request", "text/plain", "Bad request\n");
        return;
    }

    if request.headers.iter().any(|header| {
        header.name.eq_ignore_ascii_case("upgrade")
            && header.value.eq_ignore_ascii_case(b"websocket")
    }) {
        let stream = BufferedSocket {
            socket,
            prefix: Cursor::new(prefix),
            stop: stop.clone(),
        };
        if let Ok(mut ws) = accept_with_config(stream, Some(socket_config()))
            && ws.get_mut().socket.set_read_timeout(Some(POLL)).is_ok()
        {
            let id = book.connect();
            websocket_loop(&mut ws, book, id, interval, &stop);
            book.disconnect(id);
            if stop.load(Ordering::Relaxed) {
                let _ = ws.close(None);
            }
            let _ = ws.flush();
        }
        return;
    }

    let (status, content_type, body) = if request.method != Some("GET") {
        (
            "405 Method Not Allowed",
            "text/plain",
            "Expected GET\n".into(),
        )
    } else {
        match request.path.and_then(|path| path.split('?').next()) {
            Some("/metrics") => (
                "200 OK",
                "text/plain; version=0.0.4; charset=utf-8",
                metrics.render_prometheus(),
            ),
            Some("/spans") => json_response(book.snapshot_json()),
            Some("/summary") => json_response(serde_json::to_string(&book.summary())),
            _ => ("404 Not Found", "text/plain", "Not found\n".into()),
        }
    };
    let _ = http_response(socket, status, content_type, &body);
}

fn json_response(body: serde_json::Result<String>) -> (&'static str, &'static str, String) {
    match body {
        Ok(body) => ("200 OK", "application/json", body),
        Err(_) => (
            "500 Internal Server Error",
            "text/plain",
            "Snapshot unavailable\n".into(),
        ),
    }
}

fn read_headers(socket: &mut TcpStream) -> io::Result<Vec<u8>> {
    let start = Instant::now();
    let mut bytes = Vec::new();
    let mut chunk = [0; 4096];
    while bytes.len() < MAX_HEADER {
        socket.set_read_timeout(Some(time_left(start, HTTP_TIMEOUT)?))?;
        let limit = chunk.len().min(MAX_HEADER - bytes.len());
        let count = socket.read(&mut chunk[..limit])?;
        if count == 0 {
            break;
        }
        let scan_from = bytes.len().saturating_sub(3);
        bytes.extend_from_slice(&chunk[..count]);
        if bytes[scan_from..]
            .windows(4)
            .any(|window| window == b"\r\n\r\n")
        {
            return Ok(bytes);
        }
    }
    Err(io::Error::new(
        io::ErrorKind::InvalidData,
        "incomplete HTTP headers",
    ))
}

fn http_response(
    socket: TcpStream,
    status: &str,
    content_type: &str,
    body: &str,
) -> io::Result<()> {
    let mut socket = TimedSocket {
        socket,
        start: Instant::now(),
        timeout: HTTP_TIMEOUT,
    };
    write!(socket, "HTTP/1.1 {status}\r\nContent-Type: {content_type}\r\nContent-Length: {}\r\nConnection: close\r\n\r\n", body.len())?;
    socket.write_all(body.as_bytes())
}

struct BufferedSocket {
    socket: TcpStream,
    prefix: Cursor<Vec<u8>>,
    stop: Arc<AtomicBool>,
}

impl Read for BufferedSocket {
    fn read(&mut self, buffer: &mut [u8]) -> io::Result<usize> {
        if self.stop.load(Ordering::Relaxed) {
            return Err(io::ErrorKind::WouldBlock.into());
        }
        let result = match self.prefix.read(buffer)? {
            0 => self.socket.read(buffer),
            count => Ok(count),
        };
        if self.stop.load(Ordering::Relaxed) {
            return Err(io::ErrorKind::WouldBlock.into());
        }
        result
    }
}

impl Write for BufferedSocket {
    fn write(&mut self, buffer: &[u8]) -> io::Result<usize> {
        self.socket.write(buffer)
    }

    fn flush(&mut self) -> io::Result<()> {
        self.socket.flush()
    }
}

fn websocket_loop(
    ws: &mut WebSocket<BufferedSocket>,
    book: &SpanBook,
    client: u64,
    interval: Duration,
    stop: &AtomicBool,
) {
    let mut last_ask = Instant::now();
    if ws.send(Message::text(protocol::METRICS_REQUEST)).is_err() {
        return;
    }
    let mut pending = Vec::new();
    while !stop.load(Ordering::Relaxed) {
        let message = ws.read();
        let action = match &message {
            Ok(Message::Text(text)) => receive(&mut pending, text.as_bytes(), ws, book, client),
            Ok(Message::Binary(bytes)) => receive(&mut pending, bytes, ws, book, client),
            Ok(Message::Close(_)) => return,
            Ok(Message::Ping(_)) => {
                if ws.flush().is_err() {
                    return;
                }
                false
            }
            Ok(_) => false,
            Err(Error::Io(error))
                if matches!(
                    error.kind(),
                    io::ErrorKind::TimedOut | io::ErrorKind::WouldBlock
                ) =>
            {
                false
            }
            Err(_) => return,
        };
        if last_ask.elapsed() >= interval || (action && last_ask.elapsed() >= MIN_ASK_GAP) {
            if ws.send(Message::text(protocol::METRICS_REQUEST)).is_err() {
                return;
            }
            last_ask = Instant::now();
        }
    }
}

fn receive(
    pending: &mut Vec<u8>,
    chunk: &[u8],
    ws: &mut WebSocket<BufferedSocket>,
    book: &SpanBook,
    client: u64,
) -> bool {
    if pending.len().saturating_add(chunk.len()) > MAX_MESSAGE {
        pending.clear();
        return false;
    }
    pending.extend_from_slice(chunk);
    let mut ended = false;
    let mut consumed = 0;
    for line in pending.split_inclusive(|byte| *byte == b'\n') {
        let request = serde_json::from_slice::<protocol::Request>(line);
        if line.ends_with(b"\n") || request.is_ok() {
            consumed += line.len();
        }
        match request.map(|request| request.apply(book, client)) {
            Ok(protocol::Action::Pong) => {
                let _ = ws.send(Message::text(protocol::PONG));
            }
            Ok(protocol::Action::SpanEnded) => ended = true,
            _ => {}
        }
    }
    pending.drain(..consumed);
    ended
}

fn websocket_url(value: &str) -> Option<Url> {
    let mut url = Url::parse(value).ok()?;
    if !matches!(url.scheme(), "ws" | "wss") || !url.has_host() {
        return None;
    }
    url.set_fragment(None);
    Some(url)
}

fn connect(url: &Url, start: Instant, timeout: Duration) -> io::Result<TcpStream> {
    let Some(host) = url.host_str() else {
        return Err(io::ErrorKind::InvalidInput.into());
    };
    let default_port = if url.scheme() == "wss" { 443 } else { 80 };
    let target = (
        host.trim_matches(['[', ']']),
        url.port().unwrap_or(default_port),
    );
    let mut failure = io::Error::from(io::ErrorKind::AddrNotAvailable);
    for address in target.to_socket_addrs()? {
        match TcpStream::connect_timeout(&address, time_left(start, timeout)?) {
            Ok(socket) => return Ok(socket),
            Err(error) => failure = error,
        }
    }
    Err(failure)
}

/// Checks for a TCP listener at a ws:// or wss:// address.
pub fn server_reachable(url: &str, timeout: Duration) -> bool {
    websocket_url(url).is_some_and(|url| connect(&url, Instant::now(), timeout).is_ok())
}

/// Checks that the peer accepts a WebSocket handshake.
pub fn probe_websocket(url: &str, timeout: Duration) -> bool {
    send_telemetry(url, std::iter::empty(), None, timeout)
}

pub(crate) fn send_telemetry<'a>(
    url: &str,
    spans: impl IntoIterator<Item = &'a FinishedSpan>,
    metrics: Option<serde_json::Value>,
    timeout: Duration,
) -> bool {
    let Some(url) = websocket_url(url) else {
        return false;
    };
    let start = Instant::now();
    let Ok(socket) = connect(&url, start, timeout) else {
        return false;
    };
    let stream = TimedSocket {
        socket,
        start,
        timeout,
    };
    let Ok((mut ws, _)) = client_tls_with_config(url.as_str(), stream, Some(socket_config()), None)
    else {
        return false;
    };
    let messages = spans.into_iter().map(protocol::encode_span).chain(metrics);
    for message in messages {
        let text = message.to_string() + "\n";
        if text.len() <= MAX_MESSAGE && ws.send(Message::text(text)).is_err() {
            return false;
        }
    }
    if ws.close(None).is_err() {
        return false;
    }
    while let Ok(message) = ws.read() {
        if message.is_close() {
            let _ = ws.flush();
            break;
        }
    }
    true
}

struct TimedSocket {
    socket: TcpStream,
    start: Instant,
    timeout: Duration,
}

impl Read for TimedSocket {
    fn read(&mut self, buffer: &mut [u8]) -> io::Result<usize> {
        self.socket
            .set_read_timeout(Some(time_left(self.start, self.timeout)?))?;
        self.socket.read(buffer)
    }
}

impl Write for TimedSocket {
    fn write(&mut self, buffer: &[u8]) -> io::Result<usize> {
        self.socket
            .set_write_timeout(Some(time_left(self.start, self.timeout)?))?;
        self.socket.write(buffer)
    }

    fn flush(&mut self) -> io::Result<()> {
        self.socket.flush()
    }
}

fn time_left(start: Instant, timeout: Duration) -> io::Result<Duration> {
    timeout
        .checked_sub(start.elapsed())
        .filter(|time| !time.is_zero())
        .ok_or_else(|| io::ErrorKind::TimedOut.into())
}
