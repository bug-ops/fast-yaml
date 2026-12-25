//! Fast YAML CLI tool (`fy`) for parsing, validating, formatting, and converting YAML files.
//!
//! # Usage
//!
//! ```bash
//! # Parse and validate YAML
//! fy parse config.yaml
//!
//! # Format YAML with consistent style
//! fy format --indent 4 messy.yaml
//!
//! # Convert YAML to JSON
//! fy convert json config.yaml
//!
//! # Convert JSON to YAML
//! fy convert yaml data.json
//! ```
//!
//! # Features
//!
//! - Fast YAML parsing and validation
//! - Consistent formatting with customizable indentation
//! - Bidirectional YAML/JSON conversion
//! - Optional linting with diagnostics (requires `linter` feature)
//! - Colored output support (requires `colors` feature)

// Forbid panic/unwrap in production code - use proper error handling instead
// These lints are allowed in test code via cfg_attr
#![cfg_attr(not(test), deny(clippy::unwrap_used))]
#![cfg_attr(not(test), deny(clippy::expect_used))]
#![cfg_attr(not(test), deny(clippy::panic))]
#![warn(dead_code)]

#[cfg(feature = "linter")]
use clap::CommandFactory as _;
use fast_yaml_cli::color::ColorChoice;
#[cfg(feature = "linter")]
use fast_yaml_cli::file_filter;
use fast_yaml_cli::{discovery, error};
use fast_yaml_core::limits::{MaxInputBytes, MaxScanAhead};
use fast_yaml_parallel::{CommentPolicy, ScanAheadPolicy};

mod cli;
mod commands;
mod config;
mod invocation;
mod io;
#[cfg(all(target_os = "macos", feature = "linter"))]
mod large_cache;
mod logging;
mod reporter;

#[cfg(feature = "linter")]
use cli::LintFlags;
use cli::{Cli, Command, FormatArgs, ResolvedCli};
use commands::format::{EditIntent, FormatCommand, RunMode, WriteMode};
use commands::format_batch::BatchWrite;
use commands::parse::Stats;
use config::{CommonConfig, FormatterConfig};
use error::{ExitCode, Result, UsageError, format_error};
use invocation::Target;
use io::{InputOrigin, InputSource, OutputTarget, OutputWriter, WriteTarget};

/// Stack size of the command thread; deep values recurse per level (larger frames with
/// `preserve_order`) and would overflow the 1 MiB Windows main-thread stack.
const COMMAND_STACK_SIZE: usize = 8 * 1024 * 1024;

/// Exit status of a panicked command thread, matching the Rust default panic exit.
const PANIC_EXIT_STATUS: i32 = 101;

fn main() {
    logging::init();
    let status = match std::thread::Builder::new()
        .name("fy-main".into())
        .stack_size(COMMAND_STACK_SIZE)
        .spawn(run_reporting_errors)
    {
        Ok(handle) => handle.join().unwrap_or(PANIC_EXIT_STATUS),
        Err(err) => {
            error::stderr_line(format_args!("error: failed to start command thread: {err}"));
            ExitCode::Failure.as_i32()
        }
    };

    std::process::exit(status);
}

fn run_reporting_errors() -> i32 {
    let cli = Cli::parse_validated();
    let output_config = config::OutputConfig::from_cli(
        cli.verbosity,
        ColorChoice::from_no_color_flag(cli.no_color),
    );
    let exit_code = match run(cli) {
        Ok(code) => code,
        Err(err) => {
            error::stderr_line(format_args!(
                "{}",
                format_error(&err, output_config.color())
            ));
            ExitCode::Failure
        }
    };
    exit_code.as_i32()
}

/// The global flags every command reads, resolved once.
struct Context {
    common: CommonConfig,
    max_input: MaxInputBytes,
    max_scan_ahead: MaxScanAhead,
    #[cfg(feature = "linter")]
    explicit_max_input: Option<MaxInputBytes>,
    explicit_max_scan_ahead: Option<MaxScanAhead>,
}

