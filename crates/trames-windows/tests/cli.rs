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

#[test]
fn public_subcommand_help_and_syntax_errors_do_not_open_the_registry() {
    let root = std::env::temp_dir().join(format!("trames-help-unused-{}", std::process::id()));
    assert!(!root.exists());
    for args in [
        vec!["env"],
        vec!["env", "exec", "--help"],
        vec!["env", "shell", "--help"],
        vec!["env", "config", "--help"],
        vec!["env", "config", "set", "--help"],
    ] {
        let result = Command::new(env!("CARGO_BIN_EXE_trames"))
            .args(args)
            .env("TRAMES_HOME", &root)
            .output()
            .unwrap();
        assert!(result.status.success(), "{:?}", result);
        assert!(!result.stdout.is_empty());
    }
    for args in [
        vec!["env", "exec", "x", "--cwd", "relative"],
        vec!["env", "create", "x", "--distro"],
        vec![
            "env",
            "config",
            "set",
            "x",
            "resources.cpus",
            "2",
            "--bogus",
        ],
    ] {
        let result = Command::new(env!("CARGO_BIN_EXE_trames"))
            .args(args)
            .env("TRAMES_HOME", &root)
            .output()
            .unwrap();
        assert_eq!(result.status.code(), Some(2));
    }
    assert!(!root.exists());
}
