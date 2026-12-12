use std::{
    io::{self, Read, Write},
    process::{Command, Stdio},
    sync::mpsc::{self, SyncSender},
    thread,
};

pub(super) const MAX_LINE: usize = 64 << 10;
const CHUNK: usize = 8192;

#[derive(Default)]
pub(super) struct Lines {
    line: Vec<u8>,
    overflow: bool,
}

impl Lines {
    pub(super) fn feed(&mut self, chunk: &[u8], mut read: impl FnMut(&[u8])) {
        let mut pieces = chunk.split(|&byte| byte == b'\n').peekable();
        while let Some(part) = pieces.next() {
            if !self.overflow && self.line.len() + part.len() <= MAX_LINE {
                self.line.extend_from_slice(part);
            } else {
                self.overflow = true;
            }
            if pieces.peek().is_some() {
                self.finish(&mut read);
            }
        }
    }

    pub(super) fn finish(&mut self, mut read: impl FnMut(&[u8])) {
        if !self.overflow {
            read(self.line.strip_suffix(b"\r").unwrap_or(&self.line));
        }
        self.line.clear();
        self.overflow = false;
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(super) enum Stream {
    Stdout,
    Stderr,
}

type OutputChunk = (Stream, io::Result<Vec<u8>>);

fn read_stream(mut pipe: impl Read, stream: Stream, sender: SyncSender<OutputChunk>) {
    let mut buffer = [0; CHUNK];
    loop {
        let chunk = match pipe.read(&mut buffer) {
            Ok(0) => return,
            Ok(len) => Ok(buffer[..len].to_vec()),
            Err(error) if error.kind() == io::ErrorKind::Interrupted => continue,
            Err(error) => {
                let _ = sender.send((stream, Err(error)));
                return;
            }
        };
        if sender.send((stream, chunk)).is_err() {
            return;
        }
    }
}

fn write_chunk(destination: &mut dyn Write, chunk: &[u8]) -> io::Result<()> {
    destination.write_all(chunk)?;
    destination.flush()
}

pub(super) fn forward(
    mut command: Command,
    stdout: &mut dyn Write,
    stderr: &mut dyn Write,
    mut record: impl FnMut(Stream, &[u8]),
) -> io::Result<i32> {
    let mut child = command
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()?;
    let out = child.stdout.take().expect("stdout is piped");
    let err = child.stderr.take().expect("stderr is piped");

    let forwarded = thread::scope(|scope| {
        let (sender, receiver) = mpsc::sync_channel(8);
        let out_sender = sender.clone();
        scope.spawn(move || read_stream(out, Stream::Stdout, out_sender));
        scope.spawn(move || read_stream(err, Stream::Stderr, sender));
        let mut out_lines = Lines::default();
        let mut err_lines = Lines::default();
        let forward = (|| -> io::Result<()> {
            for (stream, chunk) in &receiver {
                let chunk = chunk?;
                let lines = match stream {
                    Stream::Stdout => {
                        write_chunk(stdout, &chunk)?;
                        &mut out_lines
                    }
                    Stream::Stderr => {
                        write_chunk(stderr, &chunk)?;
                        &mut err_lines
                    }
                };
                lines.feed(&chunk, |line| record(stream, line));
            }
            out_lines.finish(|line| record(Stream::Stdout, line));
            err_lines.finish(|line| record(Stream::Stderr, line));
            Ok(())
        })();
        if forward.is_err() {
            let _ = child.kill();
            drop(receiver);
        }
        forward
    });
    let status = child.wait();
    forwarded?;
    Ok(status?.code().unwrap_or(128))
}
