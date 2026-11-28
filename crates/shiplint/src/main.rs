use std::process::ExitCode;

use clap::Parser;

fn main() -> ExitCode {
    // A parser panic is reported as a malformed artifact, so its backtrace is not printed.
    let default_hook = std::panic::take_hook();
    std::panic::set_hook(Box::new(move |info| {
        if std::thread::current().name() != Some(shiplint::unpack::THREAD_NAME) {
            default_hook(info);
        }
    }));
    let cli = match shiplint::cli::Cli::try_parse() {
        Ok(cli) => cli,
        Err(e) => {
            // --help and --version are not errors; clap reports usage errors with code 2.
            let _ = e.print();
            return ExitCode::from(if e.use_stderr() {
                shiplint::exit::ERROR
            } else {
                shiplint::exit::OK
            });
        }
    };
    ExitCode::from(shiplint::cli::run(cli))
}
