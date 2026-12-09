// SPDX-License-Identifier: GPL-3.0-or-later
//! Same-ISA Windows/amd64 hardware transport. Monitor, page tables and user
//! context belong to Runtime; this crate owns Windows handles and stopped RAM.
#![recursion_limit = "512"]
use std::fmt;
#[cfg(any(test, all(windows, target_arch = "x86_64")))]
mod run_request;
#[cfg(any(test, all(windows, target_arch = "x86_64")))]
mod slice;

#[derive(Debug)]
pub struct Error(pub String);
impl fmt::Display for Error {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.0)
    }
}
impl std::error::Error for Error {}
pub type Result<T> = std::result::Result<T, Error>;

#[cfg(all(windows, target_arch = "x86_64"))]
mod windows;
#[cfg(all(windows, target_arch = "x86_64"))]
pub use windows::{probe, Cancellation, Cpu, Engine, Exit, Machine, Permissions};

#[cfg(not(all(windows, target_arch = "x86_64")))]
pub fn probe() -> Result<String> {
    Err(Error("WHPX requires a native Windows x86_64 host".into()))
}
