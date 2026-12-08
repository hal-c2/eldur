//! Command-line workflow and file-system adapters for `eldur`.
//!
//! All subcommand logic lives in this library behind the [`Converter`] trait so
//! integration tests can exercise conversion, caching, file watching, and QML
//! validation end-to-end without depending on unfinished converter stages.

mod check_cmd;
mod convert_cmd;
mod message;
mod resources;
mod storybook_cmd;
mod watch_cmd;

use std::io::{self, Write};
use std::path::{Path, PathBuf};

use anyhow::bail;
use clap::{Args, Parser, Subcommand, ValueEnum};

pub use check_cmd::{QmlTools, check_dir_with_tools};
pub use convert_cmd::{
    CONVERTER_FORMAT_VERSION, ConvertOutcome, ConvertStatus, default_output_dir,
    default_output_dir_for_url, serialize_options,
};
pub use message::{DiagnosticRecord, MessageFormat};
pub use resources::FsResources;
pub use storybook_cmd::{
    FileFate, LjosArg, StorybookArgs, StorybookOutcome, StorybookTools, VerifyArg, VerifySummary,
};
pub use watch_cmd::{WatchChannel, WatchStop};

/// Top-level `eldur` command-line parser.
#[derive(Debug, Clone, Parser)]
#[command(
    name = "eldur",
    version,
    about = "Convert static HTML5 + CSS + JS pages into runnable Qt Quick (QML) applications"
)]
pub struct Cli {
    /// Subcommand to execute.
    #[command(subcommand)]
    pub command: Command,
}

/// Subcommands supported by `eldur`.
#[derive(Debug, Clone, Subcommand)]
pub enum Command {
    /// Convert an HTML document to QML, using the build cache when fresh.
    Convert(ConvertArgs),
    /// Convert an HTML document and re-convert whenever any dependency changes.
    Watch(ConvertArgs),
    /// Validate `.qml` files with `qmllint` and run `Main.qml` off-screen in `qml6`.
    Check(CheckArgs),
    /// Turn a Storybook's components into QML components (and `.ljos` files
    /// when `ljos` is found), with a gallery of their stories, `Stories.qml`.
    Storybook(StorybookArgs),
}

/// Root QML component selection for `--root`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, ValueEnum)]
pub enum RootArg {
    /// Emit a runnable `ApplicationWindow`.
    #[default]
    Window,
    /// Emit an embeddable `Item`.
    Item,
    /// Emit one element as a component: the element marked
    /// `data-eldur-root` (else the first of `#storybook-root` or `<body>`),
    /// styled by the whole page, with no window or page around it, as
    /// `Main.qml`.
    Component,
}

impl From<RootArg> for eldur_convert::RootKind {
    fn from(value: RootArg) -> Self {
        match value {
            RootArg::Window => Self::Window,
            RootArg::Item => Self::Item,
            RootArg::Component => Self::Component,
        }
    }
}

/// Arguments shared by `eldur convert` and `eldur watch`.
#[derive(Debug, Clone, Args)]
pub struct ConvertArgs {
    /// Path to the entry HTML document, or (for `convert`) an `http(s)` URL,
    /// whose page and sub-resources are fetched.
    #[arg(value_name = "INPUT")]
    pub input: PathBuf,

    /// Output directory (defaults to `<input stem>_qml/`; for a URL, to
    /// `<host>-<last path segment's stem>_qml/` or `<host>_qml/` in the
    /// current directory, the port after the host when the URL gives one).
    #[arg(short = 'o', long = "output", value_name = "DIR")]
    pub output: Option<PathBuf>,

    /// Conversion viewport as `WxH` in logical pixels (default `1280x800`).
    #[arg(long = "viewport", value_name = "WxH", value_parser = parse_viewport)]
    pub viewport: Option<(f32, f32)>,

    /// Directory that root-relative URLs (`/css/site.css`) resolve under, as
    /// the web server serving the page would have it. Without it they
    /// resolve under the file system's root, as in a `file://` page.
    #[arg(long = "site-root", value_name = "DIR")]
    pub site_root: Option<PathBuf>,

