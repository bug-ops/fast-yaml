//! Configuration for parallel processing behavior.

use fast_yaml_core::KeyDomain;
use fast_yaml_core::limits::{MaxInputBytes, MaxScanAhead, ParseLimits};

#[cfg(feature = "markdown")]
use crate::markdown::MarkdownFiles;
use crate::scan_ahead::ScanAheadPolicy;
use crate::workers::Workers;

/// The fewest documents or files that are worth running in parallel.
///
/// Below this count the document-level processor ([`parse_parallel`](crate::parse_parallel)),
/// [`FileProcessor`](crate::FileProcessor) and the Python `dump_parallel` run sequentially,
/// whatever their size.
///
/// # Examples
///
/// ```
/// use fast_yaml_parallel::MIN_PARALLEL_ITEMS;
///
/// assert_eq!(MIN_PARALLEL_ITEMS, 4);
/// ```
pub const MIN_PARALLEL_ITEMS: usize = 4;

/// Configuration for parallel processing behavior.
///
/// Simplified configuration with essential fields for both document-level
/// and file-level parallelism.
///
/// # Security Limits
///
/// To prevent denial-of-service attacks and resource exhaustion:
/// - Maximum threads: [`WorkerCount::MAX`](crate::WorkerCount::MAX) (128)
/// - Maximum input size: 100 MiB (configurable via [`with_max_input_bytes`](Config::with_max_input_bytes))
/// - Maximum documents per input: 100 000 (`ParseLimits::max_documents`, via [`with_parse_limits`](Config::with_parse_limits))
///
/// # Examples
///
/// ```
/// use fast_yaml_parallel::{Config, WorkerCount, Workers};
///
/// let config = Config::new()
///     .with_workers(Workers::Fixed(WorkerCount::new(8)?))
///     .with_sequential_threshold(2048);
/// # Ok::<(), fast_yaml_core::limits::LimitRangeError>(())
/// ```
#[derive(Debug, Clone)]
pub struct Config {
    /// How many threads run the work
    pub(crate) workers: Workers,

    /// Maximum input size (`DoS` protection, default: 100 MiB)
    pub(crate) max_input_bytes: MaxInputBytes,

    /// Sequential threshold: use sequential for small inputs (default: 4KB)
    pub(crate) sequential_threshold: usize,

    /// Parser resource limits applied to every parse
    pub(crate) parse_limits: ParseLimits,

    /// How batch file operations bound the scanner look-ahead of their workers
    pub(crate) scan_ahead: ScanAheadPolicy,

    /// Which keys count as the same key when parsing
    pub(crate) key_domain: KeyDomain,

    /// Whether the file processor reads Markdown files block by block
    #[cfg(feature = "markdown")]
    pub(crate) markdown: MarkdownFiles,
}

impl Config {
    /// Creates default configuration.
    ///
    /// # Examples
    ///
    /// ```
    /// use fast_yaml_parallel::Config;
    ///
    /// let config = Config::new();
    /// ```
    #[inline]
    #[must_use]
    pub fn new() -> Self {
        Self::default()
    }

    /// Sets how many threads run the work.
    ///
    /// - [`Workers::Auto`]: the global Rayon pool, capped at 128 threads (default)
    /// - [`Workers::Sequential`]: no parallelism
    /// - [`Workers::Fixed`]: a pool of exactly that many threads
    ///
    /// # Security
    ///
    /// [`WorkerCount`](crate::WorkerCount) rejects counts above 128, and `Auto` never runs more
    /// than 128 threads, to prevent resource exhaustion.
    ///
    /// # Examples
    ///
    /// ```
    /// use fast_yaml_parallel::{Config, Workers};
    ///
    /// let config = Config::new().with_workers(Workers::Sequential);
    /// ```
    #[must_use]
    pub const fn with_workers(mut self, workers: Workers) -> Self {
        self.workers = workers;
        self
    }

    /// Sets maximum input size in bytes.
    ///
    /// Input exceeding this size will be rejected; files are checked before being read.
    /// Default: 100 MiB
    ///
    /// # Security
    ///
    /// This limit prevents denial-of-service attacks via extremely large inputs.
    ///
    /// # Examples
    ///
    /// ```
    /// use fast_yaml_core::limits::MaxInputBytes;
    /// use fast_yaml_parallel::Config;
    ///
    /// let config = Config::new()
    ///     .with_max_input_bytes(MaxInputBytes::new(200 * 1024 * 1024).unwrap()); // 200 MiB
    /// ```
    #[must_use]
    pub const fn with_max_input_bytes(mut self, max: MaxInputBytes) -> Self {
        self.max_input_bytes = max;
        self
    }

