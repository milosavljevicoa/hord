use std::env;
use std::process::ExitCode;

use hord::app::{App, Launch, event_loop};
use hord::cli::{self, Invocation};
use hord::config::Folders;
use hord::store::{Store, StorePaths};
use hord::{APP_NAME, terminal};

const USAGE_ERROR: u8 = 2;

fn main() -> ExitCode {
    let config_path = |folders: &Folders| folders.config.join("config.toml");
    let options = match cli::parse_args(env::args_os().skip(1)) {
        Ok(Invocation::Help) => {
            println!("{}", cli::usage());
            return ExitCode::SUCCESS;
        }
        Ok(Invocation::Version) => {
            println!("{APP_NAME} {}", env!("CARGO_PKG_VERSION"));
            return ExitCode::SUCCESS;
        }
        Ok(Invocation::Open(options)) => options,
        Ok(Invocation::Add(new)) => {
            let path = config_path(&Folders::from_environment());
            return match cli::add(&new, &path) {
                Ok(()) => {
                    println!("Saved connection `{}` in {}", new.name, path.display());
                    ExitCode::SUCCESS
                }
                Err(error) => fail(&error),
            };
        }
        Err(error) => {
            eprintln!("{APP_NAME}: {error}\n\n{}", cli::usage());
            return ExitCode::from(USAGE_ERROR);
        }
    };

    let folders = Folders::from_environment();
    let launch = match cli::resolve(options, &config_path(&folders)) {
        Ok(launch) => launch,
        Err(error) => return fail(&error),
    };

    match run(launch, StorePaths::in_folders(&folders)) {
        Ok(()) => ExitCode::SUCCESS,
        Err(error) => fail(&error),
    }
}

fn run(launch: Launch, store_paths: StorePaths) -> std::io::Result<()> {
    let runtime = tokio::runtime::Builder::new_multi_thread()
        .worker_threads(2)
        .enable_all()
        .build()?;
    let mut store = Store::open(store_paths)?;
    let (app, commands) = App::new(launch);

    let mut terminal = terminal::init()?;
    let result = runtime.block_on(event_loop::run(&mut terminal, app, commands, &mut store));
    drop(terminal);
    terminal::restore();

    // A blocking DNS lookup cannot be aborted, and must not delay the exit.
    runtime.shutdown_background();
    if let Err(error) = store.finish() {
        eprintln!("{APP_NAME}: {error}");
    }
    result
}

fn fail(error: &dyn std::error::Error) -> ExitCode {
    eprintln!("{APP_NAME}: {error}");
    ExitCode::FAILURE
}
