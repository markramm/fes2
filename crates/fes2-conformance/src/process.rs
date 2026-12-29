//! Run a program with a time limit, and stop everything it started when it fails.

use std::io::Read;
use std::process::{Command, ExitStatus, Stdio};
use std::sync::mpsc;
use std::thread;
use std::time::{Duration, Instant};

use process_wrap::std::{ChildWrapper, CommandWrap};

const POLL: Duration = Duration::from_millis(5);

/// What a program that ended left behind.
pub(crate) struct Ended {
    pub(crate) status: ExitStatus,
    pub(crate) stdout: Vec<u8>,
    pub(crate) stderr: Vec<u8>,
}

/// Run `command` to its end and hand what it printed to `check`.
///
/// When it runs longer than `timeout`, or `check` refuses the result, every process it started is
/// stopped too. After a good result they are left alone: a tool may keep a server running for its
/// next call. A process that moved itself to another session is out of reach on Unix.
pub(crate) fn run<T>(
    mut command: Command,
    timeout: Duration,
    check: impl FnOnce(&Ended) -> Result<T, String>,
) -> Result<T, String> {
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

    let result = wait(child.as_mut(), timeout).and_then(|ended| check(&ended));
    if result.is_err() {
        // An error here means there was nothing left to stop.
        let _ = child.start_kill();
        let _ = child.inner_mut().wait();
    }
    result
}

fn wait(child: &mut dyn ChildWrapper, timeout: Duration) -> Result<Ended, String> {
    let late = || format!("timed out after {}s", timeout.as_secs_f64());
    let deadline = Instant::now() + timeout;
    // A program that fills one pipe stops until it is read, so both are read while waiting.
    let stdout = drain(child.stdout().take());
    let stderr = drain(child.stderr().take());
    let read = |from: &mpsc::Receiver<Vec<u8>>| {
        let left = deadline.saturating_duration_since(Instant::now());
        from.recv_timeout(left).map_err(|_| late())
    };
    let stdout = read(&stdout)?;
    let stderr = read(&stderr)?;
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
        if Instant::now() >= deadline {
            return Err(late());
        }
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