    /// For a URL: let the page and what it references reach this machine
    /// and private networks (`localhost`, `10.0.0.0/8`, `169.254.0.0/16`,
    /// …), as a page on a development server or an intranet needs. Without
    /// it only the public internet is reached, so a page cannot turn the
    /// conversion against the services beside it.
    #[arg(long = "allow-private-hosts")]
    pub allow_private_hosts: bool,

    /// For a URL: the largest body one fetch may bring: the page, a style
    /// sheet, a script, an image, or a `<video>` or `<audio>` file, which is
    /// copied beside the page unless `--allow-private-hosts` lets it stream.
    /// A larger one is not fetched (a warning). In bytes, or with a unit:
    /// `512K`, `256M`, `1G` (KiB, MiB, GiB). Default `16M`.
    #[arg(long = "max-resource-size", value_name = "SIZE", value_parser = parse_size)]
    pub max_resource_size: Option<u64>,

    /// For a URL: the most bytes all of the page's fetches together may
    /// bring, the page's own included; a fetch that would pass it is not
    /// made (a warning). In bytes, or with a unit as `--max-resource-size`
    /// takes. Default `64M`; with `--max-resource-size` raised past its
    /// `16M`, `64M` plus that limit, so that the page and its other files
    /// have room beside one file at the limit.
    #[arg(long = "max-total-size", value_name = "SIZE", value_parser = parse_size)]
    pub max_total_size: Option<u64>,

    /// For a URL: the most seconds one fetch may take, from connecting to
    /// the last byte of its body: a large video over a slow link needs
    /// longer. Default 30.
    #[arg(
        long = "fetch-timeout",
        value_name = "SECONDS",
        value_parser = clap::value_parser!(u64).range(1..)
    )]
    pub fetch_timeout: Option<u64>,

    /// Root QML element kind.
    #[arg(long = "root", value_enum, default_value_t = RootArg::Window)]
    pub root: RootArg,

    /// Omit HTML source comments in generated QML.
    #[arg(long = "no-comments")]
    pub no_comments: bool,

    /// Ignore dynamic pseudo-class state variants (`:hover`, `:focus`, ...).
    #[arg(long = "no-states")]
    pub no_states: bool,

    /// Ignore CSS transitions and keyframe animations.
    #[arg(long = "no-animations")]
    pub no_animations: bool,

    /// Write eldur_runtime.js and eldur_fonts.js whole, not only what the
    /// page reaches: for a host that calls into them itself.
    #[arg(long = "whole-runtime")]
    pub whole_runtime: bool,

    /// Bypass reading from and writing to the build cache.
    #[arg(long = "no-cache")]
    pub no_cache: bool,

    /// Build cache directory (defaults to `<out>/.eldur-cache`).
    #[arg(long = "cache-dir", value_name = "DIR")]
    pub cache_dir: Option<PathBuf>,

    /// Suppress `cached` / `converted` timing lines.
    #[arg(short = 'q', long = "quiet")]
    pub quiet: bool,

    /// How diagnostics and the outcome are reported: `human` lines (on
    /// stderr and stdout), or `json`, one JSON object per line on stdout.
    #[arg(
        long = "message-format",
        value_enum,
        value_name = "FORMAT",
        default_value_t = MessageFormat::Human
    )]
    pub message_format: MessageFormat,
}

impl ConvertArgs {
    /// Constructs default conversion arguments for `input`.
    #[must_use]
    pub fn new(input: impl Into<PathBuf>) -> Self {
        Self {
            input: input.into(),
            output: None,
            viewport: None,
            site_root: None,
            allow_private_hosts: false,
            max_resource_size: None,
            max_total_size: None,
            fetch_timeout: None,
            root: RootArg::Window,
            no_comments: false,
            no_states: false,
            no_animations: false,
            whole_runtime: false,
            no_cache: false,
            cache_dir: None,
            quiet: false,
            message_format: MessageFormat::Human,
        }
    }

    /// The input when it is an `http(s)` URL rather than a file path.
    #[must_use]
    pub fn input_url(&self) -> Option<&str> {
        self.input
            .to_str()
            .filter(|input| eldur_fetch::is_http_url(input))
    }

