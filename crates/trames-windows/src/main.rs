// SPDX-License-Identifier: GPL-3.0-or-later
const HELP: &str = "Trames for Windows (amd64 WHPX bring-up)\n\nUsage: trames <command>\n\nCommands:\n  doctor       Check native Windows/amd64 and WHPX availability\n  smoke        Run Runtime monitor, syscall, SIMD/TLS and page-fault checks\n  --version    Show version\n  --help       Show help\n\nFull Linux sessions and distribution management are not connected yet.\n";
fn main() {
    let args: Vec<_> = std::env::args_os().skip(1).collect();
    let result = match args.as_slice() {
        [] => {
            print!("{HELP}");
            Ok(())
        }
        [arg] if arg == "--help" || arg == "-h" => {
            print!("{HELP}");
            Ok(())
        }
        [arg] if arg == "--version" || arg == "-V" => {
            println!("trames-windows {}", env!("CARGO_PKG_VERSION"));
            Ok(())
        }
        [arg] if arg == "doctor" => trames_whpx::probe().map(|report| println!("{report}")),
        [arg] if arg == "smoke" => smoke(),
        _ => {
            eprintln!("invalid command; use trames --help");
            std::process::exit(2);
        }
    };
    if let Err(error) = result {
        eprintln!("trames: {error}");
        std::process::exit(1);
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