fn run(cli: ResolvedCli) -> Result<ExitCode> {
    let ctx = Context {
        common: CommonConfig::from_cli(&cli),
        max_input: cli.max_input(),
        max_scan_ahead: cli.scan_ahead(),
        #[cfg(feature = "linter")]
        explicit_max_input: cli.max_input_bytes,
        explicit_max_scan_ahead: cli.max_scan_ahead,
    };

    match cli.command {
        Some(Command::Parse {
            file,
            stats,
            limits,
        }) => {
            let input = InputSource::from_args(file, ctx.max_input)?;
            let cmd = commands::parse::ParseCommand::new(
                ctx.common,
                if stats { Stats::Show } else { Stats::Hide },
                limits.parse_limits(ctx.max_scan_ahead),
            );
            cmd.execute(&input)?;
            Ok(ExitCode::Success)
        }
        Some(Command::Format(args)) => run_format(ctx, args),
        Some(Command::Convert {
            to,
            file,
            json,
            write,
            limits,
        }) => {
            let input = InputSource::from_args(file, ctx.max_input)?;
            let output = OutputWriter::for_write(write.target(), &input.origin)?;
            let cmd = commands::convert::ConvertCommand::new(
                to,
                json.output(),
                limits.parse_limits(ctx.max_scan_ahead),
            );
            cmd.execute(&input, &output)?;
            Ok(ExitCode::Success)
        }
        #[cfg(feature = "linter")]
        Some(Command::Lint(flags)) => run_lint(ctx, flags),
        #[cfg(feature = "linter")]
        Some(Command::Lsp) => run_lsp(&ctx),
        None => {
            let mode =
                stdin_write_mode(EditIntent::Write(WriteTarget::Output(OutputTarget::Stdout)))?;
            FormatCommand::new(ctx.common, FormatterConfig::default(), CommentPolicy::Keep)
                .run(&InputSource::from_stdin(ctx.max_input)?, &mode)
        }
    }
}

fn run_format(ctx: Context, args: FormatArgs) -> Result<ExitCode> {
    let comments = if args.strip_comments {
        CommentPolicy::Strip
    } else {
        CommentPolicy::Keep
    };
    let intent = EditIntent::resolve(
        if args.dry_run {
            RunMode::DryRun
        } else {
            RunMode::Write
        },
        args.write.target(),
    );
    let common = ctx.common;
    let format_config = FormatterConfig::new()
        .with_indent(args.indent)
        .with_max_depth(args.max_depth)
        .with_max_documents(args.max_documents)
        .with_max_scan_ahead(ctx.max_scan_ahead);
    #[cfg(feature = "linter")]
    let format_config = format_config.with_config_source(args.config.source());
    let markdown = args.markdown.files();

    match Target::resolve(args.paths, args.stdin_files, &args.batch)? {
        Target::Stdin => {
            let mode = stdin_write_mode(intent)?;
            FormatCommand::new(common, format_config, comments)
                .with_markdown(markdown)
                .run(&InputSource::from_stdin(ctx.max_input)?, &mode)
        }
        Target::File(path) => {
            let input = InputSource::from_file(&path, ctx.max_input)?;
            let mode = WriteMode::new(intent, &input.origin)?;
            FormatCommand::new(common, format_config, comments)
                .with_markdown(markdown)
                .run(&input, &mode)
        }
        Target::Batch(target) => {
            let write = match intent {
                EditIntent::Preview => BatchWrite::DryRun,
                EditIntent::Write(WriteTarget::InPlace) => BatchWrite::InPlace,
                EditIntent::Write(WriteTarget::Output(_)) => {
                    return Err(UsageError::BatchWithoutWriteMode.into());
                }
            };
            let scan_ahead = ScanAheadPolicy::from(ctx.explicit_max_scan_ahead);
            commands::format_batch::execute_batch(
                &common,
                &format_config,
                &target.with_markdown(markdown),
                write,
                comments,
                ctx.max_input,
                scan_ahead,
            )
        }
    }
}

/// `fy lsp`: the settings `fy lint` would use without flags of its own.
#[cfg(feature = "linter")]
fn run_lsp(ctx: &Context) -> Result<ExitCode> {
    let limits = cli::ParseLimitArgs::default();
    let args = commands::lint::LintArgs {
        config: config::ConfigSource::Discover,
        max_line_length: None,
        indent_size: None,
        format: cli::LintFormat::Text,
        allow_duplicate_keys: None,
        max_diagnostics: None,
        max_lint_nodes: None,
        schema: None,
        max_input_bytes: ctx.explicit_max_input,
        max_scan_ahead: ctx.explicit_max_scan_ahead,
        limits,
        output: OutputTarget::Stdout,
    };
    let cmd = commands::lint::LintCommand::build(
        ctx.common.clone(),
        args,
        &io::input::InputOrigin::Stdin,
    )?;
    let plain = fast_yaml_linter::LintConfig::new()
        .with_parse_limits(limits.parse_limits(ctx.max_scan_ahead))
        .with_max_input_bytes(ctx.max_input);
    commands::lsp::run(cmd, plain)
}

