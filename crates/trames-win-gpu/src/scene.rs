// SPDX-License-Identifier: GPL-3.0-or-later
use serde::Deserialize;
#[derive(Deserialize)]
pub struct Gpu {
    pub handle: usize,
    pub size: u64,
    pub memory_type: u32,
    pub width: u32,
    pub height: u32,
    pub format: u32,
    pub usage: u32,
    pub alpha: bool,
    pub device_uuid: [u8; 16],
    pub driver_uuid: [u8; 16],
    pub luid: [u8; 8],
}
#[derive(Deserialize)]
pub struct Shm {
    pub pointer: usize,
    pub length: u64,
    pub width: u32,
    pub height: u32,
    pub stride: u32,
    pub alpha: bool,
}
#[derive(Deserialize)]
#[serde(tag = "kind", content = "value", rename_all = "snake_case")]
pub enum ImageBuffer {
    Shm(Shm),
    Gpu(Gpu),
}
impl ImageBuffer {
    pub fn shm(&self) -> Option<&Shm> {
        if let Self::Shm(s) = self {
            Some(s)
        } else {
            None
        }
    }
    pub fn gpu(&self) -> Option<&Gpu> {
        if let Self::Gpu(s) = self {
            Some(s)
        } else {
            None
        }
    }
    pub fn has_alpha(&self) -> bool {
        match self {
            Self::Shm(s) => s.alpha,
            Self::Gpu(g) => g.alpha,
        }
    }
}
#[derive(Deserialize)]
pub struct SurfaceImage {
    pub x: i32,
    pub y: i32,
    pub destination: (u32, u32),
    pub source: [f32; 4],
    pub transform: u32,
    pub buffer: ImageBuffer,
}
#[derive(Deserialize)]
pub struct WindowSnapshot {
    pub scene: Vec<SurfaceImage>,
}
#[derive(Deserialize)]
pub struct Frame {
    #[serde(default)]
    pub probe: bool,
    pub scene: Vec<SurfaceImage>,
    pub width: u32,
    pub height: u32,
    pub bounds: [i32; 4],
}
