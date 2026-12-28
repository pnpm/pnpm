use crate::process::ExitStatus;
use std::fmt;

/// How a script finished.
///
/// A script either runs as a child shell (`sh -c`, `cmd /d /s /c`, or a
/// custom `scriptShell`) or, under `shellEmulator`, inside pacquet's own
/// process, where there is no child and therefore no [`ExitStatus`].
/// Both answer the two questions every caller asks: did it succeed, and
/// with which code.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ScriptExit {
    Process(ExitStatus),
    Emulated(i32),
}

/// The order that decides which of several failed scripts pnpm ends like:
/// the highest code a shell would report, and on a tie the script a signal
/// killed, so the choice does not depend on which one finished first.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub struct ScriptExitRank {
    reported_code: u32,
    is_killed_by_signal: bool,
}

impl ScriptExit {
    #[must_use]
    pub fn success(self) -> bool {
        match self {
            Self::Process(status) => status.success(),
            Self::Emulated(code) => code == 0,
        }
    }

    /// The exit code, or `None` for a child killed by a signal before it
    /// could set one.
    #[must_use]
    pub fn code(self) -> Option<i32> {
        match self {
            Self::Process(status) => status.code(),
            Self::Emulated(code) => Some(code),
        }
    }

    /// The code a shell reports once pnpm ends like this script did. A
    /// child killed by a signal counts as 128 plus the signal number.
    #[must_use]
    pub(crate) fn reported_code(self) -> u32 {
        #[cfg(any(unix, target_family = "wasm"))]
        if let Self::Process(status) = self {
            #[cfg(unix)]
            use std::os::unix::process::ExitStatusExt;
            if let Some(signal) = status.signal() {
                return 128 + signal.unsigned_abs();
            }
        }
        let code = self.code().unwrap_or(1).cast_unsigned();
        if cfg!(unix) && code != 0 {
            // The OS keeps only the low eight bits, so 256 would read as success.
            return (code & 0xff).max(1);
        }
        code
    }

    #[must_use]
    pub fn rank(self) -> ScriptExitRank {
        ScriptExitRank {
            reported_code: self.reported_code(),
            is_killed_by_signal: self.code().is_none(),
        }
    }

    /// The name of the signal that killed the child, such as `SIGKILL`.
    /// `None` for a script that exited with a code, and for a signal
    /// without a POSIX name.
    #[must_use]
    pub fn signal_name(self) -> Option<&'static str> {
        #[cfg(unix)]
        if let Self::Process(status) = self {
            use std::os::unix::process::ExitStatusExt;
            return status.signal().and_then(posix_signal_name);
        }
        #[cfg(target_family = "wasm")]
        if let Self::Process(status) = self {
            return status.signal_name();
        }
        None
    }
}

#[cfg(unix)]
fn posix_signal_name(signal: i32) -> Option<&'static str> {
    Some(match signal {
        libc::SIGABRT => "SIGABRT",
        libc::SIGALRM => "SIGALRM",
        libc::SIGBUS => "SIGBUS",
        libc::SIGCHLD => "SIGCHLD",
        libc::SIGCONT => "SIGCONT",
        libc::SIGFPE => "SIGFPE",
        libc::SIGHUP => "SIGHUP",
        libc::SIGILL => "SIGILL",
        libc::SIGINT => "SIGINT",
        libc::SIGKILL => "SIGKILL",
        libc::SIGPIPE => "SIGPIPE",
        libc::SIGPROF => "SIGPROF",
        libc::SIGQUIT => "SIGQUIT",
        libc::SIGSEGV => "SIGSEGV",
        libc::SIGSTOP => "SIGSTOP",
        libc::SIGSYS => "SIGSYS",
        libc::SIGTERM => "SIGTERM",
        libc::SIGTRAP => "SIGTRAP",
        libc::SIGTSTP => "SIGTSTP",
        libc::SIGTTIN => "SIGTTIN",
        libc::SIGTTOU => "SIGTTOU",
        libc::SIGURG => "SIGURG",
        libc::SIGUSR1 => "SIGUSR1",
        libc::SIGUSR2 => "SIGUSR2",
        libc::SIGVTALRM => "SIGVTALRM",
        libc::SIGWINCH => "SIGWINCH",
        libc::SIGXCPU => "SIGXCPU",
        libc::SIGXFSZ => "SIGXFSZ",
        _ => return None,
    })
}

impl fmt::Display for ScriptExit {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Process(status) => status.fmt(formatter),
            Self::Emulated(code) => write!(formatter, "exit status: {code}"),
        }
    }
}

#[cfg(test)]
mod tests;