    /// Output directory after applying the `<input stem>_qml/` default (for a
    /// URL, [`default_output_dir_for_url`]).
    #[must_use]
    pub fn resolved_output_dir(&self) -> PathBuf {
        self.output
            .clone()
            .unwrap_or_else(|| match self.input_url() {
                Some(url) => default_output_dir_for_url(url),
                None => default_output_dir(&self.input),
            })
    }

    /// Cache directory after applying the `<out>/.eldur-cache` default.
    #[must_use]
    pub fn resolved_cache_dir(&self, out_dir: &Path) -> PathBuf {
        self.cache_dir
            .clone()
            .unwrap_or_else(|| out_dir.join(".eldur-cache"))
    }

    /// The bounds of a page given by URL: [`eldur_fetch::Limits::default`]
    /// with what `--max-resource-size`, `--max-total-size` and
    /// `--fetch-timeout` set.
    #[must_use]
    pub fn fetch_limits(&self) -> eldur_fetch::Limits {
        let defaults = eldur_fetch::Limits::default();
        let mut limits = defaults;
        if let Some(bytes) = self.max_resource_size {
            limits.max_resource_bytes = bytes;
        }
        // The page and its other files count toward the total too: a total
        // that was only the raised file limit refused a file at that limit
        // once the page had been fetched. A total not given therefore adds
        // the raised limit to the default, which leaves the page and the
        // rest the room they have by default beside one file that large.
        limits.max_total_bytes = self.max_total_size.unwrap_or(
            if limits.max_resource_bytes > defaults.max_resource_bytes {
                defaults
                    .max_total_bytes
                    .saturating_add(limits.max_resource_bytes)
            } else {
                defaults.max_total_bytes
            },
        );
        if let Some(seconds) = self.fetch_timeout {
            limits.timeout = std::time::Duration::from_secs(seconds);
        }
        limits
    }

    /// Translates CLI flags into [`eldur_convert::Options`].
    #[must_use]
    pub fn to_convert_options(&self) -> eldur_convert::Options {
        let mut viewport = eldur_convert::Viewport::default();
        if let Some((width, height)) = self.viewport {
            viewport.width = width;
            viewport.height = height;
        }
        eldur_convert::Options {
            viewport,
            root: self.root.into(),
            source_comments: !self.no_comments,
            state_variants: !self.no_states,
            animations: !self.no_animations,
            whole_runtime: self.whole_runtime,
            runtime_uses: Vec::new(),
        }
    }
}

/// Arguments for `eldur check`.
#[derive(Debug, Clone, Args)]
pub struct CheckArgs {
    /// Directory containing generated `.qml` files to validate.
    #[arg(value_name = "DIR")]
    pub dir: PathBuf,
}

/// Parses a `WxH` viewport specification such as `1280x800` or `375x667`.
pub fn parse_viewport(spec: &str) -> Result<(f32, f32), String> {
    let mut parts = spec.split(['x', 'X']);
    let (Some(w_str), Some(h_str), None) = (parts.next(), parts.next(), parts.next()) else {
        return Err(format!(
            "invalid viewport '{spec}': expected WxH (for example 1280x800)"
        ));
    };
    let width: f32 = w_str
        .parse()
        .map_err(|_| format!("invalid viewport width '{w_str}' in '{spec}'"))?;
    let height: f32 = h_str
        .parse()
        .map_err(|_| format!("invalid viewport height '{h_str}' in '{spec}'"))?;

    if !width.is_finite() || width <= 0.0 || !height.is_finite() || height <= 0.0 {
        return Err(format!(
            "invalid viewport '{spec}': width and height must be positive finite numbers"
        ));
    }
    Ok((width, height))
}

/// Parses a size in bytes, or with a binary unit: `4096`, `512K`, `256M`,
/// `1G` (`KiB`, `MiB` and `GiB` too, in any case). It is more than zero: a
/// zero bound would refuse the page itself.
pub fn parse_size(spec: &str) -> Result<u64, String> {
    let trimmed = spec.trim();
    let digits = trimmed
        .find(|c: char| !c.is_ascii_digit())
        .unwrap_or(trimmed.len());
    let (number, unit) = trimmed.split_at(digits);
    let shift = match unit.to_ascii_lowercase().as_str() {
        "" => 0,
        "k" | "kib" => 10,
        "m" | "mib" => 20,
        "g" | "gib" => 30,
        _ => {
            return Err(format!(
                "invalid size '{spec}': expected bytes or a number with K, M or G (for example 256M)"
            ));
        }
    };
    let number: u64 = number
        .parse()
        .map_err(|_| format!("invalid size '{spec}': expected a whole number before the unit"))?;
    let bytes = number
        .checked_mul(1 << shift)
        .ok_or_else(|| format!("invalid size '{spec}': too large"))?;
    if bytes == 0 {
        return Err(format!("invalid size '{spec}': it must be more than zero"));
    }
    Ok(bytes)
}

