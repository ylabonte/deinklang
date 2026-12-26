//! Deinklang: makes a microphone sound good in voice chats.

mod app;
mod cli;
mod panels;
#[cfg(test)]
mod preview;
mod spectrum;
mod theme;
mod widgets;
mod wizard;

use std::ffi::OsString;
use std::path::PathBuf;
use std::process::ExitCode;

use deinklang_engine::identity::ID;
use deinklang_service::config;
use deinklang_service::config::Config;

/// The help text.
fn usage() -> String {
    format!(
        "\
Usage: {ID} [COMMAND]

Without a command the window opens.

Commands:
  devices                     List the microphones that can be used
  headless [--seconds N]      Run without a window and print the meters
  process IN.wav OUT.wav      Run a 48 kHz recording through the chain

Options:
  --input ID                  Use this microphone (see `devices`)
  --config FILE               Use this configuration file
  -h, --help                  Show this help
"
    )
}

struct Arguments {
    command: Option<String>,
    /// File names, which need not be valid Unicode.
    positional: Vec<OsString>,
    input: Option<String>,
    config: Option<PathBuf>,
    seconds: Option<u64>,
}

fn parse(args: impl Iterator<Item = OsString>) -> Result<Option<Arguments>, String> {
    let mut parsed = Arguments {
        command: None,
        positional: Vec::new(),
        input: None,
        config: None,
        seconds: None,
    };
    let mut args = args.skip(1);
    while let Some(arg) = args.next() {
        let mut value = |name: &str| args.next().ok_or_else(|| format!("{name} needs a value"));
        let text = arg.to_string_lossy().into_owned();
        match text.as_str() {
            "-h" | "--help" => return Ok(None),
            "--input" => {
                parsed.input = Some(value("--input")?.to_string_lossy().into_owned());
            }
            "--config" => parsed.config = Some(value("--config")?.into()),
            "--seconds" => {
                parsed.seconds = Some(
                    value("--seconds")?
                        .to_str()
                        .and_then(|seconds| seconds.parse().ok())
                        .ok_or_else(|| "--seconds needs a whole number".to_owned())?,
                );
            }
            option if option.starts_with('-') => return Err(format!("unknown option {option}")),
            _ if parsed.command.is_none() => parsed.command = Some(text),
            _ => parsed.positional.push(arg),
        }
    }
    Ok(Some(parsed))
}

fn run(arguments: Arguments) -> Result<(), String> {
    let path = arguments.config.or_else(Config::path);
    let mut config = match &path {
        Some(path) => Config::load(path)?,
        None => Config::default(),
    };
    if arguments.input.is_some() {
        config.input = arguments.input;
    }

    match (
        arguments.command.as_deref(),
        arguments.positional.as_slice(),
    ) {
        (None, []) => app::run(config, path),
        (Some("devices"), []) => cli::devices(),
        (Some("headless"), []) => cli::headless(&config, arguments.seconds),
        (Some("process"), [input, output]) => {
            cli::process(&config, input.as_ref(), output.as_ref())
        }
        _ => Err(format!("unknown command\n\n{}", usage())),
    }
}

fn main() -> ExitCode {
    match parse(std::env::args_os()) {
        Ok(Some(arguments)) => match run(arguments) {
            Ok(()) => ExitCode::SUCCESS,
            Err(message) => {
                eprintln!("{ID}: {message}");
                ExitCode::FAILURE
            }
        },
        Ok(None) => {
            // If nobody reads the help there is nothing to do about it.
            let _ = std::io::Write::write_all(&mut std::io::stdout(), usage().as_bytes());
            ExitCode::SUCCESS
        }
        Err(message) => {
            eprintln!("{ID}: {message}\n\n{}", usage());
            ExitCode::FAILURE
        }
    }
}
