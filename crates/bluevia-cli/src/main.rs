mod args;
mod commands;
mod render;
mod replay;
mod watch;

use args::{Command, Format, Options, Parsed};
use std::io::{self, Write};
use std::process::ExitCode;

const EXIT_FAILURE: u8 = 1;
const EXIT_USAGE: u8 = 2;
const EXIT_PARTIAL: u8 = 3;

#[tokio::main]
async fn main() -> ExitCode {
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
    if matches!(options.command, Command::Watch { .. }) {
        run_watch(options).await
    } else {
        run(options).await
    }
}

async fn run(options: Options) -> ExitCode {
    let backend = commands::backend_name(&options.source);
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
    let interrupt = async {
        // Without a handler Ctrl-C would kill the process before cleanup. If installing it
        // fails, keep watching rather than treating that as an interrupt.
        if tokio::signal::ctrl_c().await.is_err() {
            std::future::pending::<()>().await;
        }
    };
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
        interrupt,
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

#[cfg(test)]
mod tests;
