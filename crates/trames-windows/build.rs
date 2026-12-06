// SPDX-License-Identifier: GPL-3.0-or-later
use std::{env, path::PathBuf, process::Command};
fn run(command: &mut Command) {
    assert!(
        command
            .status()
            .expect("run fixture assembler/linker")
            .success(),
        "fixture assembler/linker failed"
    );
}
fn main() {
    println!("cargo:rerun-if-changed=../../tests/guest/smoke.S");
    println!("cargo:rerun-if-changed=../../tests/guest/tty.S");
    println!("cargo:rerun-if-env-changed=TRAMES_X86_CLANG");
    let out = PathBuf::from(env::var_os("OUT_DIR").unwrap());
    let root = Command::new(env::var_os("RUSTC").unwrap())
        .args(["--print", "sysroot"])
        .output()
        .unwrap();
    assert!(root.status.success());
    let host = env::var("HOST").unwrap();
    let linker = if host.contains("windows") {
        "rust-lld.exe"
    } else {
        "rust-lld"
    };
    let linker = PathBuf::from(String::from_utf8(root.stdout).unwrap().trim())
        .join(format!("lib/rustlib/{host}/bin/{linker}"));
    run(
        Command::new(env::var_os("TRAMES_X86_CLANG").unwrap_or_else(|| "clang".into()))
            .args([
                "--target=x86_64-linux-gnu",
                "-c",
                "../../tests/guest/smoke.S",
                "-o",
            ])
            .arg(out.join("smoke.o")),
    );
    run(Command::new(&linker)
        .args([
            "-flavor",
            "gnu",
            "-m",
            "elf_x86_64",
            "-Ttext=0x400000",
            "--oformat=binary",
            "-e",
            "_start",
            "-o",
        ])
        .arg(out.join("smoke.bin"))
        .arg(out.join("smoke.o")));
    run(
        Command::new(env::var_os("TRAMES_X86_CLANG").unwrap_or_else(|| "clang".into()))
            .args([
                "--target=x86_64-linux-gnu",
                "-c",
                "../../tests/guest/tty.S",
                "-o",
            ])
            .arg(out.join("tty.o")),
    );
    run(Command::new(&linker)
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
        .arg(out.join("tty.elf"))
        .arg(out.join("tty.o")));
    assert_eq!(
        std::fs::metadata(out.join("smoke.bin")).unwrap().len(),
        4096
    );
}