/// Pluggable HTML-to-QML conversion backend.
pub trait Converter {
    /// Converts `input` under `options`, reading sub-resources from `resources`.
    fn convert(
        &self,
        input: &eldur_convert::Input,
        options: &eldur_convert::Options,
        resources: &mut dyn eldur_convert::Resources,
    ) -> eldur_convert::Output;
}

impl<F> Converter for F
where
    F: Fn(
        &eldur_convert::Input,
        &eldur_convert::Options,
        &mut dyn eldur_convert::Resources,
    ) -> eldur_convert::Output,
{
    fn convert(
        &self,
        input: &eldur_convert::Input,
        options: &eldur_convert::Options,
        resources: &mut dyn eldur_convert::Resources,
    ) -> eldur_convert::Output {
        (self)(input, options, resources)
    }
}

/// Production [`Converter`] delegating directly to [`eldur_convert::convert`].
#[derive(Debug, Clone, Copy, Default)]
pub struct RealConverter;

impl Converter for RealConverter {
    fn convert(
        &self,
        input: &eldur_convert::Input,
        options: &eldur_convert::Options,
        resources: &mut dyn eldur_convert::Resources,
    ) -> eldur_convert::Output {
        eldur_convert::convert(input, options, resources)
    }
}

/// Executes any parsed [`Cli`] command against `converter` using standard I/O.
pub fn run(cli: Cli, converter: &dyn Converter) -> anyhow::Result<()> {
    match cli.command {
        Command::Convert(args) => {
            run_convert(&args, converter)?;
            Ok(())
        }
        Command::Watch(args) => run_watch(&args, converter),
        Command::Check(args) => run_check(&args),
        Command::Storybook(args) => {
            run_storybook(&args, &StorybookTools::from_env())?;
            Ok(())
        }
    }
}

/// Executes `eldur storybook` with standard I/O.
pub fn run_storybook(
    args: &StorybookArgs,
    tools: &StorybookTools,
) -> anyhow::Result<StorybookOutcome> {
    let mut stdout = io::stdout();
    let mut stderr = io::stderr();
    run_storybook_with_io(args, tools, &mut stdout, &mut stderr)
}

/// Executes `eldur storybook` writing its report to caller-supplied streams.
/// With `--message-format json` a failure is also an `error` object on
/// `stdout`.
pub fn run_storybook_with_io(
    args: &StorybookArgs,
    tools: &StorybookTools,
    stdout: &mut dyn Write,
    stderr: &mut dyn Write,
) -> anyhow::Result<StorybookOutcome> {
    let result = storybook_cmd::execute(args, tools, stdout, stderr);
    if let Err(err) = &result
        && args.message_format == MessageFormat::Json
    {
        let _ = message::write_error(MessageFormat::Json, err, stdout, stderr);
    }
    result
}

/// Executes `eldur convert` writing status to stdout and diagnostics to stderr.
pub fn run_convert(
    args: &ConvertArgs,
    converter: &dyn Converter,
) -> anyhow::Result<ConvertOutcome> {
    let mut stdout = io::stdout();
    let mut stderr = io::stderr();
    run_convert_with_io(args, converter, &mut stdout, &mut stderr)
}

/// Executes `eldur convert` writing status and diagnostics to caller-supplied streams.
pub fn run_convert_with_io(
    args: &ConvertArgs,
    converter: &dyn Converter,
    stdout: &mut dyn Write,
    stderr: &mut dyn Write,
) -> anyhow::Result<ConvertOutcome> {
    let result = convert_cmd::execute_convert(args, converter, stdout, stderr);
    report_json_failure(args, result.as_ref().err(), stdout, stderr);
    result
}

