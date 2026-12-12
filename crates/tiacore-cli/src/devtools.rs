use std::{
    sync::atomic::Ordering,
    thread,
    time::{Duration, Instant},
};

use tiacore_observe::{
    devtools_server::{DevtoolsServer, DevtoolsServerOptions, DEFAULT_DEVTOOLS_PORT},
    metrics::MetricsRegistry,
    span_book::SpanBook,
    span_render::{render_summary, RenderOptions},
};
use tiacore_wire::TiaError;

use crate::{
    dispatch::Invocation,
    io::{invalid, io_error},
    CliIo,
};

pub(crate) fn run(args: &Invocation, io: &mut CliIo<'_>) -> Result<(), TiaError> {
    let port = args
        .number("port")
        .unwrap_or(f64::from(DEFAULT_DEVTOOLS_PORT));
    if !(0.0..=65535.0).contains(&port) {
        return Err(invalid(format!(
            "--port must be between 0 and 65535, got {port}"
        )));
    }
    let interval = args.number("interval").unwrap_or(1000.0);
    if interval < 50.0 {
        return Err(invalid(format!(
            "--interval must be at least 50, got {interval}"
        )));
    }
    let host = args.get("host").unwrap_or("localhost");
    if !matches!(host, "localhost" | "127.0.0.1") {
        return Err(invalid(format!(
            "cannot listen on {host}:{port}: choose localhost or 127.0.0.1"
        )));
    }
    if io.standalone {
        let stop = io.stop.clone();
        ctrlc::set_handler(move || stop.store(true, Ordering::Relaxed))
            .map_err(|error| io_error(format!("cannot listen for shutdown signals: {error}")))?;
    }
    let book = SpanBook::default();
    let mut server = DevtoolsServer::start(DevtoolsServerOptions::new(
        port as u16,
        book.clone(),
        MetricsRegistry::default(),
    ))
    .map_err(|error| {
        io_error(error.to_string().replacen(
            "cannot listen on 127.0.0.1:",
            &format!("cannot listen on {host}:"),
            1,
        ))
    })?;
    let address = format!("ws://{host}:{}", server.port());
    let title = format!("tiacore devtools {address}");
    let footer = format!("Send spans here with TIACORE_DEVTOOLS={address}. Press Ctrl-C to stop.");
    let render = || {
        render_summary(
            &book.summary(),
            RenderOptions {
                footer: Some(&footer),
                ..RenderOptions::new(&title)
            },
        )
    };
    let mut last = String::new();
    let interval = Duration::from_millis(interval as u64);
    while !io.stop.load(Ordering::Relaxed) {
        let frame = render();
        if frame != last {
            draw(io, &frame)?;
            last = frame;
        }
        let start = Instant::now();
        while let Some(remaining) = interval.checked_sub(start.elapsed()) {
            if io.stop.load(Ordering::Relaxed) {
                break;
            }
            thread::sleep(remaining.min(Duration::from_millis(50)));
        }
    }
    server.close();
    draw(io, &render())
}

fn draw(io: &mut CliIo<'_>, frame: &str) -> Result<(), TiaError> {
    let prefix = if io.stdout_is_terminal {
        "\x1b[2J\x1b[H"
    } else {
        "\n"
    };
    write!(io.stdout, "{prefix}{frame}").map_err(io_error)?;
    io.stdout.flush().map_err(io_error)
}