    /// Sets how [`FileProcessor`](crate::FileProcessor) formatting bounds the scanner
    /// look-ahead of its workers. Default: [`ScanAheadPolicy::Fixed`] at the default limit, or
    /// the limit of [`with_parse_limits`](Config::with_parse_limits). The scan-ahead limit of
    /// the `EmitterConfig` passed to the format methods is not consulted, so this `Config` is
    /// the one place that sets it. Calling [`with_parse_limits`](Config::with_parse_limits)
    /// after this resets the policy to `Fixed`
    ///
    /// # Examples
    ///
    /// ```
    /// use fast_yaml_parallel::{Config, ScanAheadPolicy};
    ///
    /// let config = Config::new().with_scan_ahead_policy(ScanAheadPolicy::Scaled);
    /// ```
    #[must_use]
    pub const fn with_scan_ahead_policy(mut self, policy: ScanAheadPolicy) -> Self {
        self.scan_ahead = policy;
        self
    }

    /// Sets sequential processing threshold.
    ///
    /// Inputs smaller than this threshold will use sequential processing
    /// to avoid parallelism overhead. Default: 4KB
    ///
    /// It applies to document-level parsing ([`parse_parallel`](crate::parse_parallel)) only.
    /// [`FileProcessor`](crate::FileProcessor) ignores it and decides by file count and total
    /// size.
    ///
    /// # Examples
    ///
    /// ```
    /// use fast_yaml_parallel::Config;
    ///
    /// let config = Config::new()
    ///     .with_sequential_threshold(2048);
    /// ```
    #[must_use]
    pub const fn with_sequential_threshold(mut self, threshold: usize) -> Self {
        self.sequential_threshold = threshold;
        self
    }

    /// Sets the parser resource limits.
    ///
    /// Document-level parsing ([`parse_parallel`](crate::parse_parallel)) shares one alias
    /// budget across all chunks of a call. File-level parsing
    /// ([`FileProcessor::parse_files`](crate::FileProcessor::parse_files)) gives each file its own
    /// budget, so peak memory can reach `workers x max_alias_bytes`.
    ///
    /// Only parsing honors these limits: the format paths
    /// ([`FileProcessor::format_files`](crate::FileProcessor::format_files)) ignore them, because
    /// the streaming formatter has its own fixed depth limit of 256 (see #427). The exception
    /// is `max_scan_ahead`: this call also sets the scan-ahead policy to
    /// [`ScanAheadPolicy::Fixed`] at that limit, which the format paths honor. Call
    /// [`with_scan_ahead_policy`](Config::with_scan_ahead_policy) afterwards to scale instead.
    ///
    /// # Examples
    ///
    /// ```
    /// use fast_yaml_core::limits::{MaxDepth, ParseLimits};
    /// use fast_yaml_parallel::Config;
    ///
    /// let limits = ParseLimits { max_depth: MaxDepth::new(8).unwrap(), ..ParseLimits::default() };
    /// let config = Config::new().with_parse_limits(limits);
    /// assert_eq!(config.parse_limits().max_depth.get(), 8);
    /// ```
    #[must_use]
    pub const fn with_parse_limits(mut self, limits: ParseLimits) -> Self {
        self.parse_limits = limits;
        self.scan_ahead = ScanAheadPolicy::Fixed(limits.max_scan_ahead);
        self
    }

    /// Sets which keys [`parse_parallel`](crate::parse_parallel) treats as the same key.
    ///
    /// Choose the domain of the host the documents are converted to, so keys that YAML keeps
    /// distinct but the host would merge (`1` and `true` in a Python dict) fail with a positioned
    /// error instead of silently losing an entry. Default: [`KeyDomain::Yaml`]. File-level
    /// parsing ignores it, because it only validates files.
    ///
    /// # Examples
    ///
    /// ```
    /// use fast_yaml_core::KeyDomain;
    /// use fast_yaml_parallel::{Config, parse_parallel_with_config};
    ///
    /// let config = Config::new().with_key_domain(KeyDomain::Python);
    /// assert!(parse_parallel_with_config("1: a\ntrue: b\n", &config).is_err());
    /// assert!(parse_parallel_with_config("1: a\ntrue: b\n", &Config::new()).is_ok());
    /// ```
    #[must_use]
    pub const fn with_key_domain(mut self, keys: KeyDomain) -> Self {
        self.key_domain = keys;
        self
    }

