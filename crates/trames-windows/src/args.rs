// SPDX-License-Identifier: GPL-3.0-or-later
//! Argument validation and help have no registry, device or Runtime side effects.
use std::ffi::OsString;
pub const HELP: &str = "Trames for Windows (amd64 WHPX)\n\nUsage: trames <command>\n\nCommands:\n  doctor       Check native Windows/amd64 and WHPX availability\n  smoke        Check Runtime monitor, syscall, SIMD/TLS and page faults\n  run ELF [ARG...]  Run an amd64 Linux ELF\n  network      Manage named bridge networks (trames network --help)\n  env          Manage Linux environments (trames env --help)\n  --version    Show version\n  --help       Show help\n";
pub const ENV_HELP: &str = "Usage: trames env <command>\n\n  list                             List environments as JSON\n  create NAME [--distro alpine|debian] [--archive FILE] [--rootfs FILE [--sha256 HASH]] [--init shell|systemd]\n              [--cpus all|N] [--memory auto|SIZE] [--clipboard on|off]\n              [--packages standard|development|minimal] [--config FILE]\n  backup NAME FILE                 Back up a stopped environment\n  restore NAME FILE                Verify and restore with a fresh identity\n  import-store NAME DIR            Copy a stopped private store\n  setup NAME --init systemd       Prepare systemd without changing boot mode\n  remove NAME                     Permanently delete a stopped environment\n  run NAME [--cuda] [--kernel hosted] [--pty|--no-pty] [-- COMMAND [ARG...]]\n  run NAME [--cuda] --kernel guest (--offline|--outbound|--host [--publish tcp|udp,HOST:PORT,GUEST_PORT]...) [--shares] [--pty] [--cpus N] [--memory-mib N] -- /COMMAND [ARG...]\n  start|restart NAME [--cuda] --kernel guest (--offline|--outbound|--host [--publish tcp|udp,HOST:PORT,GUEST_PORT]...) [--shares] [--cpus N] [--memory-mib N]\n  start|restart NAME [--cuda] [--kernel hosted]  Use the saved kernel or override it for this launch\n  kernel NAME                      Show the launch profile and revision\n  kernel NAME set REVISION         Save a JSON profile from stdin for subsequent launches\n  stop NAME                        Stop and sync an environment\n  exec NAME [OPTIONS] [-- COMMAND [ARG...]]\n  shell NAME [OPTIONS]             Open a shell in a running environment\n  put NAME HOST GUEST [--executable]  Import a new file while stopped\n  publish NAME HOST:PORT GUEST_PORT [tcp|udp]\n  unpublish NAME HOST:PORT [tcp|udp]\n  grant NAME share ALIAS HOST ro|rw           Grant a Windows directory\n  grant NAME unshare ALIAS                    Revoke on next start\n  grant NAME [ports|clipboard on|off]         Show or update host grants\n  config                           Show or update cold configuration\n\n--cuda enables experimental NVIDIA access for this launch only. Use a trusted environment with Linux driver files installed.\nUse trames env exec --help or trames env config --help for details.\n";
pub const EXEC_HELP: &str = "Usage: trames env exec NAME [OPTIONS] [-- COMMAND [ARG...]]\n       trames env shell NAME [OPTIONS]\n\n  -t, --pty       Request the existing guest PTY\n  -T, --no-pty    Use separate binary stdin/stdout/stderr pipes\n  --user USER    Guest user (defaults to environment login)\n  --cwd PATH     Absolute guest working directory\n  --env KEY=VALUE Add a guest environment variable; repeatable\n\nDefault: PTY on a native console, byte pipes when redirected.\nNo COMMAND opens the environment's login shell. Start the environment first.\nCtrl+C and resize use the existing Runtime protocol; closing the connection\nterminates that command, leaving the resident environment running.\n";
pub const CONFIG_HELP: &str = "Usage: trames env config <command>\n\n  fields                       List editable fields and types as JSON\n  get NAME [KEY]               Show configuration and revision, or one value\n  set NAME KEY VALUE [KEY VALUE...] [--preview] [--revision HASH]\n\nValues accept JSON (2, true, null, \"auto\") or plain strings (4GiB, root).\n--preview validates and prints changes without saving.\n--revision rejects an update if another editor changed the configuration.\nChanges apply on the next start; running guests keep their current settings.\nAtomic example: set NAME network.mode bridge network.bridge NAME\nWhole-table JSON is also supported: set NAME network '{\"mode\":\"bridge\",\"bridge\":\"NAME\",\"publish\":[]}'\n";
pub const NETWORK_HELP: &str = "Usage: trames network <command>\n\n  ls [--json]\n  create NAME [--internal]\n  inspect NAME\n  remove NAME\n\nBridge mode uses Trames private networks. NAT enables outbound access;\n--internal retains bridge-local traffic and DNS without external forwarding.\n";
#[derive(Debug, Default, PartialEq, Eq)]
pub struct Exec {
    pub tty: Option<bool>,
    pub user: Option<String>,
    pub cwd: Option<String>,
    pub environment: Vec<String>,
    pub argv: Vec<String>,
}
impl Exec {
    pub fn parse(args: &[String]) -> Result<Self, String> {
        let mut result = Self::default();
        let mut at = 0;
        while at < args.len() {
            let flag = args[at].as_str();
            match flag {
                "--" => {
                    at += 1;
                    break;
                }
                "--pty" | "-t" | "--no-pty" | "-T" => {
                    if result.tty.is_some() {
                        return Err("choose --pty or --no-pty once".into());
                    }
                    result.tty = Some(matches!(flag, "--pty" | "-t"));
                }
                "--user" | "--cwd" | "--env" => {
                    at += 1;
                    let value = args
                        .get(at)
                        .ok_or_else(|| format!("{flag} requires a value"))?;
                    if value.is_empty() || value.contains('\0') {
                        return Err(format!("invalid {flag} value"));
                    }
                    match flag {
                        "--user" => {
                            if result.user.replace(value.clone()).is_some() {
                                return Err("--user repeated".into());
                            }
                        }
                        "--cwd" => {
                            if !value.starts_with('/') {
                                return Err("--cwd must be an absolute guest path".into());
                            }
                            if result.cwd.replace(value.clone()).is_some() {
                                return Err("--cwd repeated".into());
                            }
                        }
                        _ => {
                            let (key, _) =
                                value.split_once('=').ok_or("--env requires KEY=VALUE")?;
                            if key.is_empty()
                                || !key.bytes().enumerate().all(|(i, b)| {
                                    b == b'_'
                                        || b.is_ascii_alphabetic()
                                        || (i > 0 && b.is_ascii_digit())
                                })
                            {
                                return Err("invalid environment variable name".into());
                            }
                            result.environment.push(value.clone());
                        }
                    }
                }
                _ if flag.starts_with('-') => {
                    return Err(format!(
                        "unknown exec option {flag}; put guest arguments after --"
                    ));
                }
                _ => break,
            }
            at += 1;
        }
        result.argv = args[at..].to_vec();
        if result.argv.iter().any(|s| s.contains('\0')) {
            return Err("guest arguments contain NUL".into());
        }
        Ok(result)
    }
}
#[derive(Debug, Default, PartialEq, Eq)]
pub struct ConfigEdit {
    pub fields: Vec<(String, String)>,
    pub preview: bool,
    pub revision: Option<String>,
}
impl ConfigEdit {
    pub fn parse(args: &[String]) -> Result<Self, String> {
        let mut result = Self::default();
        let mut at = 0;
        while at < args.len() {
            match args[at].as_str() {
                "--preview" if !result.preview => result.preview = true,
                "--revision" if result.revision.is_none() && at + 1 < args.len() => {
                    at += 1;
                    result.revision = Some(args[at].clone());
                }
                key if !key.starts_with("--") && at + 1 < args.len() => {
                    if result.fields.iter().any(|(old, _)| old == key) {
                        return Err("configuration field repeated".into());
                    }
                    result.fields.push((key.into(), args[at + 1].clone()));
                    at += 1;
                }
                _ => return Err("invalid config options; use trames env config --help".into()),
            }
            at += 1;
        }
        if result.fields.is_empty() {
            return Err("config set requires KEY VALUE pairs".into());
        }
        Ok(result)
    }
}
/// Consume the launch-only grant next to NAME or --kernel MODE. Never
/// search the command or its arguments for host permissions.
pub fn cuda_launch<T: AsRef<str> + Clone>(
    args: &[T],
) -> Result<(bool, std::borrow::Cow<'_, [T]>), String> {
    use std::borrow::Cow;
    let leading = args.first().is_some_and(|s| s.as_ref() == "--cuda");
    let rest = &args[usize::from(leading)..];
    let pos = if matches!(rest, [flag, _, ..] if flag.as_ref() == "--kernel") {
        2
    } else {
        0
    };
    if rest.get(pos).is_some_and(|s| s.as_ref() == "--cuda") {
        if leading || rest.get(pos + 1).is_some_and(|s| s.as_ref() == "--cuda") {
            return Err("choose --cuda only once".into());
        }
        let mut options = rest.to_vec();
        options.remove(pos);
        Ok((true, Cow::Owned(options)))
    } else {
        Ok((leading, Cow::Borrowed(rest)))
    }
}

