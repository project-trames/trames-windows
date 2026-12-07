// SPDX-License-Identifier: GPL-3.0-or-later
#![cfg_attr(windows, feature(windows_process_extensions_inherit_handles))]
#![recursion_limit = "512"]
const HELP: &str = "Trames for Windows (amd64 WHPX)\n\nUsage: trames <command>\n\nCommands:\n  doctor       Check native Windows/amd64 and WHPX availability\n  smoke        Run Runtime monitor, syscall, SIMD/TLS and page-fault checks\n  run <elf>    Run an amd64 Linux ELF\n  env          Create, start, stop, run, exec, list or import files into environments\n  --version    Show version\n  --help       Show help\n\n";
fn main() -> std::process::ExitCode {
    let args: Vec<_> = std::env::args_os().skip(1).collect();
    let result = match args.as_slice() {
        [] => {
            print!("{HELP}");
            Ok(0)
        }
        [arg] if arg == "--help" || arg == "-h" => {
            print!("{HELP}");
            Ok(0)
        }
        [arg] if arg == "--version" || arg == "-V" => {
            println!("trames-windows {}", env!("CARGO_PKG_VERSION"));
            Ok(0)
        }
        [arg] if arg == "doctor" => trames_whpx::probe().map(|report| {
            println!("{report}");
            0
        }),
        [arg] if arg == "smoke" => smoke().map(|_| 0),
        [command, args @ ..] if command == "run" => run(args),
        [command, args @ ..] if command == "env" || command == "_manager" => {
            product(args, command == "_manager")
        }
        _ => {
            eprintln!("invalid command; use trames --help");
            std::process::exit(2);
        }
    };
    match result {
        Ok(code) => std::process::ExitCode::from(code),
        Err(error) => {
            eprintln!("trames: {error}");
            std::process::ExitCode::FAILURE
        }
    }
}
#[cfg(all(windows, target_arch = "x86_64"))]
mod smoke;
#[cfg(all(windows, target_arch = "x86_64"))]
fn smoke() -> trames_whpx::Result<()> {
    smoke::run()
}
#[cfg(not(all(windows, target_arch = "x86_64")))]
fn smoke() -> trames_whpx::Result<()> {
    trames_whpx::probe().map(|_| ())
}

#[cfg(all(windows, target_arch = "x86_64"))]
mod console;
#[cfg(all(windows, target_arch = "x86_64"))]
mod run;
#[cfg(all(windows, target_arch = "x86_64"))]
fn run(args: &[std::ffi::OsString]) -> trames_whpx::Result<u8> {
    run::run(args)
}
#[cfg(not(all(windows, target_arch = "x86_64")))]
fn run(_: &[std::ffi::OsString]) -> trames_whpx::Result<u8> {
    trames_whpx::probe().map(|_| 0)
}

#[cfg(all(windows, target_arch = "x86_64"))]
mod memory;
#[cfg(all(windows, target_arch = "x86_64"))]
mod product;
#[cfg(all(windows, target_arch = "x86_64"))]
fn product(args: &[std::ffi::OsString], manager: bool) -> trames_whpx::Result<u8> {
    product::dispatch(args, manager).map_err(|error| trames_whpx::Error(error.to_string()))
}
#[cfg(not(all(windows, target_arch = "x86_64")))]
fn product(_: &[std::ffi::OsString], _: bool) -> trames_whpx::Result<u8> {
    trames_whpx::probe().map(|_| 0)
}

#[cfg(all(windows, target_arch = "x86_64"))]
mod control;
#[cfg(all(windows, target_arch = "x86_64"))]
mod native;
#[cfg(all(windows, target_arch = "x86_64"))]
mod services;

#[cfg(all(windows, target_arch = "x86_64"))]
mod manager;
