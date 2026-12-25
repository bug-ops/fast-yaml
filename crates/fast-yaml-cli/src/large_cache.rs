//! The macOS allocator's large-block cache, turned off for `fy lint` batches.
//!
//! The allocator keeps freed large blocks cached, so a batch over several large files also holds
//! the memory of finished ones: about twice the peak of one file, even with one worker (#836).
//! `malloc_zone_pressure_relief` does not empty the cache, and the variable that turns it off is
//! read before the process starts, so `fy` restarts itself with the variable set.

use std::env;
use std::ffi::OsStr;
use std::os::unix::process::CommandExt as _;
use std::process::Command;

use crate::logging;

const VARIABLE: &str = "MallocLargeCache";

/// Replaces this process with the same command line run without the large-block cache.
///
/// Must be called before anything reads stdin or writes output. Returns only when the variable
/// is already set, by the user (whose value is kept) or by the first start, or when the restart
/// fails; the run then goes on with the cache, and with `SIGPIPE` at its default, which std
/// sets before `exec`.
pub fn restart_without() {
    if env::var_os(VARIABLE).is_some() {
        return;
    }
    let Ok(executable) = env::current_exe() else {
        return;
    };
    let mut arguments = env::args_os();
    let mut command = Command::new(executable);
    if let Some(name) = arguments.next() {
        command.arg0(name);
    }
    command.args(arguments).env(VARIABLE, OsStr::new("0"));
    // This process already warned about it, and the restarted one would warn again
    if logging::rejects_filter() {
        command.env_remove("RUST_LOG");
    }
    tracing::debug!("restarting with {VARIABLE}=0");
    let error = command.exec();
    tracing::debug!(%error, "restart failed");
}