pub fn preflight(args: &[OsString]) -> Result<Option<&'static str>, String> {
    let args = args
        .iter()
        .map(|s| s.to_str().ok_or("arguments must be Unicode"))
        .collect::<Result<Vec<_>, _>>()?;
    let help = |s: &str| s == "--help" || s == "-h";
    match args.as_slice() {
        [] => Ok(Some(HELP)),
        [flag] if help(flag) => Ok(Some(HELP)),
        ["--version" | "-V" | "doctor" | "smoke"] => Ok(None),
        ["run", flag] if help(flag) => Ok(Some("Usage: trames run ELF [ARG...]\n")),
        ["run", _, ..] => Ok(None),
        ["network"] => Ok(Some(NETWORK_HELP)),
        ["network", flag] if help(flag) => Ok(Some(NETWORK_HELP)),
        ["network", _, flag] if help(flag) => Ok(Some(NETWORK_HELP)),
        ["network", "ls"]
        | ["network", "ls", "--json"]
        | ["network", "create" | "inspect" | "remove", _]
        | ["network", "create", _, "--internal"] => Ok(None),
        ["env", "grant", _, "share", _, _, "ro" | "rw"] | ["env", "grant", _, "unshare", _] => {
            Ok(None)
        }
        ["env", "grant", flag] if help(flag) => Ok(Some(ENV_HELP)),
        ["env", "grant", _] | ["env", "grant", _, "ports" | "clipboard", "on" | "off"] => Ok(None),
        ["env", "publish", _, _, _, rest @ ..] | ["env", "unpublish", _, _, rest @ ..]
            if rest.is_empty() || matches!(rest, ["tcp" | "udp"]) =>
        {
            Ok(None)
        }
        ["env"] => Ok(Some(ENV_HELP)),
        ["env", flag] if help(flag) => Ok(Some(ENV_HELP)),
        ["env", "config"] => Ok(Some(CONFIG_HELP)),
        ["env", "config", flag] if help(flag) => Ok(Some(CONFIG_HELP)),
        ["env", command, flag] if help(flag) => Ok(Some(if matches!(*command, "exec" | "shell") {
            EXEC_HELP
        } else {
            ENV_HELP
        })),
        ["env", "config", _, flag] if help(flag) => Ok(Some(CONFIG_HELP)),
        ["env", "backup" | "restore" | "import-store", _, _]
        | ["env", "list"]
        | ["env", "start" | "restart" | "stop" | "remove", _]
        | ["env" | "_manager", "kernel", _]
        | ["env" | "_manager", "kernel", _, "set", _]
        | ["env", "setup", _, "--init", "systemd"]
        | ["env", "put", _, _, _]
        | ["env", "put", _, _, _, "--executable"] => Ok(None),
        ["env", "create", _, rest @ ..] => {
            if !rest.len().is_multiple_of(2)
                || rest.as_chunks::<2>().0.iter().any(|p| {
                    !matches!(
                        p,
                        ["--init", "shell" | "systemd"]
                            | ["--packages", "standard" | "development" | "minimal"]
                            | ["--clipboard", "on" | "off"]
                    ) && !matches!(
                        p[0],
                        "--distro"
                            | "--archive"
                            | "--rootfs"
                            | "--sha256"
                            | "--cpus"
                            | "--memory"
                            | "--config"
                    )
                })
            {
                return Err("invalid create options; use trames env create --help".into());
            }
            Ok(None)
        }
        ["env", "start" | "restart", _, options @ ..] => {
            let (_, options) = cuda_launch(options)?;
            match options.as_ref() {
                [] | ["--kernel", "hosted"] | ["--kernel", "guest", ..] => Ok(None),
                _ => Err("invalid deployment; use trames env start --help".into()),
            }
        }
        ["env", "_boot", _, _, "--kernel", "guest", ..] => Ok(None),
        ["env", "run", _, options @ ..] => {
            cuda_launch(options)?;
            Ok(None)
        }
        ["env", "exec" | "shell", _, rest @ ..] => {
            Exec::parse(&rest.iter().map(|s| s.to_string()).collect::<Vec<_>>())?;
            Ok(None)
        }
        ["env", "config", "fields"]
        | ["env", "config", "get", _]
        | ["env", "config", "get", _, _] => Ok(None),
        ["env", "config", "set", _, rest @ ..] => {
            ConfigEdit::parse(&rest.iter().map(|s| s.to_string()).collect::<Vec<_>>())?;
            Ok(None)
        }
        ["_manager", "permission", _, "ports" | "clipboard", "on" | "off", _] => Ok(None),
        ["_manager", "snapshot"]
        | ["_manager", "save" | "validate", _]
        | ["env", "_boot", _, _] => Ok(None),
        _ => Err("invalid command or arguments; use trames --help or trames env --help".into()),
    }
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn missing_command_defers_to_the_resident_login_shell() {
        assert!(Exec::parse(&[]).unwrap().argv.is_empty());
        assert!(Exec::parse(&["--pty".into()]).unwrap().argv.is_empty());
        assert_eq!(
            Exec::parse(&["--".into(), "/bin/sh".into()]).unwrap().argv,
            ["/bin/sh"]
        );
    }

    #[test]
    fn guest_arguments_after_separator_remain_literal() {
        let args = [
            "--no-pty",
            "--env",
            "X=a=b",
            "--",
            "/bin/printf",
            "--help",
            "$HOME",
            "a b",
            "中🚀",
        ]
        .map(str::to_owned);
        let parsed = Exec::parse(&args).unwrap();
        assert_eq!(parsed.tty, Some(false));
        assert_eq!(parsed.environment, ["X=a=b"]);
        assert_eq!(parsed.argv, args[4..]);
    }
    #[test]
    fn cold_config_pairs_are_one_patch_and_share_the_offline_parser() {
        let args = [
            "network.mode",
            "bridge",
            "network.bridge",
            "work",
            "--preview",
            "--revision",
            "base",
        ]
        .map(str::to_owned);
        let parsed = ConfigEdit::parse(&args).unwrap();
        assert_eq!(
            parsed.fields,
            [
                ("network.mode".into(), "bridge".into()),
                ("network.bridge".into(), "work".into())
            ]
        );
        assert!(parsed.preview);
        assert_eq!(parsed.revision.as_deref(), Some("base"));
        for args in [
            vec!["network.mode"],
            vec!["network.mode", "host", "network.mode", "none"],
            vec!["--preview"],
        ] {
            assert!(
                ConfigEdit::parse(&args.into_iter().map(str::to_owned).collect::<Vec<_>>())
                    .is_err()
            );
        }
    }
    #[test]
    fn boot_and_removal_commands_are_validated_before_opening_the_registry() {
        for args in [
            "env create demo --distro debian --init systemd --packages development --cpus 2 --memory 4GiB --clipboard off",
            "env create demo --config env.toml",
            "env restore demo demo.tar.gz",
            "env import-store demo store",
            "env backup demo demo.tar.gz",
            "env create demo --init shell --distro alpine",
            "env setup demo --init systemd",
            "env kernel demo",
            "_manager kernel demo set revision",
            "env restart demo",
            "env restart demo --kernel hosted",
            "env start demo --cuda",
            "env restart demo --kernel hosted --cuda",
            "env start demo --cuda --kernel guest --offline",
            "env remove demo",
        ] {
            let argv = args
                .split_whitespace()
                .map(OsString::from)
                .collect::<Vec<_>>();
            assert_eq!(preflight(&argv), Ok(None));
        }
    }

    #[test]
    fn cuda_grant_never_comes_from_guest_arguments() {
        for args in [
            vec!["--", "--cuda"],
            vec!["/bin/echo", "--cuda"],
            vec!["--kernel", "hosted", "--", "/bin/sh", "--cuda"],
            vec![
                "--kernel",
                "guest",
                "--offline",
                "--",
                "/bin/echo",
                "--cuda",
            ],
        ] {
            let (granted, rest) = cuda_launch(&args).unwrap();
            assert!(!granted);
            assert_eq!(rest.as_ref(), args);
        }
        for args in [
            ["--cuda", "--kernel", "hosted", "--", "--cuda"],
            ["--kernel", "hosted", "--cuda", "--", "--cuda"],
        ] {
            let (granted, rest) = cuda_launch(&args).unwrap();
            assert!(granted);
            assert_eq!(rest.as_ref(), ["--kernel", "hosted", "--", "--cuda"]);
        }
    }

    #[test]
    fn command_help_and_syntax_do_not_need_a_registry() {
        for args in [
            vec!["env"],
            vec!["network", "--help"],
            vec!["network", "create", "--help"],
            vec!["env", "exec", "--help"],
            vec!["env", "config", "--help"],
            vec!["env", "config", "set", "--help"],
        ] {
            assert!(
                preflight(&args.into_iter().map(OsString::from).collect::<Vec<_>>())
                    .unwrap()
                    .is_some()
            );
        }
        for args in [
            vec!["env", "stop"],
            vec!["env", "start", "demo", "--cuda", "--cuda"],
            vec![
                "env", "run", "demo", "--cuda", "--kernel", "guest", "--cuda",
            ],
            vec!["env", "exec", "demo", "--cuda"],
            vec!["env", "remove"],
            vec!["env", "restore", "demo"],
            vec!["env", "create", "demo", "--packages", "unknown"],
            vec!["env", "create", "x", "--init", "bad"],
            vec!["env", "exec", "x", "--cwd", "relative"],
            vec!["env", "create", "x", "--distro"],
            vec!["env", "exec", "x", "-t", "-T"],
        ] {
            assert!(preflight(&args.into_iter().map(OsString::from).collect::<Vec<_>>()).is_err());
        }
    }
}
