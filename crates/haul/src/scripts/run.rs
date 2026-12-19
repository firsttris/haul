//! Starting one script: no shell, the event as JSON on stdin, a timeout that ends the whole
//! process group, and the tail of what it printed.

use std::collections::VecDeque;
use std::path::Path;
use std::process::Stdio;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::process::Command;

use super::Payload;

/// Lines of output kept per run.
const TAIL_LINES: usize = 200;
/// Bytes kept of one line; a script printing a megabyte without a newline costs no more.
const LINE_BYTES: usize = 2000;
/// Bytes kept of a run's output in all.
const OUTPUT_BYTES: usize = 32 * 1024;
/// How long the pipes stay open after the script has ended: a background child that keeps
/// them can not hold the run up.
const PIPE_GRACE: Duration = Duration::from_secs(1);

/// How a run ended.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Ended {
    /// Exit code 0.
    Ok,
    /// Another exit code, or a signal.
    Failed,
    /// Killed after the timeout.
    Timeout,
    /// Could not be started (no interpreter, not executable).
    Error,
}

impl Ended {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Ok => "ok",
            Self::Failed => "failed",
            Self::Timeout => "timeout",
            Self::Error => "error",
        }
    }
}

pub struct Outcome {
    pub ended: Ended,
    pub exit_code: Option<i32>,
    pub duration_ms: i64,
    /// The last lines of stdout and stderr, as they came.
    pub output: String,
}

/// The last lines of a stream of bytes, with the unfinished line in progress.
#[derive(Default)]
struct Tail {
    lines: VecDeque<String>,
    partial: Vec<u8>,
}

impl Tail {
    fn push(&mut self, bytes: &[u8]) {
        for &b in bytes {
            if b == b'\n' {
                self.end_line();
            } else if self.partial.len() < LINE_BYTES {
                self.partial.push(b);
            }
        }
    }

    fn end_line(&mut self) {
        let line = String::from_utf8_lossy(&self.partial)
            .trim_end_matches('\r')
            .to_string();
        self.partial.clear();
        if self.lines.len() == TAIL_LINES {
            self.lines.pop_front();
        }
        self.lines.push_back(line);
    }

    fn finish(mut self) -> String {
        if !self.partial.is_empty() {
            self.end_line();
        }
        let text = Vec::from(self.lines).join("\n");
        match text.len().checked_sub(OUTPUT_BYTES) {
            Some(cut) => {
                let from = (cut..=text.len())
                    .find(|&i| text.is_char_boundary(i))
                    .unwrap_or(text.len());
                text[from..].to_string()
            }
            None => text,
        }
    }
}

/// The environment of a script: not Haul's own (it holds `APP_SECRET`), only what a script
/// needs to find its programs, plus the event's `HAUL_*` variables.
fn base_env() -> Vec<(&'static str, String)> {
    ["PATH", "HOME", "USER", "LANG", "LC_ALL", "TZ", "TMPDIR"]
        .into_iter()
        .filter_map(|k| std::env::var(k).ok().map(|v| (k, v)))
        .collect()
}

/// Ends the script's process group, whatever it started included.
fn kill_group(pid: Option<u32>) {
    #[cfg(unix)]
    if let Some(pid) = pid {
        // SAFETY: signals a process group this module started; no memory involved.
        unsafe { libc::kill(-(pid as i32), libc::SIGKILL) };
    }
    #[cfg(not(unix))]
    let _ = pid;
}

fn failed_to_start(started: Instant, error: &std::io::Error) -> Outcome {
    Outcome {
        ended: Ended::Error,
        exit_code: None,
        duration_ms: started.elapsed().as_millis() as i64,
        output: error.to_string(),
    }
}

/// Runs `script` for `payload` and waits for it, at most `timeout`.
pub async fn execute(script: &Path, payload: &Payload, timeout: Duration) -> Outcome {
    let started = Instant::now();
    let mut command = Command::new(script);
    command
        .current_dir(&payload.cwd)
        .env_clear()
        .envs(base_env())
        .envs(payload.env())
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .kill_on_drop(true);
    #[cfg(unix)]
    command.process_group(0);
    let mut child = match command.spawn() {
        Ok(c) => c,
        Err(e) => return failed_to_start(started, &e),
    };
    let pid = child.id();

    // The script may never read its input: a closed pipe is no error.
    if let Some(mut stdin) = child.stdin.take() {
        let json = payload.json();
        tokio::spawn(async move {
            let _ = stdin.write_all(json.as_bytes()).await;
        });
    }
    let tail = Arc::new(Mutex::new(Tail::default()));
    let mut readers = Vec::new();
    if let Some(out) = child.stdout.take() {
        readers.push(tokio::spawn(read_into(out, tail.clone())));
    }
    if let Some(err) = child.stderr.take() {
        readers.push(tokio::spawn(read_into(err, tail.clone())));
    }

    let (ended, exit_code) = match tokio::time::timeout(timeout, child.wait()).await {
        Ok(Ok(status)) => (
            if status.success() {
                Ended::Ok
            } else {
                Ended::Failed
            },
            status.code(),
        ),
        Ok(Err(_)) => (Ended::Error, None),
        Err(_) => {
            kill_group(pid);
            let _ = child.kill().await;
            (Ended::Timeout, None)
        }
    };
    for mut reader in readers {
        if tokio::time::timeout(PIPE_GRACE, &mut reader).await.is_err() {
            reader.abort();
        }
    }
    let output = std::mem::take(&mut *tail.lock().unwrap()).finish();
    Outcome {
        ended,
        exit_code,
        duration_ms: started.elapsed().as_millis() as i64,
        output,
    }
}

async fn read_into<R: tokio::io::AsyncRead + Unpin>(mut from: R, tail: Arc<Mutex<Tail>>) {
    let mut buf = [0u8; 8192];
    while let Ok(n) = from.read(&mut buf).await {
        if n == 0 {
            break;
        }
        tail.lock().unwrap().push(&buf[..n]);
    }
}
