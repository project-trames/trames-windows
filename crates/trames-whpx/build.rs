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
    for name in [
        "session",
        "stdio",
        "cancel-stdio",
        "mailbox-probe",
        "yield",
        "mm-shootdown",
        "avx-vnni",
    ] {
        println!("cargo:rerun-if-changed=../../tests/guest/{name}.S");
    }
    println!("cargo:rerun-if-changed=../../runtime/tests/abi/vdso-amd64.c");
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
    for name in [
        "session",
        "stdio",
        "cancel-stdio",
        "vdso",
        "mailbox-probe",
        "yield",
        "mm-shootdown",
        "avx-vnni",
    ] {
        let source = if name == "vdso" {
            "../../runtime/tests/abi/vdso-amd64.c".to_owned()
        } else {
            format!("../../tests/guest/{name}.S")
        };
        run(
            Command::new(env::var_os("TRAMES_X86_CLANG").unwrap_or_else(|| "clang".into()))
                .args([
                    "--target=x86_64-linux-gnu",
                    "-c",
                    &source,
                    "-O2",
                    "-ffreestanding",
                    "-fno-pic",
                    "-fno-pie",
                    "-fno-stack-protector",
                    "-fno-builtin",
                    "-mno-sse",
                    "-mno-mmx",
                    "-o",
                ])
                .arg(out.join(format!("{name}.o"))),
        );
        if name == "mailbox-probe" {
            run(Command::new(&linker)
                .args([
                    "-flavor",
                    "gnu",
                    "-m",
                    "elf_x86_64",
                    "-Ttext=0",
                    "--image-base=0",
                    "--oformat=binary",
                    "-e",
                    "_start",
                    "-o",
                ])
                .arg(out.join("mailbox-probe.bin"))
                .arg(out.join("mailbox-probe.o")));
            continue;
        }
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
            .arg(out.join(format!("{name}.elf")))
            .arg(out.join(format!("{name}.o"))));
    }
}
