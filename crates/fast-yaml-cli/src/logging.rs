//! Debug logging of the `fy` process, controlled by `RUST_LOG`.
//!
//! Without `RUST_LOG` nothing is installed and no event is printed. With it, events of this
//! binary and of `fast-yaml-parallel` go to stderr, so stdout stays machine-readable.

use tracing_subscriber::EnvFilter;
use tracing_subscriber::filter::ParseError;

use fast_yaml_cli::error;

/// The filter `RUST_LOG` holds, or why it is rejected; `None` when it is not set.
fn filter() -> Option<Result<EnvFilter, ParseError>> {
    std::env::var("RUST_LOG").ok().map(EnvFilter::try_new)
}

/// Whether [`init`] rejects the `RUST_LOG` of this process and warns about it.
#[cfg(all(target_os = "macos", feature = "linter"))]
pub fn rejects_filter() -> bool {
    matches!(filter(), Some(Err(_)))
}

/// Installs the stderr subscriber when `RUST_LOG` holds a valid filter.
///
/// An invalid filter is reported once on stderr and logging stays off.
pub fn init() {
    match filter() {
        None => {}
        Some(Ok(filter)) => {
            let _ = tracing_subscriber::fmt()
                .with_env_filter(filter)
                .with_writer(std::io::stderr)
                .try_init();
        }
        Some(Err(err)) => {
            error::stderr_line(format_args!("warning: ignoring invalid RUST_LOG: {err}"));
        }
    }
}