    /// Returns the key domain.
    #[must_use]
    pub const fn key_domain(&self) -> KeyDomain {
        self.key_domain
    }

    /// Returns the parser resource limits.
    #[must_use]
    pub const fn parse_limits(&self) -> ParseLimits {
        self.parse_limits
    }

    /// Returns how batch file operations bound the scanner look-ahead.
    #[must_use]
    pub const fn scan_ahead_policy(&self) -> ScanAheadPolicy {
        self.scan_ahead
    }

    /// Returns the worker setting.
    #[must_use]
    pub const fn workers(&self) -> Workers {
        self.workers
    }

    /// Returns maximum input size.
    #[must_use]
    pub const fn max_input_bytes(&self) -> MaxInputBytes {
        self.max_input_bytes
    }

    /// Returns sequential threshold.
    #[must_use]
    pub const fn sequential_threshold(&self) -> usize {
        self.sequential_threshold
    }
}

#[cfg(feature = "markdown")]
#[cfg_attr(docsrs, doc(cfg(feature = "markdown")))]
impl Config {
    /// Sets whether the file processor's format operations read Markdown files block by block.
    ///
    /// # Examples
    ///
    /// ```
    /// use fast_yaml_parallel::Config;
    /// use fast_yaml_parallel::markdown::MarkdownFiles;
    ///
    /// let config = Config::new().with_markdown(MarkdownFiles::Embedded);
    /// ```
    #[must_use]
    pub const fn with_markdown(mut self, markdown: MarkdownFiles) -> Self {
        self.markdown = markdown;
        self
    }
}

impl Default for Config {
    fn default() -> Self {
        Self {
            workers: Workers::Auto,
            max_input_bytes: MaxInputBytes::DEFAULT,
            sequential_threshold: 4096, // 4KB
            parse_limits: ParseLimits::default(),
            scan_ahead: ScanAheadPolicy::Fixed(MaxScanAhead::DEFAULT),
            key_domain: KeyDomain::Yaml,
            #[cfg(feature = "markdown")]
            markdown: MarkdownFiles::AsYaml,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::workers::WorkerCount;

    fn four() -> Workers {
        Workers::Fixed(WorkerCount::new(4).unwrap())
    }

    #[test]
    fn test_default_config() {
        let config = Config::default();
        assert_eq!(config.workers, Workers::Auto);
        assert_eq!(config.max_input_bytes, MaxInputBytes::DEFAULT);
        assert_eq!(config.sequential_threshold, 4096);
    }

    #[test]
    fn test_config_builder() {
        let config = Config::new()
            .with_workers(four())
            .with_max_input_bytes(MaxInputBytes::new(50 * 1024 * 1024).unwrap())
            .with_sequential_threshold(2048);

        assert_eq!(config.workers, four());
        assert_eq!(config.max_input_bytes.get(), 50 * 1024 * 1024);
        assert_eq!(config.sequential_threshold, 2048);
    }

    #[test]
    fn test_sequential_mode() {
        let config = Config::new().with_workers(Workers::Sequential);
        assert_eq!(config.workers, Workers::Sequential);
    }

    #[test]
    fn test_getters() {
        let config = Config::new()
            .with_workers(four())
            .with_max_input_bytes(MaxInputBytes::new(50_000_000).unwrap())
            .with_sequential_threshold(8192);

        assert_eq!(config.workers(), four());
        assert_eq!(config.max_input_bytes().get(), 50_000_000);
        assert_eq!(config.sequential_threshold(), 8192);
    }

    #[test]
    fn test_new_equals_default() {
        let config1 = Config::new();
        let config2 = Config::default();

        assert_eq!(config1.workers, config2.workers);
        assert_eq!(config1.max_input_bytes, config2.max_input_bytes);
        assert_eq!(config1.sequential_threshold, config2.sequential_threshold);
    }
}
