// SPDX-License-Identifier: GPL-3.0-or-later
//! Windows launch preferences live beside owner grants, outside the Linux disk.
//! They request devices. Only the resident's current grants can authorize them.
use super::{selected, validate, Result};
use serde::{Deserialize, Serialize};
use std::{
    fs,
    io::{self, Read},
    path::Path,
};
use trames_distro::{
    environment::{Manifest, NetworkMode},
    registry::{self, Registry},
    resident::Foreground,
};

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub(super) enum Kernel {
    Hosted,
    Guest,
}

#[derive(Clone, Copy, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
enum Network {
    Offline,
    Outbound,
    Host,
}

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct Profile {
    kernel: Kernel,
    #[serde(default)]
    cpus: Option<usize>,
    #[serde(default)]
    memory_mib: Option<u64>,
    network: Network,
    shares: bool,
    publish: Vec<String>,
}

const FILE: &str = "deployment.json";
fn available() -> usize {
    std::thread::available_parallelism().map_or(1, usize::from)
}
impl Profile {
    pub(super) fn defaults(c: &Manifest) -> Self {
        Self {
            kernel: Kernel::Hosted,
            cpus: None,
            memory_mib: None,
            network: if c.network.mode == NetworkMode::Host {
                Network::Outbound
            } else {
                Network::Offline
            },
            shares: false,
            publish: Vec::new(),
        }
    }
    pub(super) fn load(dir: &Path, config: &Manifest) -> Result<Self> {
        match fs::read(dir.join(FILE)) {
            Ok(bytes) => Ok(serde_json::from_slice(&bytes)?),
            Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(Self::defaults(config)),
            Err(e) => Err(e.into()),
        }
    }
    fn options(&self) -> Result<Vec<String>> {
        if self.kernel == Kernel::Hosted {
            return Ok(vec![]);
        }
        let network = match self.network {
            Network::Offline => "--offline",
            Network::Outbound => "--outbound",
            Network::Host => "--host",
        };
        if network != "--host" && !self.publish.is_empty() {
            return Err("Guest port publication requires host access".into());
        }
        let mut args = vec!["--kernel".into(), "guest".into(), network.into()];
        if let Some(cpus) = self.cpus {
            args.extend(["--cpus".into(), cpus.to_string()]);
        }
        if let Some(memory_mib) = self.memory_mib {
            args.extend(["--memory-mib".into(), memory_mib.to_string()]);
        }
        if self.shares {
            args.push("--shares".into());
        }
        for port in &self.publish {
            args.extend(["--publish".into(), port.clone()]);
        }
        Ok(args)
    }
}

fn check(directory: &Path, config: &Manifest, options: &[String]) -> Result<()> {
    validate(config)?;
    if let [_, _, args @ ..] = options {
        Foreground::service(args)?.check_service(config, directory, available())?;
    }
    Ok(())
}

// Explicit CLI launches never overwrite the preferences used by tray auto-start.
pub(super) fn resolve(r: &Registry, dir: &Path, args: &[String]) -> Result<Vec<String>> {
    let _metadata = r.metadata_lock()?;
    let config = registry::load(dir)?;
    let options = match args {
        [] => Profile::load(dir, &config)?.options()?,
        [flag, mode] if flag == "--kernel" && mode == "hosted" => vec![],
        [flag, mode, ..] if flag == "--kernel" && mode == "guest" => args.to_vec(),
        _ => return Err("expected --kernel hosted or --kernel guest with launch options".into()),
    };
    check(dir, &config, &options)?;
    Ok(options)
}

pub(super) fn edit(r: &Registry, name: &str, revision: Option<&str>) -> Result<serde_json::Value> {
    let input: Option<Profile> = if revision.is_some() {
        let mut bytes = Vec::new();
        io::stdin().take(1024 * 1024 + 1).read_to_end(&mut bytes)?;
        if bytes.len() > 1024 * 1024 {
            return Err("manager request exceeds 1 MiB".into());
        }
        Some(serde_json::from_slice(&bytes)?)
    } else {
        None
    };
    let dir = selected(r, name)?;
    let _metadata = r.metadata_lock()?;
    let config = registry::load(&dir)?;
    let profile = if let (Some(rev), Some(profile)) = (revision, input) {
        if super::super::manager::revision(&dir)? != rev {
            return Err("Configuration changed. Refresh before saving the kernel.".into());
        }
        check(&dir, &config, &profile.options()?)?;
        registry::atomic_write(&dir.join(FILE), &serde_json::to_vec_pretty(&profile)?)?;
        profile
    } else {
        Profile::load(&dir, &config)?
    };
    Ok(serde_json::json!({"profile":profile,"revision":super::super::manager::revision(&dir)?}))
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn hosted_preserves_guest_settings_without_using_them() {
        let mut p = Profile::defaults(&Manifest::new("test"));
        assert_eq!(p.cpus, None);
        assert_eq!(p.memory_mib, None);
        p.shares = true;
        p.network = Network::Host;
        p.publish = vec!["tcp,127.0.0.1:2000,80".into(), "tcp,[::1]:2000,80".into()];
        assert!(p.options().unwrap().is_empty());
        p.kernel = Kernel::Guest;
        let args = p.options().unwrap();
        assert!(!args
            .iter()
            .any(|arg| arg == "--cpus" || arg == "--memory-mib"));
        assert!(args.iter().any(|arg| arg == "--shares"));
        assert_eq!(args.iter().filter(|arg| *arg == "--publish").count(), 2);
        assert!(Foreground::service(&args[2..]).is_ok());
        p.cpus = Some(4);
        p.memory_mib = Some(4096);
        let explicit = p.options().unwrap();
        assert!(explicit.iter().any(|arg| arg == "--cpus"));
        assert!(explicit.iter().any(|arg| arg == "--memory-mib"));
        assert!(Foreground::service(&explicit[2..]).is_ok());
        p.network = Network::Outbound;
        assert!(p.options().is_err());
    }
}
