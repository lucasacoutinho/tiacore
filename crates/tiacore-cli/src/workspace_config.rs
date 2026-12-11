use std::{
    collections::HashMap,
    fs::File,
    io::{BufRead, BufReader, Seek, Write},
    path::Path,
    process::{Child, ChildStdin, Stdio},
    sync::{
        atomic::{AtomicU64, Ordering},
        mpsc, Arc, Mutex,
    },
    thread::{self, JoinHandle},
};

use serde::Deserialize;
use serde_json::{json, Value};
use tiacore_wire::TiaError;

use crate::{
    io::{invalid, io_error, path_text},
    process::spawn_error,
    CliIo,
};

const LOADER: &str = include_str!("workspace_config.mjs");
type Reply = mpsc::Sender<Result<Value, TiaError>>;
type Pending = Arc<Mutex<Option<HashMap<u64, Reply>>>>;

#[derive(Deserialize)]
#[serde(untagged)]
enum Event {
    Output {
        stdout: String,
    },
    Response {
        id: u64,
        error: Option<String>,
        #[serde(default)]
        result: Value,
    },
}

/// Keeps the imported module alive so concurrent runner lanes share its state.
pub(crate) struct WorkspaceConfig {
    child: Child,
    requests: Option<Mutex<ChildStdin>>,
    pending: Pending,
    next: AtomicU64,
    stdout: Arc<Mutex<File>>,
    stderr: File,
    reader: Option<JoinHandle<()>>,
}

impl WorkspaceConfig {
    pub(crate) fn start(
        config: &Path,
        display: &str,
        io: &CliIo<'_>,
    ) -> Result<(Self, Value), TiaError> {
        let stdout = Arc::new(Mutex::new(tempfile::tempfile().map_err(io_error)?));
        let stderr = tempfile::tempfile().map_err(io_error)?;
        let mut command = io.command("node", &io.cwd);
        #[cfg(unix)]
        {
            use std::os::unix::process::CommandExt;
            command.process_group(0);
        }
        let mut child = command
            .args([
                "--input-type=module",
                "-e",
                LOADER,
                "--",
                path_text(config)?,
                display,
            ])
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(stderr.try_clone().map_err(io_error)?)
            .spawn()
            .map_err(|error| spawn_error("node", error))?;
        drop(command);
        let reader = BufReader::new(child.stdout.take().expect("piped workspace responses"));
        let requests = child.stdin.take().expect("piped workspace requests");
        let (send, receive) = mpsc::channel();
        let pending = Arc::new(Mutex::new(Some(HashMap::from([(0, send)]))));
        let mut loader = Self {
            child,
            requests: Some(Mutex::new(requests)),
            pending,
            next: AtomicU64::new(1),
            stdout,
            stderr,
            reader: None,
        };
        let pending = Arc::clone(&loader.pending);
        let stdout = Arc::clone(&loader.stdout);
        loader.reader = Some(
            thread::Builder::new()
                .spawn(move || {
                    read_responses(reader, &pending, &stdout);
                })
                .map_err(io_error)?,
        );
        let result = receive
            .recv()
            .map_err(|_| invalid("TIA workspace config exited before returning a result"))??;
        Ok((loader, result))
    }

    pub(crate) fn run_lane(&self, lane: &str) -> Result<Value, TiaError> {
        let id = self.next.fetch_add(1, Ordering::Relaxed);
        let (send, receive) = mpsc::channel();
        let disconnected = || invalid("TIA workspace config exited before returning a lane result");
        self.pending
            .lock()
            .unwrap()
            .as_mut()
            .ok_or_else(disconnected)?
            .insert(id, send);
        let sent = {
            let mut requests = self
                .requests
                .as_ref()
                .expect("workspace open")
                .lock()
                .unwrap();
            writeln!(requests, "{}", json!({"id": id, "lane": lane}))
        };
        if let Err(error) = sent {
            if let Some(pending) = self.pending.lock().unwrap().as_mut() {
                pending.remove(&id);
            }
            return Err(io_error(error));
        }
        receive.recv().map_err(|_| disconnected())?
    }

    pub(crate) fn finish(mut self, io: &mut CliIo<'_>) -> Result<(), TiaError> {
        self.stop();
        let mut stdout = self.stdout.lock().unwrap();
        stdout.rewind().map_err(io_error)?;
        std::io::copy(&mut *stdout, io.stdout).map_err(io_error)?;
        self.stderr.rewind().map_err(io_error)?;
        std::io::copy(&mut self.stderr, io.stderr).map_err(io_error)?;
        Ok(())
    }

    fn stop(&mut self) {
        self.requests.take();
        // Configs can leave timers open. The protocol has already returned a
        // result when we reach here, so they need not keep the CLI alive.
        #[cfg(unix)]
        crate::process::stop_process_group(&self.child);
        #[cfg(not(unix))]
        let _ = self.child.kill();
        let _ = self.child.wait();
        if let Some(reader) = self.reader.take() {
            let _ = reader.join();
        }
    }
}

impl Drop for WorkspaceConfig {
    fn drop(&mut self) {
        if self.requests.is_some() {
            self.stop();
        }
    }
}

fn read_responses(reader: impl BufRead, pending: &Pending, stdout: &Mutex<File>) {
    for line in reader.lines() {
        let Ok(line) = line else { break };
        match serde_json::from_str(&line) {
            Ok(Event::Output { stdout: text }) => {
                let _ = stdout.lock().unwrap().write_all(text.as_bytes());
            }
            Ok(Event::Response { id, error, result }) => {
                if let Some(reply) = pending
                    .lock()
                    .unwrap()
                    .as_mut()
                    .and_then(|pending| pending.remove(&id))
                {
                    let _ = reply.send(error.map_or(Ok(result), |error| Err(invalid(error))));
                }
            }
            Err(_) => break,
        }
    }
    pending.lock().unwrap().take();
}
