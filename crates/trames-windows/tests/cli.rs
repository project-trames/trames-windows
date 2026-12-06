// SPDX-License-Identifier: GPL-3.0-or-later
use std::process::Command;
#[test]
fn help_version_and_invalid_argv_do_not_require_a_hypervisor() {
    let exe = env!("CARGO_BIN_EXE_trames");
    for arg in ["--help", "--version"] {
        let result = Command::new(exe).arg(arg).output().unwrap();
        assert!(
            result.status.success(),
            "{}",
            String::from_utf8_lossy(&result.stderr)
        );
        assert!(!result.stdout.is_empty());
        assert!(result.stderr.is_empty());
    }
    let result = Command::new(exe)
        .args(["smoke", "unexpected"])
        .output()
        .unwrap();
    assert_eq!(result.status.code(), Some(2));
    assert!(result.stdout.is_empty());
}
