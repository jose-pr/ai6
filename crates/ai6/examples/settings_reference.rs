//! Writes what the repository generates from the settings' declarations and from the shapes of
//! `ai6::wire`; `--check` writes nothing and fails when any of it differs. `--models` takes only
//! the app's wire models, `clients/outer-office/lib/wire/*.g.dart`. `--root DIR` works on a copy
//! of the repository.

use std::path::PathBuf;
use std::process::ExitCode;

fn main() -> ExitCode {
    let mut check = false;
    let mut models = false;
    let mut root = PathBuf::from(concat!(env!("CARGO_MANIFEST_DIR"), "/../.."));
    let mut arguments = std::env::args().skip(1);
    while let Some(argument) = arguments.next() {
        match (argument.as_str(), arguments.len()) {
            ("--check", _) => check = true,
            ("--models", _) => models = true,
            ("--root", 1..) => root = arguments.next().map(PathBuf::from).unwrap_or(root),
            _ => {
                eprintln!("usage: settings_reference [--check] [--models] [--root DIR]");
                return ExitCode::from(2);
            }
        }
    }
    let result = if check {
        let stale = if models {
            ai6::settings::reference::stale_models(&root)
        } else {
            ai6::settings::reference::stale(&root)
        };
        stale.map(|stale| {
            for path in &stale {
                eprintln!("{path} is not what the declarations say");
            }
            stale.is_empty()
        })
    } else if models {
        ai6::settings::reference::write_models(&root).map(|()| true)
    } else {
        ai6::settings::reference::write(&root).map(|()| true)
    };
    match result {
        Ok(true) => ExitCode::SUCCESS,
        Ok(false) => {
            eprintln!("run: cargo run -p ai6 --features cli --example settings_reference");
            ExitCode::FAILURE
        }
        Err(why) => {
            eprintln!("{why}");
            ExitCode::FAILURE
        }
    }
}
