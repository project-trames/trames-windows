// SPDX-License-Identifier: GPL-3.0-or-later
//! Pre-registered native VA, with exact per-page commit/charge and byte gates.
//! Reserved GPA slots alone neither create a Runtime page nor consume its quota.
use super::*;
pub(super) type Page = dense::Page;
#[derive(Default, Clone)]
pub(super) struct Allocator(dense::Allocator);
impl Allocator {
    pub(super) fn allocate(&self, vm: &Arc<Partition>) -> std::result::Result<Page, MemoryError> {
        self.0.allocate_reserved(vm)
    }
}
