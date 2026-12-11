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
    let Some(timeout) = timeout else {
        return command.status().map(Completion::Exited);
    };
    #[cfg(unix)]
    {
        use std::os::unix::process::CommandExt;
        command.process_group(0);
    }

    let started = Instant::now();
    let mut child = command.spawn()?;
    loop {
        if let Some(status) = child.try_wait()? {
            return Ok(Completion::Exited(status));
        }
        let remaining = timeout.saturating_sub(started.elapsed());
        if remaining.is_zero() {
            stop(&mut child)?;
            return Ok(Completion::TimedOut);
        }
        thread::sleep(remaining.min(Duration::from_millis(10)));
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
