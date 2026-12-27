// SPDX-License-Identifier: GPL-3.0-or-later
//! The WHPX monitor owns the DMA grants and the very same scene publisher
//! used by Hosted. Its existing stream loop handles presentation and input.
#![cfg(all(windows, target_arch = "x86_64"))]

#[allow(dead_code)]
#[path = "control.rs"]
mod control;
#[path = "../../../runtime/crates/trames-vfs/examples/session_disk.rs"]
mod disk;
#[path = "desktop_dxg.rs"]
mod dxg;
#[path = "../../../runtime/crates/trames-vulkan/examples/session_gpu/monitor.rs"]
mod monitor;
#[allow(dead_code)]
#[path = "native.rs"]
mod native;

use std::{cell::RefCell, io, path::PathBuf};
use trames_net::EthernetGateway;
use trames_platform::fd::{BorrowedFd, RawFd};
use trames_shared::HostWait;
use windows_sys::Win32::{
    Foundation::{WAIT_OBJECT_0, WAIT_TIMEOUT},
    System::Threading::WaitForSingleObject,
};

struct Desktop {
    control: control::Server,
    wait: HostWait,
}

// The monitor attaches, drives and detaches all native devices on its main
// thread. CPU threads share the Wayland server through Monitor only.
thread_local! {
    static DESKTOP: RefCell<Option<Desktop>> = const { RefCell::new(None) };
}
fn detach() {
    DESKTOP.take();
}

/// # Safety
/// The monitor exclusively owns the device until boot and retains RAM
/// through session_gpu_close. The endpoint comes from the desktop owner.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn session_gpu_display(
    device: &mut monitor::Monitor,
    ram: *mut u8,
    size: usize,
) -> u64 {
    let mut attach = || -> io::Result<Desktop> {
        let path = PathBuf::from(
            std::env::var_os("TRAMES_SESSION_SCENE").ok_or(io::ErrorKind::InvalidInput)?,
        );
        native::publish_identity()?;
        if std::env::var_os("TRAMES_SESSION_VULKAN").as_deref() != Some(std::ffi::OsStr::new("1")) {
            device.service.restrict_to_display();
        }
        // SAFETY: the monitor holds the RAM lease described above.
        let server = unsafe { device.attach(ram, size) }?;
        let mut control = control::Server::bind(&path, Some(server))?;
        let wait = HostWait::new()?;
        control.bind_wake(wait.wake());
        Ok(Desktop { control, wait })
    };
    match attach() {
        Ok(desktop) => {
            DESKTOP.set(Some(desktop));
            trames_shared::display_wire::VERSION
        }
        Err(e) => {
            eprintln!("Desktop attachment failed {e}");
            0
        }
    }
}

/// # Safety
/// The owner keeps all handles and the optional gateway live through this
/// call. Thread completion is level triggered. The caller pumps both queues
/// after every wake, even when a simultaneous auto-reset bell was consumed.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn session_desktop_wait(
    gateway: Option<&EthernetGateway>,
    bell: isize,
    console: isize,
    cpu: isize,
) -> i32 {
    let result = DESKTOP.with_borrow_mut(|state| -> io::Result<i32> {
        let Desktop { control, wait } = state.as_mut().ok_or(io::ErrorKind::NotConnected)?;
        wait.begin();
        for handle in [cpu, bell, console].into_iter().filter(|h| *h != 0) {
            // SAFETY: the monitor keeps this handle live while we duplicate it.
            wait.watch(
                unsafe { BorrowedFd::borrow_raw(RawFd::Event(handle)) },
                false,
            )?;
        }
        if let Some(gateway) = gateway {
            gateway.interest(wait)?;
        }
        control.interest(wait)?;
        control.poll()?;
        wait.wait()?;
        // SAFETY: the CPU thread handle is valid until the C owner joins it.
        match unsafe { WaitForSingleObject(cpu as _, 0) } {
            WAIT_OBJECT_0 => Ok(0),
            WAIT_TIMEOUT => Ok(1),
            _ => Err(io::Error::last_os_error()),
        }
    });
    result.unwrap_or_else(|e| {
        eprintln!("Desktop transport failed {e}");
        -1
    })
}
