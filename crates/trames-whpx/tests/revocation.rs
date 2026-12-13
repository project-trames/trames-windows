// SPDX-License-Identifier: GPL-3.0-or-later
#![recursion_limit = "512"]
#![cfg(all(windows, target_arch = "x86_64"))]
#[path = "../../../runtime/tests/abi/revocation.rs"]
mod common;

#[test]
fn joined_mapping_revocation() {
    common::amd64::<trames_whpx::Cpu>(&mut Default::default());
}
