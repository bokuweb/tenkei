use std::{
    io,
    process::{Child, Command, ExitStatus},
    thread,
    time::{Duration, Instant},
};

pub enum Completion {
    Exited(ExitStatus),
    TimedOut,
}

pub fn run(command: &mut Command, timeout: Option<Duration>) -> io::Result<Completion> {
    run_with_id(command, timeout).map(|(completion, _)| completion)
}

/// Run an isolated command and retain its process ID alongside the outcome.
pub fn run_with_id(
    command: &mut Command,
    timeout: Option<Duration>,
) -> io::Result<(Completion, u32)> {
    let Some(timeout) = timeout else {
        let mut child = command.spawn()?;
        let id = child.id();
        return child.wait().map(|status| (Completion::Exited(status), id));
    };
    #[cfg(unix)]
    {
        use std::os::unix::process::CommandExt;
        command.process_group(0);
    }

    let started = Instant::now();
    let mut child = command.spawn()?;
    let id = child.id();
    #[cfg(target_os = "linux")]
    wait_for_exit(&child, started, timeout);
    loop {
        if let Some(status) = child.try_wait()? {
            return Ok((Completion::Exited(status), id));
        }
        let remaining = timeout.saturating_sub(started.elapsed());
        if remaining.is_zero() {
            stop(&mut child)?;
            return Ok((Completion::TimedOut, id));
        }
        thread::sleep(remaining.min(Duration::from_millis(10)));
    }
}

// Short-lived drivers can finish well before the first 10 ms sleep would end.
// A pidfd becomes readable on exit without reaping the child. The loop above
// still handles status, timeout and fallback on older or restricted kernels.
#[cfg(target_os = "linux")]
fn wait_for_exit(child: &Child, started: Instant, timeout: Duration) {
    use rustix::{
        event::{PollFd, PollFlags, Timespec, poll},
        process::{Pid, PidfdFlags, pidfd_open},
    };

    if let Ok(fd) = pidfd_open(Pid::from_child(child), PidfdFlags::empty())
        && let Ok(remaining) = Timespec::try_from(timeout.saturating_sub(started.elapsed()))
    {
        let _ = poll(&mut [PollFd::new(&fd, PollFlags::IN)], Some(&remaining));
    }
}

fn stop(child: &mut Child) -> io::Result<()> {
    #[cfg(unix)]
    if let Ok(pid) = i32::try_from(child.id()) {
        // The child is the leader of this dedicated process group. It has
        // not been reaped, so its group identifier cannot have been reused.
        if unsafe { libc::kill(-pid, libc::SIGKILL) } == 0 {
            return child.wait().map(|_| ());
        }
    }
    child.kill()?;
    child.wait().map(|_| ())
}
