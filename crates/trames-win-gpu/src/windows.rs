// SPDX-License-Identifier: GPL-3.0-or-later
#[path = "renderer.rs"]
mod renderer;
#[path = "scene.rs"]
mod scene;
use std::{
    ffi::{c_char, c_void},
    panic::{catch_unwind, AssertUnwindSafe},
};
struct State {
    target: renderer::Target,
    renderer: Option<renderer::Renderer>,
}
/// # Safety
/// HWND/HINSTANCE belong to the live UI caller and remain valid until destroy.
#[no_mangle]
pub unsafe extern "C" fn trames_gpu_create(hwnd: isize, instance: isize) -> *mut c_void {
    Box::into_raw(Box::new(State {
        target: renderer::Target { hwnd, instance },
        renderer: None,
    }))
    .cast()
}
/// # Safety
/// State is exclusively borrowed, JSON owns local retained SHM pointers and
/// independently duplicated GPU handles. They outlive this synchronous call;
/// the caller has verified GPU handle identity against the producing process.
#[no_mangle]
pub unsafe extern "C" fn trames_gpu_present(
    state: *mut c_void,
    json: *const u8,
    length: usize,
    message: *mut c_char,
    capacity: usize,
) -> i32 {
    let result = catch_unwind(AssertUnwindSafe(|| -> std::io::Result<bool> {
        let state = unsafe { &mut *state.cast::<State>() };
        if length > 4 * 1024 * 1024 {
            return Err(std::io::ErrorKind::InvalidInput.into());
        }
        let frame: scene::Frame =
            serde_json::from_slice(unsafe { std::slice::from_raw_parts(json, length) })?;
        if frame.width == 0
            || frame.height == 0
            || frame.width > 16384
            || frame.height > 16384
            || frame.bounds[2] <= 0
            || frame.bounds[3] <= 0
            || frame.scene.len() > 2048
        {
            return Err(std::io::ErrorKind::InvalidInput.into());
        }
        let uploads: u64 = frame
            .scene
            .iter()
            .filter_map(|p| p.buffer.shm())
            .map(|p| u64::from(p.width) * u64::from(p.height) * 4)
            .sum();
        if uploads > 256 * 1024 * 1024
            || u64::from(frame.width) * u64::from(frame.height) * 4 > 256 * 1024 * 1024
        {
            return Err(std::io::ErrorKind::InvalidInput.into());
        }
        let snapshot = scene::WindowSnapshot { scene: frame.scene };
        if state
            .renderer
            .as_ref()
            .is_some_and(|r| !r.matches(&snapshot))
        {
            state.renderer = None;
        }
        if state.renderer.is_none() {
            let renderer = unsafe {
                renderer::Renderer::new(state.target, &snapshot, (frame.width, frame.height))
            }?;
            if !renderer.matches(&snapshot) {
                return Err(std::io::Error::other(
                    "scene images use different GPU adapters or drivers",
                ));
            }
            state.renderer = Some(renderer);
        }
        state.renderer.as_mut().unwrap().present(
            &snapshot,
            (frame.width, frame.height),
            frame.bounds,
            frame.probe,
        )
    }))
    .unwrap_or_else(|_| Err(std::io::Error::other("native Vulkan renderer panicked")));
    let result = match result {
        Ok(true) => return 0,
        Ok(false) => return 1,
        Err(e) => e,
    };
    let text = result.to_string();
    let n = text.len().min(capacity.saturating_sub(1));
    if capacity != 0 {
        unsafe {
            std::ptr::copy_nonoverlapping(text.as_ptr(), message.cast(), n);
            *message.add(n) = 0;
        }
    }
    -1
}
/// # Safety
/// Last use of the live state. No concurrent create/present/destroy call.
#[no_mangle]
pub unsafe extern "C" fn trames_gpu_destroy(state: *mut c_void) {
    if !state.is_null() {
        drop(unsafe { Box::from_raw(state.cast::<State>()) });
    }
}

/// # Safety
/// A live, exclusively held renderer after a successful presentation.
#[no_mangle]
pub unsafe extern "C" fn trames_gpu_marker(state: *const c_void) -> u8 {
    // SAFETY: the WinUI presentation task still owns this state.
    let state = unsafe { &*state.cast::<State>() };
    state
        .renderer
        .as_ref()
        .map_or(0, |renderer| renderer.marker)
}
