//! Run a program with a time limit, and stop everything it started when it fails.

use std::io::Read;
use std::process::{Command, ExitStatus, Stdio};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{mpsc, Arc};
use std::thread;
use std::time::{Duration, Instant};

use process_wrap::std::{ChildWrapper, CommandWrap};

const POLL: Duration = Duration::from_millis(5);
/// Longer than any run, and short enough to add to a clock.
const LONGEST: Duration = Duration::from_secs(365 * 24 * 60 * 60);

/// When to give up on a program.
#[derive(Debug, Clone)]
pub(crate) struct Limits {
    pub(crate) timeout: Duration,
    /// Set by someone else to stop the run.
    pub(crate) stop: Option<Arc<AtomicBool>>,
}

impl Limits {
    pub(crate) fn time(timeout: Duration) -> Self {
        Self {
            timeout,
            stop: None,
        }
    }

    fn check(&self, deadline: Instant) -> Result<(), String> {
        if self.stop.as_ref().is_some_and(|s| s.load(Ordering::SeqCst)) {
            return Err("was interrupted".to_owned());
        }
        if Instant::now() >= deadline {
            return Err(format!("timed out after {}s", self.timeout.as_secs_f64()));
        }
        Ok(())
    }
}

/// What a program that ended left behind.
pub(crate) struct Ended {
    pub(crate) status: ExitStatus,
    pub(crate) stdout: Vec<u8>,
    pub(crate) stderr: Vec<u8>,
}

/// Run `command` to its end and hand what it printed to `check`.
///
/// When it passes one of its `limits`, or `check` refuses the result, every process it started is
/// stopped too. After a good result they are left alone: a tool may keep a server running for its
/// next call. A process that moved itself to another session is out of reach on Unix.
pub(crate) fn run<T>(
    mut command: Command,
    limits: &Limits,
    check: impl FnOnce(&Ended) -> Result<T, String>,
) -> Result<T, String> {
    let deadline = Instant::now() + limits.timeout.min(LONGEST);
    limits.check(deadline)?;
    command
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    let mut group = CommandWrap::from(command);
    #[cfg(unix)]
    group.wrap(process_wrap::std::ProcessGroup::leader());
    #[cfg(windows)]
    group.wrap(process_wrap::std::JobObject);
    let mut child = group.spawn().map_err(|e| format!("could not run: {e}"))?;

    let result = wait(child.as_mut(), limits, deadline).and_then(|ended| check(&ended));
    if result.is_err() {
        // An error here means there was nothing left to stop.
        let _ = child.start_kill();
        let program = child.inner_mut();
        // It may have left its group. Once it was waited for, its number may be another's.
        if let Ok(None) = program.try_wait() {
            let _ = program.start_kill();
        }
        let _ = program.wait();
    }
    result
}

fn wait(child: &mut dyn ChildWrapper, limits: &Limits, deadline: Instant) -> Result<Ended, String> {
    // A program that fills one pipe stops until it is read, so both are read while waiting.
    let pipes = [drain(child.stdout().take()), drain(child.stderr().take())];
    let mut printed = Vec::new();
    for pipe in &pipes {
        printed.push(loop {
            if let Ok(bytes) = pipe.recv_timeout(POLL) {
                break bytes;
            }
            limits.check(deadline)?;
        });
    }
    let stderr = printed.pop().unwrap_or_default();
    let stdout = printed.pop().unwrap_or_default();
    loop {
        // The program itself, not its group: what it leaves running may be there on purpose.
        let status = child.inner_mut().try_wait();
        if let Some(status) = status.map_err(|e| format!("could not wait: {e}"))? {
            return Ok(Ended {
                status,
                stdout,
                stderr,
            });
        }
        limits.check(deadline)?;
        thread::sleep(POLL);
    }
}

/// Read a pipe to its end on a thread, which nobody joins: a process out of reach may hold the
/// pipe open for longer than the time limit.
fn drain(pipe: Option<impl Read + Send + 'static>) -> mpsc::Receiver<Vec<u8>> {
    let (send, receive) = mpsc::channel();
    thread::spawn(move || {
        let mut bytes = Vec::new();
        if let Some(mut pipe) = pipe {
            // What was read before an error is still the program's output.
            let _ = pipe.read_to_end(&mut bytes);
        }
        let _ = send.send(bytes);
    });
    receive
}