/// Executes `eldur watch` until interrupted.
pub fn run_watch(args: &ConvertArgs, converter: &dyn Converter) -> anyhow::Result<()> {
    let (channel, _stop) = WatchChannel::new();
    let mut stdout = io::stdout();
    let mut stderr = io::stderr();
    run_watch_with_channel(args, converter, channel, &mut stdout, &mut stderr, None)
}

/// Executes `eldur watch` with an explicit [`WatchChannel`] and optional
/// per-cycle observer callback (for testing).
pub fn run_watch_with_channel(
    args: &ConvertArgs,
    converter: &dyn Converter,
    channel: WatchChannel,
    stdout: &mut dyn Write,
    stderr: &mut dyn Write,
    on_cycle: Option<&mut dyn FnMut(&ConvertOutcome)>,
) -> anyhow::Result<()> {
    let result = watch_cmd::execute_watch(args, converter, channel, stdout, stderr, on_cycle);
    report_json_failure(args, result.as_ref().err(), stdout, stderr);
    result
}

/// With `--message-format json` a failure is an `error` object on stdout;
/// the human `error:` line is the caller's to print, as it is for any other
/// error. Writing it is best effort: the failure itself is what is returned.
fn report_json_failure(
    args: &ConvertArgs,
    err: Option<&anyhow::Error>,
    stdout: &mut dyn Write,
    stderr: &mut dyn Write,
) {
    if let Some(err) = err
        && args.message_format == MessageFormat::Json
    {
        let _ = message::write_error(MessageFormat::Json, err, stdout, stderr);
    }
}

/// Executes `eldur check` using `qmllint` and `qml6` from `PATH`.
///
/// Validates all `.qml` files recursively under `args.dir` with `qmllint` and
/// loads every `Main.qml` under `args.dir` in `qml6` off-screen for 3 s, failing
/// on any diagnostic output or early non-zero exit.
pub fn run_check(args: &CheckArgs) -> anyhow::Result<()> {
    let mut stdout = io::stdout();
    let ok = check_dir_with_tools(&args.dir, &QmlTools::default(), &mut stdout)?;
    if !ok {
        bail!("QML validation failed for {}", args.dir.display());
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn viewport_parser_accepts_valid_and_rejects_invalid_specs() {
        assert_eq!(parse_viewport("1280x800"), Ok((1280.0, 800.0)));
        assert_eq!(parse_viewport("375X667"), Ok((375.0, 667.0)));
        assert_eq!(parse_viewport("800.5x600.25"), Ok((800.5, 600.25)));

        for bad in [
            "",
            "1280",
            "1280x",
            "x800",
            "1280x800x2",
            "0x800",
            "1280x0",
            "-100x200",
            "NaNx800",
            "infx800",
            "abcxdef",
        ] {
            assert!(
                parse_viewport(bad).is_err(),
                "expected viewport '{bad}' to fail"
            );
        }
    }

    #[test]
    fn size_parser_takes_bytes_or_a_binary_unit() {
        assert_eq!(parse_size("4096"), Ok(4096));
        assert_eq!(parse_size("512K"), Ok(512 * 1024));
        assert_eq!(parse_size("256m"), Ok(256 * 1024 * 1024));
        assert_eq!(parse_size("1G"), Ok(1024 * 1024 * 1024));
        assert_eq!(parse_size("2MiB"), Ok(2 * 1024 * 1024));
        for bad in [
            "",
            "0",
            "0M",
            "M",
            "1.5G",
            "-1M",
            "12X",
            "1MB",
            "18446744073709551615K",
        ] {
            assert!(parse_size(bad).is_err(), "expected size '{bad}' to fail");
        }
    }

    #[test]
    fn default_output_dir_uses_input_stem_next_to_input() {
        assert_eq!(
            default_output_dir(Path::new("page.html")),
            PathBuf::from("page_qml")
        );
        assert_eq!(
            default_output_dir(Path::new("examples/card.html")),
            PathBuf::from("examples/card_qml")
        );
        assert_eq!(
            default_output_dir(Path::new("/tmp/site/index.html")),
            PathBuf::from("/tmp/site/index_qml")
        );
    }
}
