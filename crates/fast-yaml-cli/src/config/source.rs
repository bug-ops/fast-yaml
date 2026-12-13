//! Where a command takes its `.fast-yaml.yaml` from and how it is loaded.

use std::path::{Path, PathBuf};

use anyhow::{Context, Result};
use fast_yaml_core::fs::DisplayPath;
use fast_yaml_linter::ConfigFile;

use crate::error;
use crate::io::input::InputOrigin;

/// Where a command takes its config file from.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub enum ConfigSource {
    /// `--config FILE`: the file must load.
    Explicit(PathBuf),
    /// `--no-config`: built-in defaults only.
    Disabled,
    /// Neither flag: use the `.fast-yaml.yaml` found from the working directory, if any.
    #[default]
    Discover,
}

/// Load the config file (explicit path, auto-discovered, or default).
///
/// # Errors
///
/// Returns error if the config file cannot be read or parsed.
pub fn load_config_file(
    source: ConfigSource,
    origin: &InputOrigin,
    verbose: bool,
) -> Result<ConfigFile> {
    match source {
        ConfigSource::Disabled => Ok(ConfigFile::default()),
        ConfigSource::Explicit(path) => load_config_path(&path),
        ConfigSource::Discover => {
            // Discovery starts from CWD (matches yamllint behavior)
            let start_dir = std::env::current_dir().unwrap_or_else(|_| {
                origin
                    .path()
                    .and_then(|p| p.parent().map(Path::to_owned))
                    .unwrap_or_else(|| PathBuf::from("."))
            });
            let Some(discovered) = ConfigFile::discover(&start_dir) else {
                return Ok(ConfigFile::default());
            };
            tracing::debug!("discovered config file: {}", DisplayPath::new(&discovered));
            if verbose {
                error::stderr_line(format_args!(
                    "using config file: {}",
                    DisplayPath::new(&discovered)
                ));
            }
            let (mut file, refused) = load_config_path(&discovered)?.restrict_to_default_limits();
            // A config nobody chose may only name a schema of its own directory
            if let Some(dir) = discovered.parent() {
                file.schema = file.schema.map(|schema| schema.confined_to(dir));
            }
            for key in refused {
                error::stderr_line(format_args!(
                    "warning: ignoring '{}' in discovered config file '{}': only --config or --{} can raise it above the default",
                    key.as_str(),
                    DisplayPath::new(&discovered),
                    key.as_str(),
                ));
            }
            Ok(file)
        }
    }
}

fn load_config_path(path: &Path) -> Result<ConfigFile> {
    ConfigFile::load(path)
        .with_context(|| format!("failed to load config file '{}'", DisplayPath::new(path)))
}
