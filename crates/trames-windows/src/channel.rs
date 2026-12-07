// SPDX-License-Identifier: GPL-3.0-or-later
//! One installation selects stable or dev; neither selection creates a registry.
#[cfg(any(windows, test))]
use std::{ffi::OsString, path::PathBuf};
use std::{io, path::Path};
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Channel {
    Stable,
    Dev,
}
impl Channel {
    pub fn read(directory: &Path) -> io::Result<Self> {
        match std::fs::read_to_string(directory.join("trames-channel")) {
            Ok(value) => match value.trim() {
                "stable" => Ok(Self::Stable),
                "dev" => Ok(Self::Dev),
                _ => Err(io::Error::new(
                    io::ErrorKind::InvalidData,
                    "trames-channel must be stable or dev",
                )),
            },
            Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(Self::Dev),
            Err(error) => Err(error),
        }
    }
    pub fn installed() -> io::Result<Self> {
        let executable = std::env::current_exe()?;
        Self::read(
            executable
                .parent()
                .ok_or_else(|| io::Error::other("missing executable directory"))?,
        )
    }
    pub fn name(self) -> &'static str {
        match self {
            Self::Stable => "stable",
            Self::Dev => "dev",
        }
    }
    #[cfg(any(windows, test))]
    pub fn data_directory(self, local: OsString, override_path: Option<OsString>) -> PathBuf {
        override_path.map_or_else(
            || {
                PathBuf::from(local).join(match self {
                    Self::Stable => "Trames",
                    Self::Dev => "TramesDev",
                })
            },
            PathBuf::from,
        )
    }
    #[cfg(windows)]
    pub fn data_root() -> io::Result<PathBuf> {
        let channel = Self::installed()?;
        if let Some(path) = std::env::var_os("TRAMES_HOME") {
            return Ok(path.into());
        }
        let local = std::env::var_os("LOCALAPPDATA").ok_or_else(|| {
            io::Error::other("LOCALAPPDATA is unavailable; set an absolute TRAMES_HOME")
        })?;
        Ok(channel.data_directory(local, None))
    }
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn channels_choose_distinct_existing_roots_without_creating_them() {
        let local =
            std::env::temp_dir().join(format!("trames-channel-unused-{}", std::process::id()));
        assert!(!local.exists());
        let stable = Channel::Stable.data_directory(local.clone().into_os_string(), None);
        let dev = Channel::Dev.data_directory(local.clone().into_os_string(), None);
        assert_ne!(stable, dev);
        assert!(stable.ends_with("Trames"));
        assert!(dev.ends_with("TramesDev"));
        assert_eq!(
            Channel::Dev.data_directory(
                local.clone().into_os_string(),
                Some(stable.clone().into_os_string())
            ),
            stable
        );
        assert_eq!(Channel::read(&local).unwrap(), Channel::Dev);
        assert!(!local.exists());
    }
}
