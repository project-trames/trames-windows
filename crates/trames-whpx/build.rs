// SPDX-License-Identifier: GPL-3.0-or-later
use std::{env, path::PathBuf, process::Command};
fn run(command: &mut Command) {
    assert!(
        command.status().expect("guest fixture tool").success(),
        "guest fixture build failed"
    );
}
fn main() {
    println!("cargo:rerun-if-env-changed=TRAMES_X86_CLANG");
    println!("cargo:rerun-if-changed=../../tests/guest/session.S");
    let out = PathBuf::from(env::var_os("OUT_DIR").unwrap());
    let sysroot = Command::new(env::var_os("RUSTC").unwrap())
        .args(["--print", "sysroot"])
        .output()
        .unwrap();
    assert!(sysroot.status.success());
    let host = env::var("HOST").unwrap();
    let name = if host.contains("windows") {
        "rust-lld.exe"
    } else {
        "rust-lld"
    };
    let linker = PathBuf::from(String::from_utf8(sysroot.stdout).unwrap().trim())
        .join(format!("lib/rustlib/{host}/bin/{name}"));
    run(
        Command::new(env::var_os("TRAMES_X86_CLANG").unwrap_or_else(|| "clang".into()))
            .args([
                "--target=x86_64-linux-gnu",
                "-c",
                "../../tests/guest/session.S",
                "-o",
            ])
            .arg(out.join("session.o")),
    );
    run(Command::new(linker)
        .args([
            "-flavor",
            "gnu",
            "-m",
            "elf_x86_64",
            "-static",
            "--build-id=none",
            "-e",
            "_start",
            "-o",
        ])
        .arg(out.join("session.elf"))
        .arg(out.join("session.o")));
}
