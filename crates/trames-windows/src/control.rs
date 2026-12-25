// SPDX-License-Identifier: GPL-3.0-or-later
//! Versioned native control and scene capabilities on the original host wait.
use super::native::{Process, RemoteFile};
use serde::Deserialize;
use serde_json::{json, Value};
use std::{
    collections::{BTreeMap, BTreeSet, VecDeque},
    fs,
    io::{self, Read, Write},
    path::{Path, PathBuf},
    sync::Arc,
};
use trames_host::ipc::Watch;
use trames_platform::{
    fd::{AsRawFd, RawFd},
    local_net::{UnixListener, UnixStream},
};
use trames_wayland::{
    DesktopOutput, ImageBuffer, InputEvent, Server as Wayland, WindowIcon, WindowSnapshot,
};
const INPUT: usize = 65536;
const OUTPUT: usize = 4 * 1024 * 1024;
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct OutputInfo {
    id: u64,
    name: String,
    description: String,
    position: [i32; 2],
    logical_size: [u32; 2],
    pixel_size: [u32; 2],
    physical_mm: [i32; 2],
    scale_120: u32,
    refresh_millihz: i32,
    transform: u32,
}
#[derive(Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case", deny_unknown_fields)]
enum Request {
    Ping,
    Stop,
    Subscribe {
        version: u32,
    },
    ValidateGpu {
        sequence: u64,
        handles: Vec<usize>,
    },
    Ack {
        sequence: u64,
        #[serde(default = "presented")]
        presented: bool,
        timing: Option<FrameTiming>,
    },
    Redraw {
        window: u64,
    },
    Focus {
        window: Option<u64>,
    },
    Pointer {
        window: u64,
        x: f64,
        y: f64,
    },
    Button {
        window: u64,
        button: u32,
        pressed: bool,
    },
    Wheel {
        window: u64,
        horizontal: f64,
        vertical: f64,
        source_us: Option<u64>,
    },
    Key {
        window: u64,
        key: u32,
        pressed: bool,
        modifiers: u32,
    },
    Configure {
        window: u64,
        request: u64,
        width: u32,
        height: u32,
        fullscreen: bool,
        maximized: bool,
        minimized: bool,
    },
    Resize {
        window: u64,
        width: u32,
        height: u32,
    },
    DesktopOutputs {
        outputs: Vec<OutputInfo>,
    },
    WindowOutputs {
        window: u64,
        outputs: Vec<u64>,
        scale_120: u32,
    },
    OutputScale {
        window: u64,
        scale: i32,
    },
    Close {
        window: u64,
    },
}
fn presented() -> bool {
    true
}
// Optional diagnostics are negotiated in hello. Only the server selects
// the destination. Never log titles, input values, pixels or native handles.
#[derive(Deserialize, serde::Serialize)]
#[serde(deny_unknown_fields)]
struct FrameTiming {
    apply_us: u64,
    ack_us: u64,
    software: bool,
    // Diagnostic test pattern only. No raw pixels leave the GPU renderer.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    marker: Option<u8>,
}
fn unix_us() -> u64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap_or_default()
        .as_micros() as u64
}
struct FrameLog(fs::File);
impl FrameLog {
    fn open() -> Option<Self> {
        let path = std::env::var_os("TRAMES_FRAME_PROFILE").filter(|p| !p.is_empty())?;
        fs::File::create_new(path).ok().map(Self)
    }
    fn record(&mut self, event: Value) {
        if let Ok(mut bytes) = serde_json::to_vec(&event) {
            bytes.push(b'\n');
            let _ = self.0.write_all(&bytes);
        }
    }
}
struct Frame {
    scene: Option<trames_wayland::SceneTiming>,
    picked_us: u64,
    queued_us: u64,
    window: WindowSnapshot,
    _icon: Option<Arc<WindowIcon>>,
    _files: Vec<RemoteFile>,
    gpus: Vec<RemoteFile>,
}
struct Peer {
    socket: UnixStream,
    owner: Arc<Process>,
    incoming: Vec<u8>,
    outgoing: VecDeque<u8>,
    process: Option<Arc<Process>>,
    pending: BTreeMap<u64, Frame>,
    sent: BTreeMap<u64, (u64, usize, u64)>,
}
impl Peer {
    fn packet(&mut self, value: Value) -> io::Result<()> {
        let bytes = serde_json::to_vec(&value)?;
        if bytes.len() > OUTPUT || self.outgoing.len().saturating_add(bytes.len() + 4) > OUTPUT {
            return Err(io::ErrorKind::WouldBlock.into());
        }
        self.outgoing.extend((bytes.len() as u32).to_le_bytes());
        self.outgoing.extend(bytes);
        Ok(())
    }
    fn flush(&mut self) -> io::Result<()> {
        while !self.outgoing.is_empty() {
            match self.socket.write(self.outgoing.as_slices().0) {
                Ok(0) => return Err(io::ErrorKind::BrokenPipe.into()),
                Ok(n) => {
                    self.outgoing.drain(..n);
                }
                Err(error) if error.kind() == io::ErrorKind::WouldBlock => break,
                Err(error) if error.kind() == io::ErrorKind::Interrupted => continue,
                Err(error) => return Err(error),
            }
        }
        Ok(())
    }
}
pub(super) struct Server {
    listener: UnixListener,
    path: PathBuf,
    peers: Vec<Peer>,
    wayland: Option<Wayland>,
    sequence: u64,
    frame_epoch: std::time::Instant,
    frames: Option<FrameLog>,
    presenter: Option<std::sync::Weak<Process>>,
    reset_focus: bool,
    wake: Option<Arc<trames_linux::HostWake>>,
    pub stopped: bool,
}
impl Server {
    pub fn bind(path: &Path, wayland: Option<Wayland>) -> io::Result<Self> {
        if let Some(server) = &wayland {
            server.server_side_decorations(true)?;
            server.manage_windows()?;
        }
        if fs::symlink_metadata(path).is_ok() {
            trames_platform::local_record::socket_key(path)?;
            fs::remove_file(path)?;
        }
        let listener = UnixListener::bind(path)?;
        listener.set_nonblocking(true)?;
        let frames = wayland.as_ref().and_then(|_| FrameLog::open());
        if let (Some(_), Some(server)) = (&frames, &wayland) {
            server.trace_scenes()?;
        }
        Ok(Self {
            listener,
            path: path.into(),
            peers: Vec::new(),
            wayland,
            sequence: 0,
            frame_epoch: std::time::Instant::now(),
            frames,
            presenter: None,
            reset_focus: false,
            wake: None,
            stopped: false,
        })
    }
    pub fn bind_wake(&mut self, wake: Arc<trames_linux::HostWake>) {
        self.wake = Some(wake);
    }
    fn notify(&self) {
        if let Some(wake) = &self.wake {
            wake.notify();
        }
    }
    pub fn interest(&self, wait: &mut trames_linux::HostWait) -> io::Result<()> {
        self.listener.interest(wait, true, false)?;
        for peer in &self.peers {
            peer.socket
                .interest(wait, peer.incoming.len() < INPUT, !peer.outgoing.is_empty())?;
        }
        if let Some(server) = &self.wayland {
            wait.retain([
                server.subscribe(wait.signal()),
                server.subscribe_commands(wait.signal()),
            ]);
        }
        Ok(())
    }
    pub fn poll(&mut self) -> io::Result<()> {
        if self.reset_focus {
            if let Some(server) = &self.wayland {
                match server.input(InputEvent::Focus { window: None }) {
                    Ok(()) => self.reset_focus = false,
                    Err(error) if error.kind() == io::ErrorKind::WouldBlock => {}
                    Err(error) => return Err(error),
                }
            } else {
                self.reset_focus = false;
            }
        }
        match self.listener.accept() {
            Ok((socket, _)) if self.peers.len() < 16 => {
                socket.set_nonblocking(true)?;
                let owner = match Process::peer(&socket, false) {
                    Ok(owner) => owner,
                    Err(_) => return Ok(()),
                };
                self.notify();
                self.peers.push(Peer {
                    socket,
                    owner,
                    incoming: Vec::new(),
                    outgoing: VecDeque::new(),
                    process: None,
                    pending: BTreeMap::new(),
                    sent: BTreeMap::new(),
                });
            }
            Ok(_) => {}
            Err(error) if error.kind() == io::ErrorKind::WouldBlock => {}
            Err(error) => return Err(error),
        }
        for mut peer in std::mem::take(&mut self.peers) {
            let empty = peer.outgoing.is_empty();
            match self.progress(&mut peer) {
                Ok(()) => {
                    if empty && !peer.outgoing.is_empty() {
                        self.notify();
                    }
                    self.peers.push(peer);
                }
                Err(error) if error.kind() == io::ErrorKind::WouldBlock => {
                    if empty && !peer.outgoing.is_empty() {
                        self.notify();
                    }
                    self.peers.push(peer);
                }
                Err(_) => {
                    if peer.process.is_some() {
                        self.reset_focus = true;
                        self.notify();
                    }
                }
            }
        }
        Ok(())
    }
    fn progress(&mut self, peer: &mut Peer) -> io::Result<()> {
        peer.flush()?;
        if peer.incoming.len() < INPUT {
            let mut bytes = [0; 4096];
            match peer.socket.read(&mut bytes) {
                Ok(0) => return Err(io::ErrorKind::UnexpectedEof.into()),
                Ok(count) => peer.incoming.extend_from_slice(&bytes[..count]),
                Err(error)
                    if matches!(
                        error.kind(),
                        io::ErrorKind::WouldBlock | io::ErrorKind::Interrupted
                    ) => {}
                Err(error) => return Err(error),
            }
        }
        while peer.incoming.len() >= 4 {
            let size = u32::from_le_bytes(peer.incoming[..4].try_into().unwrap()) as usize;
            if size > INPUT - 4 {
                return Err(io::ErrorKind::InvalidData.into());
            }
            if peer.incoming.len() < size + 4 {
                break;
            }
            let request: Request = serde_json::from_slice(&peer.incoming[4..size + 4])?;
            self.request(peer, request)?;
            peer.incoming.drain(..size + 4);
        }
        if peer.process.is_some() {
            self.scene(peer)?;
        }
        peer.flush()
    }
    fn request(&mut self, peer: &mut Peer, request: Request) -> io::Result<()> {
        match request {
            Request::Ping => {
                let created = super::native::created(unsafe {
                    windows_sys::Win32::System::Threading::GetCurrentProcess()
                })?;
                peer.packet(
                    json!({"kind":"pong","version":1,"pid":std::process::id(),"created":created}),
                )
            }
            Request::Stop => {
                peer.packet(json!({"kind":"stopping"}))?;
                self.stopped = true;
                Ok(())
            }
            Request::Subscribe { version: 1 } if peer.process.is_none() => {
                if self
                    .presenter
                    .as_ref()
                    .and_then(std::sync::Weak::upgrade)
                    .is_some()
                {
                    return Err(io::Error::other("a presenter is already attached"));
                }
                let process = peer.owner.presenter()?;
                let created = super::native::created(unsafe {
                    windows_sys::Win32::System::Threading::GetCurrentProcess()
                })?;
                peer.packet(json!({"kind":"hello","version":1,"pid":std::process::id(),"created":created,"receiver":process.pid,"receiver_created":process.created,"frame_timing":self.frames.is_some(),"probe_title": self.frames.as_ref().and_then(|_| std::env::var("TRAMES_FRAME_PROBE_TITLE").ok()).filter(|t| !t.is_empty())}))?;
                self.presenter = Some(Arc::downgrade(&process));
                peer.process = Some(process);
                Ok(())
            }
            Request::Subscribe { .. } => Err(io::ErrorKind::InvalidInput.into()),
            Request::ValidateGpu { sequence, handles } => {
                let frame = peer
                    .pending
                    .get(&sequence)
                    .ok_or(io::ErrorKind::InvalidInput)?;
                if handles.len() != frame.gpus.len() {
                    return Err(io::ErrorKind::InvalidInput.into());
                }
                for (gpu, received) in frame.gpus.iter().zip(handles) {
                    gpu.validate_gpu(received)?;
                }
                peer.packet(json!({"kind":"gpu_validated", "sequence":sequence}))
            }
            Request::Ack {
                sequence,
                presented,
                timing,
            } => {
                let Some(frame) = peer.pending.get(&sequence) else {
                    return Ok(());
                };
                if presented {
                    if let Some(server) = &self.wayland {
                        // wl_callback timestamps have an arbitrary epoch, but must
                        // advance. Repeated zero timestamps freeze a browser's
                        // vsync clock even while its buffers are acknowledged.
                        let milliseconds = self.frame_epoch.elapsed().as_millis() as u32;
                        server.presented(frame.window.id, frame.window.revision, milliseconds)?;
                    }
                }
                if let Some(log) = &mut self.frames {
                    log.record(json!({"kind":"frame","window":frame.window.id,
                        "sequence":sequence,"revision":frame.window.revision,
                        "scene":frame.scene.map(|t|json!({"revision":t.revision,
                            "submitted_us":t.submitted_us,"gpu_submission":t.gpu_submission,
                            "ready_us":t.ready_us,"published_us":t.published_us})),
                        "picked_us":frame.picked_us,"queued_us":frame.queued_us,"timing":timing,
                        "presented":presented,"delivered_us":unix_us()}));
                }
                peer.pending.remove(&sequence);
                Ok(())
            }
            request => {
                if peer.process.is_none() {
                    return Err(io::ErrorKind::PermissionDenied.into());
                }
                if self.reset_focus {
                    return Err(io::ErrorKind::WouldBlock.into());
                }
                let server = self.wayland.as_ref().ok_or(io::ErrorKind::Unsupported)?;
                match request {
                    Request::Redraw { window } => {
                        peer.sent.remove(&window);
                        Ok(())
                    }
                    Request::Focus { window } => server.input(InputEvent::Focus { window }),
                    Request::Pointer { window, x, y } => server.input(InputEvent::Pointer {
                        window,
                        x,
                        y,
                        time: 0,
                    }),
                    Request::Button {
                        window,
                        button,
                        pressed,
                    } => {
                        server.input(InputEvent::Focus {
                            window: Some(window),
                        })?;
                        server.input(InputEvent::Button {
                            button,
                            pressed,
                            time: 0,
                        })
                    }
                    Request::Wheel {
                        window,
                        horizontal,
                        vertical,
                        source_us,
                    } => {
                        server.input(InputEvent::Focus {
                            window: Some(window),
                        })?;
                        server.input(InputEvent::Scroll {
                            horizontal,
                            vertical,
                            time: 0,
                        })?;
                        if let Some(log) = &mut self.frames {
                            log.record(json!({"kind":"wheel","window":window,
                                "source_us":source_us,"delivered_us":unix_us()}));
                        }
                        Ok(())
                    }
                    Request::Key {
                        window,
                        key,
                        pressed,
                        modifiers,
                    } => {
                        server.input(InputEvent::Focus {
                            window: Some(window),
                        })?;
                        server.input(InputEvent::Key {
                            key,
                            pressed,
                            modifiers,
                            time: 0,
                        })
                    }
                    Request::Configure {
                        window,
                        request,
                        width,
                        height,
                        fullscreen,
                        maximized,
                        minimized,
                    } => server.configure_window(
                        window,
                        width.min(4096),
                        height.min(4096),
                        trames_wayland::WindowState {
                            fullscreen,
                            maximized,
                            minimized,
                            resizing: false,
                        },
                        request,
                    ),
                    Request::Resize {
                        window,
                        width,
                        height,
                    } if width > 0 && height > 0 && width <= 8192 && height <= 8192 => {
                        server.resize(window, width, height)
                    }
                    Request::DesktopOutputs { outputs } if outputs.len() <= 32 => {
                        let mapped = outputs
                            .into_iter()
                            .filter(|o| o.name.len() <= 128 && o.description.len() <= 256)
                            .map(|o| DesktopOutput {
                                id: o.id,
                                name: o.name,
                                description: o.description,
                                position: (o.position[0], o.position[1]),
                                logical_size: (o.logical_size[0], o.logical_size[1]),
                                pixel_size: (o.pixel_size[0], o.pixel_size[1]),
                                physical_mm: (o.physical_mm[0].max(0), o.physical_mm[1].max(0)),
                                scale_120: o.scale_120,
                                refresh_millihz: o.refresh_millihz.clamp(1_000, 1_000_000),
                                transform: o.transform,
                            })
                            .collect();
                        server.desktop_outputs(mapped)
                    }
                    Request::WindowOutputs {
                        window,
                        outputs,
                        scale_120,
                    } if outputs.len() <= 32 && (120..=480).contains(&scale_120) => {
                        server.window_outputs(window, outputs, scale_120)
                    }
                    Request::OutputScale { window, scale } if (1..=4).contains(&scale) => {
                        server.output_scale(window, scale)
                    }
                    Request::Close { window } => server.close(window),
                    _ => Err(io::ErrorKind::InvalidInput.into()),
                }
            }
        }
    }
    fn scene(&mut self, peer: &mut Peer) -> io::Result<()> {
        let Some(server) = &self.wayland else {
            return Ok(());
        };
        let snapshot = server.snapshot();
        let picked_us = self.frames.as_ref().map_or(0, |_| unix_us());
        let live: BTreeSet<_> = snapshot.windows.iter().map(|window| window.id).collect();
        let closed: Vec<_> = peer
            .sent
            .keys()
            .filter(|window| !live.contains(window))
            .copied()
            .collect();
        for window in closed {
            peer.packet(json!({"kind":"closed","window":window}))?;
            peer.sent.remove(&window);
        }
        for window in snapshot.windows {
            let icon = snapshot.window_icons.get(&window.id).cloned();
            // A state request need not commit a new surface buffer.
            let request = snapshot
                .window_requests
                .get(&window.id)
                .map_or(0, |r| r.serial);
            let state = snapshot
                .window_states
                .get(&window.id)
                .copied()
                .unwrap_or_default();
            let stamp = (
                window.revision,
                icon.as_ref().map_or(0, |icon| Arc::as_ptr(icon) as usize),
                request,
            );
            if peer.sent.get(&window.id) == Some(&stamp)
                || peer
                    .pending
                    .values()
                    .filter(|frame| frame.window.id == window.id)
                    .count()
                    >= 2
                || peer.pending.len() >= 256
                || peer.outgoing.len() > OUTPUT / 2
            {
                continue;
            }
            let process = peer.process.as_ref().unwrap();
            let held: usize = peer
                .pending
                .values()
                .map(|frame| frame._files.len() + frame.gpus.len())
                .sum();
            let mut files = Vec::new();
            let mut exports = BTreeMap::new();
            let mut image = |pixels: &trames_wayland::ShmBuffer| -> io::Result<Value> {
                let (file, offset) = pixels
                    .mapping
                    .file_alias()
                    .ok_or(io::ErrorKind::Unsupported)?;
                let RawFd::File(key) = file.as_raw_fd() else {
                    return Err(io::ErrorKind::InvalidData.into());
                };
                let index = match exports.get(&key) {
                    Some(index) => *index,
                    None => {
                        if held + files.len() >= 4096 {
                            return Err(io::ErrorKind::WouldBlock.into());
                        }
                        let index = files.len();
                        files.push(process.export(file)?);
                        exports.insert(key, index);
                        index
                    }
                };
                let size = u64::from(pixels.stride)
                    .checked_mul(u64::from(pixels.height.saturating_sub(1)))
                    .and_then(|prefix| prefix.checked_add(u64::from(pixels.width) * 4))
                    .ok_or(io::ErrorKind::InvalidData)?;
                if pixels.width == 0
                    || pixels.height == 0
                    || pixels.width > 8192
                    || pixels.height > 8192
                    || pixels.stride
                        < u32::checked_mul(pixels.width, 4).ok_or(io::ErrorKind::InvalidData)?
                    || size > 256 * 1024 * 1024
                    || size > pixels.mapping.len() as u64
                {
                    return Err(io::ErrorKind::InvalidData.into());
                }
                Ok(
                    json!({"id":pixels.id,"file":index,"offset":offset,"length":size,"width":pixels.width,"height":pixels.height,"stride":pixels.stride,"alpha":pixels.alpha}),
                )
            };
            let mut scene = Vec::new();
            let mut gpus = Vec::new();
            let mut gpu_metadata = Vec::new();
            let mut gpu_exports = BTreeMap::new();
            for surface in &window.scene {
                let (pixels, gpu) = match &surface.buffer {
                    ImageBuffer::Shm(lease) => (Some(image(&lease.pixels)?), None),
                    ImageBuffer::Gpu(frame) => {
                        if !frame.ready()? {
                            return Err(io::ErrorKind::WouldBlock.into());
                        }
                        let native = frame.win32_image().ok_or(io::ErrorKind::Unsupported)?;
                        let index = if let Some(index) = gpu_exports.get(&native.handle) {
                            *index
                        } else {
                            if held + gpus.len() >= 4096 {
                                return Err(io::ErrorKind::WouldBlock.into());
                            }
                            let index = gpus.len();
                            let exported = process.export_gpu(native.handle)?;
                            gpu_metadata.push(json!({"handle":exported.handle,"size":native.size,"memory_type":native.memory_type,
                                "width":native.width,"height":native.height,"format":native.format,"usage":native.usage,"alpha":frame.has_alpha(),
                                "device_uuid":native.device_uuid,"driver_uuid":native.driver_uuid,"luid":native.luid}));
                            gpus.push(exported);
                            gpu_exports.insert(native.handle, index);
                            index
                        };
                        (None, Some(index))
                    }
                };
                scene.push(json!({"surface":surface.surface,"pixels":pixels,"gpu":gpu,"x":surface.x,"y":surface.y,
                    "destination":[surface.destination.0,surface.destination.1],"source":surface.source,"transform":surface.transform}));
            }
            let icon_image = icon
                .as_ref()
                .and_then(|icon| {
                    icon.buffers
                        .iter()
                        .min_by_key(|buffer| buffer.pixels.width.abs_diff(64))
                })
                .map(|buffer| image(&buffer.pixels))
                .transpose()?;
            if held + files.len() + gpus.len() > 4096 {
                return Err(io::ErrorKind::WouldBlock.into());
            }
            self.sequence = self.sequence.checked_add(1).ok_or(io::ErrorKind::Other)?;
            let handles: Vec<_> = files.iter().map(|file| json!({"handle":file.handle as u64,"volume":file.volume,"id":file.identity})).collect();
            peer.packet(json!({"kind":"frame","sequence":self.sequence,"window":window.id,"revision":window.revision,"title":window.title,"app_id":window.app_id,"width":window.width,"height":window.height,"bounds":window.bounds(),
                "request":request,"maximized":state.maximized,"minimized":state.minimized,
                "fullscreen":state.fullscreen,"output":snapshot.fullscreen_outputs.get(&window.id),
                "scene":scene,"icon":icon_image,"icon_name":icon.as_ref().and_then(|icon|icon.name.as_ref()),"files":handles,"gpus":gpu_metadata}))?;
            // An icon-only update can reuse a much older content revision.
            // Report the frame but do not time that image a second time.
            let previous = peer.sent.insert(window.id, stamp);
            let scene =
                if self.frames.is_some() && previous.is_none_or(|old| old.0 != window.revision) {
                    snapshot.scene_timings.get(&window.id).copied()
                } else {
                    None
                };
            peer.pending.insert(
                self.sequence,
                Frame {
                    scene,
                    picked_us,
                    queued_us: self.frames.as_ref().map_or(0, |_| unix_us()),
                    window,
                    _icon: icon,
                    _files: files,
                    gpus,
                },
            );
        }
        Ok(())
    }
}
impl Drop for Server {
    fn drop(&mut self) {
        let _ = fs::remove_file(&self.path);
    }
}
pub(super) fn send(socket: &mut UnixStream, value: Value) -> io::Result<()> {
    let bytes = serde_json::to_vec(&value)?;
    if bytes.len() > INPUT - 4 {
        return Err(io::ErrorKind::InvalidInput.into());
    }
    socket.write_all(&(bytes.len() as u32).to_le_bytes())?;
    socket.write_all(&bytes)
}