#[cfg(feature = "linter")]
fn run_lint(ctx: Context, flags: LintFlags) -> Result<ExitCode> {
    let format = flags.format;
    let output = flags.output.target();
    let target = Target::resolve(flags.paths, flags.stdin_files, &flags.batch)
        .map_err(|err| commands::lint::report_unresolved(format, output.clone(), err))?;
    #[cfg(target_os = "macos")]
    if matches!(target, Target::Batch(_)) {
        large_cache::restart_without();
    }
    let args = commands::lint::LintArgs {
        config: flags.config.source(),
        max_line_length: flags.max_line_length,
        indent_size: flags.indent_size,
        format,
        allow_duplicate_keys: flags.duplicate_keys.choice(),
        max_diagnostics: flags.max_diagnostics,
        max_lint_nodes: flags.max_lint_nodes,
        schema: flags.schema,
        max_input_bytes: ctx.explicit_max_input,
        max_scan_ahead: ctx.explicit_max_scan_ahead,
        limits: flags.limits,
        output,
    };
    let common = ctx.common;
    let markdown = flags.markdown.files();

    if flags.fix && matches!(target, Target::Stdin) {
        cli::Cli::command()
            .error(
                clap::error::ErrorKind::ArgumentConflict,
                "--fix needs a file to rewrite; use --diff to preview the fixes of stdin",
            )
            .exit();
    }
    // Config discovery is CWD-based, same as yamllint.
    let origin = match &target {
        Target::File(path) => io::input::InputOrigin::unidentified(path.clone()),
        Target::Stdin | Target::Batch(_) => io::input::InputOrigin::Stdin,
    };
    let cmd =
        commands::lint::LintCommand::build(common.clone(), args, &origin)?.with_markdown(markdown);
    let mut target = target;
    if let Target::Batch(batch) = &mut target {
        // The list is needed to find its symlinks and again to report, and stdin gives it once
        if (flags.fix || flags.diff) && matches!(batch.source, discovery::BatchSource::StdinList) {
            let list = InputSource::from_stdin(cmd.lint_config.max_input_bytes)?;
            batch.source = discovery::BatchSource::Listed(list.as_str().to_owned());
        }
        batch.discovery.file_filter = cmd.file_filter.clone();
        batch.discovery.markdown = markdown;
        if batch.discovery.include == discovery::IncludePatterns::Default {
            batch.discovery.include = discovery::IncludePatterns::DefaultWithYamllint;
        }
    }
    if flags.diff {
        return commands::fix::preview(&cmd, &target);
    }
    // The report that follows shows what is left to fix
    let written = !flags.fix || commands::fix::apply(&cmd, &target)?;

    let code = match target {
        Target::Stdin => {
            let input = InputSource::from_stdin(cmd.lint_config.max_input_bytes)
                .map_err(|err| cmd.report_unreadable(None, err))?;
            cmd.execute(&input)
        }
        // An ignored file must not be read.
        Target::File(path) if cmd.is_ignored(&path) => cmd.execute_ignored(),
        Target::File(path) => {
            let input = InputSource::from_file(&path, cmd.lint_config.max_input_bytes)
                .map_err(|err| cmd.report_unreadable(Some(&path), err))?;
            cmd.execute(&input)
        }
        Target::Batch(batch) => commands::lint_batch::execute_lint_batch(
            &common,
            &batch,
            &cmd.lint_config,
            markdown,
            format,
            cmd.scan_ahead,
            &cmd.output,
        ),
    }?;
    Ok(if written { code } else { ExitCode::Failure })
}

/// Resolves the write mode for stdin input, which has no file to edit in place.
fn stdin_write_mode(intent: EditIntent) -> Result<WriteMode> {
    if intent == EditIntent::Write(WriteTarget::InPlace) {
        return Err(UsageError::InPlaceWithStdin.into());
    }
    WriteMode::new(intent, &InputOrigin::Stdin)
}
