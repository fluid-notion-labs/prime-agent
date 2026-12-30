//! Process logging: one `tracing` subscriber with the usual `RUST_LOG` filter.
//!
//! `RUST_LOG` takes the standard `EnvFilter` syntax, for example
//! `RUST_LOG=pa_merida=debug,pa_core=info,gpui=warn`. With it unset only
//! warnings and errors print. Output goes to stderr, or to the file named by
//! `PA_MERIDA_LOG_FILE`. Every line carries a timestamp and the thread name.
//! `PA_MERIDA_TRACE_FACET=1` adds the `pa_merida::facet` target at info and
//! `PA_MERIDA_STALL_MS=<n>` adds `pa_merida::stall` at debug, so the older
//! switches keep working without `RUST_LOG`.

use tracing_subscriber::filter::LevelFilter;
use tracing_subscriber::fmt::format::FmtSpan;
use tracing_subscriber::EnvFilter;

/// Environment variable naming a file to log to instead of stderr.
pub const LOG_FILE_ENV: &str = "PA_MERIDA_LOG_FILE";

/// Install the global subscriber. Call once, first thing in `main`.
pub fn init() {
    let mut filter = EnvFilter::builder()
        .with_default_directive(LevelFilter::WARN.into())
        .from_env_lossy();
    if crate::facet_trace::enabled() {
        filter = filter.add_directive("pa_merida::facet=info".parse().expect("static directive"));
    }
    if crate::stall_watch::configured_threshold().is_some() {
        filter = filter.add_directive("pa_merida::stall=debug".parse().expect("static directive"));
    }
    let builder = tracing_subscriber::fmt()
        .with_env_filter(filter)
        .with_thread_names(true)
        .with_span_events(FmtSpan::CLOSE);
    let file = std::env::var_os(LOG_FILE_ENV).map(|path| {
        std::fs::OpenOptions::new()
            .create(true)
            .append(true)
            .open(path)
    });
    let result = match file {
        Some(Ok(file)) => builder
            .with_ansi(false)
            .with_writer(std::sync::Mutex::new(file))
            .try_init(),
        Some(Err(error)) => {
            eprintln!("pa-merida: cannot open {LOG_FILE_ENV}: {error}");
            builder.with_writer(std::io::stderr).try_init()
        }
        None => builder.with_writer(std::io::stderr).try_init(),
    };
    if let Err(error) = result {
        eprintln!("pa-merida: logging not installed: {error}");
    }
}
