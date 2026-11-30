mod anc;
mod args;
mod battery;
mod commands;
mod exchange;
mod gestures;
mod monitor;
mod render;
mod replay;
mod timer;
mod watch;

use args::{Command, Format, Options, Parsed};
use std::io::{self, Write};
use std::process::ExitCode;

const EXIT_FAILURE: u8 = 1;
const EXIT_USAGE: u8 = 2;
const EXIT_PARTIAL: u8 = 3;

fn main() -> ExitCode {
    #[cfg(all(feature = "native", target_os = "macos"))]
    {
        bluevia_iobluetooth::with_main_run_loop(run_cli)
    }
    #[cfg(not(all(feature = "native", target_os = "macos")))]
    run_cli()
}

#[tokio::main]
async fn run_cli() -> ExitCode {
    let argv: Vec<String> = std::env::args().skip(1).collect();
    let options = match args::parse(argv.iter().cloned()) {
        Ok(Parsed::Run(options)) => options,
        Ok(Parsed::Help(topic)) => {
            print!("{}", topic.help());
            return ExitCode::SUCCESS;
        }
        Err(error) => {
            eprintln!("bluevia: {}", error.message);
            eprintln!("Run '{}' for usage.", error.topic.help_command());
            let format = args::requested_format(&argv);
            if format != Format::Text {
                // Best effort: the exit status already reports the usage error.
                let _ = render::usage_failure(&mut io::stdout().lock(), format, &error);
            }
            return ExitCode::from(EXIT_USAGE);
        }
    };
    match options.command {
        Command::Watch { .. } => run_watch(options).await,
        Command::Exchange { .. } => run_exchange(options).await,
        Command::Monitor { .. } => run_monitor(options).await,
        _ => run(options).await,
    }
}

async fn run(options: Options) -> ExitCode {
    let backend = commands::backend_for(&options.command, &options.source);
    let outcome = match commands::execute(options.command, &options.source).await {
        Ok(outcome) => outcome,
        Err(failure) => {
            let _ = render::failure_text(&mut io::stderr().lock(), &failure);
            if options.format == Format::Json {
                let _ = render::failure(&mut io::stdout().lock(), backend, &failure);
            }
            return ExitCode::from(EXIT_FAILURE);
        }
    };
    let rendered = render::outcome(
        &mut io::stdout().lock(),
        &mut io::stderr().lock(),
        options.format,
        backend,
        &outcome,
    )
    .and_then(|()| io::stdout().flush());
    if let Err(error) = rendered {
        eprintln!("bluevia: writing output failed: {error}");
        return ExitCode::from(EXIT_FAILURE);
    }
    if !outcome.complete() {
        eprintln!("bluevia: incomplete result; the output lists what failed");
        return ExitCode::from(EXIT_PARTIAL);
    }
    ExitCode::SUCCESS
}

async fn run_watch(options: Options) -> ExitCode {
    let Command::Watch {
        id,
        target,
        session,
        duration,
    } = options.command
    else {
        unreachable!("run_watch is only called for watch");
    };
    let backend = commands::backend_name(&options.source);
    let format = options.format;
    let mut sink = |event: watch::WatchEvent<'_>| {
        render::watch_event(
            &mut io::stdout().lock(),
            &mut io::stderr().lock(),
            format,
            backend,
            &event,
        )
    };
    let summary = watch::watch(
        &options.source,
        &id,
        target,
        session,
        duration,
        ctrl_c(),
        &mut sink,
    )
    .await;
    let _ = render::watch_end(
        &mut io::stdout().lock(),
        &mut io::stderr().lock(),
        format,
        backend,
        &summary,
    );
    if !summary.succeeded() {
        ExitCode::from(EXIT_FAILURE)
    } else if summary.cleanup_error.is_some() {
        ExitCode::from(EXIT_PARTIAL)
    } else {
        ExitCode::SUCCESS
    }
}

/// Resolves when Ctrl-C arrives. Without a handler Ctrl-C would kill the process before
/// cleanup; if installing it fails, never resolve rather than treat that as an interrupt.
async fn run_monitor(options: Options) -> ExitCode {
    let Command::Monitor {
        id,
        session,
        duration,
    } = &options.command
    else {
        unreachable!("run_monitor is only called for monitor");
    };
    let backend = commands::backend_for(&options.command, &options.source);
    let format = options.format;
    let mut sink = |event: monitor::MonitorEvent<'_>| {
        render::monitor_event(
            &mut io::stdout().lock(),
            &mut io::stderr().lock(),
            format,
            backend,
            &event,
        )
    };
    let summary = monitor::monitor(
        &options.source,
        id,
        *session,
        *duration,
        ctrl_c(),
        &mut sink,
    )
    .await;
    let _ = render::monitor_end(
        &mut io::stdout().lock(),
        &mut io::stderr().lock(),
        format,
        backend,
        &summary,
    );
    if !summary.succeeded() {
        ExitCode::from(EXIT_FAILURE)
    } else if summary.cleanup_error.is_some() {
        ExitCode::from(EXIT_PARTIAL)
    } else {
        ExitCode::SUCCESS
    }
}

async fn ctrl_c() {
    if tokio::signal::ctrl_c().await.is_err() {
        std::future::pending::<()>().await;
    }
}

async fn run_exchange(options: Options) -> ExitCode {
    let Command::Exchange {
        id,
        session,
        script: path,
        dry_run,
    } = options.command
    else {
        unreachable!("run_exchange is only called for exchange");
    };
    let script = match std::fs::read_to_string(&path)
        .map_err(|error| format!("cannot read: {error}"))
        .and_then(|text| exchange::parse_script(&text))
    {
        Ok(script) => script,
        Err(message) => {
            eprintln!("bluevia: script {}: {message}", path.display());
            return ExitCode::from(EXIT_USAGE);
        }
    };
    if dry_run {
        print!("{}", exchange::plan(&id, &script));
        return ExitCode::SUCCESS;
    }
    let backend = commands::backend_name(&options.source);
    let format = options.format;
    let mut sink = |event: exchange::ExchangeEvent<'_>| {
        render::exchange_event(
            &mut io::stdout().lock(),
            &mut io::stderr().lock(),
            format,
            backend,
            &event,
        )
    };
    let summary =
        exchange::exchange(&options.source, &id, session, &script, ctrl_c(), &mut sink).await;
    let _ = render::exchange_end(
        &mut io::stdout().lock(),
        &mut io::stderr().lock(),
        format,
        backend,
        &summary,
    );
    if !summary.succeeded() {
        ExitCode::from(EXIT_FAILURE)
    } else if summary.cleanup_error.is_some() {
        ExitCode::from(EXIT_PARTIAL)
    } else {
        ExitCode::SUCCESS
    }
}

#[cfg(test)]
mod tests;
