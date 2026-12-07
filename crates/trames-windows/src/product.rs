// SPDX-License-Identifier: GPL-3.0-or-later
//! Native product lifetime around the original cold registry and guest store.
use std::{
    ffi::OsString,
    fs::{self, File},
    path::{Path, PathBuf},
    process::{Command, Stdio},
};
use trames_distro::{
    environment::{self as model, Manifest},
    registry::{self, Registry},
};
use trames_vfs::{DiskOptions, Vfs};
pub(super) type Result<T> = std::result::Result<T, Box<dyn std::error::Error>>;
fn root() -> Result<Registry> {
    let path = match std::env::var_os("TRAMES_HOME") {
        Some(path) => PathBuf::from(path),
        None => PathBuf::from(
            std::env::var_os("LOCALAPPDATA")
                .ok_or("LOCALAPPDATA is unavailable; set an absolute TRAMES_HOME")?,
        )
        .join("Trames"),
    };
    Registry::open(&path)
}
pub(super) fn selected(r: &Registry, name: &str) -> Result<PathBuf> {
    let path = Path::new(name);
    if path.is_absolute() {
        let identity = registry::instance(path)?;
        let registered = r.require(&identity.uuid)?;
        if registered.canonicalize()? != path.canonicalize()? {
            return Err("environment is outside this registry".into());
        }
        Ok(registered)
    } else {
        r.require(name)
    }
}
fn snapshot(r: &Registry) -> Result<serde_json::Value> {
    let mut rows = Vec::new();
    for (path, identity) in r.instances()? {
        match registry::load(&path) {
            Ok(config) => rows.push(serde_json::json!({"path":path,"config":config,"running":r.running(&identity.uuid)?,"control":r.socket(&identity.uuid)?.with_extension("gui"),"revision":super::manager::revision(&path)?,"error":null})),
            Err(error) => rows.push(serde_json::json!({"path":path,"config":{"environment":{"name":identity.name,"uuid":identity.uuid},"image":{"distribution":identity.distribution}},"running":false,"error":error.to_string()})),
        }
    }
    Ok(
        serde_json::json!({"version":1,"registry":r.root,"environments":rows,"global":r.config()?,"product":"Trames","capabilities":[],"fields":super::manager::fields()}),
    )
}
fn catalog(distribution: &str) -> Result<(&'static str, &'static str)> {
    match distribution {
        "alpine" => Ok((trames_distro::ALPINE_URL, trames_distro::ALPINE_SHA256)),
        "debian" => Ok((trames_distro::DEBIAN_URL, trames_distro::DEBIAN_SHA256)),
        _ => Err("distribution must be alpine or debian; use --rootfs for a custom image".into()),
    }
}
fn source(r: &Registry, distribution: &str, archive: Option<&str>) -> Result<PathBuf> {
    let (url, expected) = catalog(distribution)?;
    if let Some(path) = archive {
        let path = PathBuf::from(path);
        if registry::digest(&path)? != expected {
            return Err("archive does not match the pinned distribution SHA-256".into());
        }
        return Ok(path);
    }
    let destination = r.root.join("cache").join(format!("{expected}.tar.gz"));
    if destination.is_file() && registry::digest(&destination)? == expected {
        return Ok(destination);
    }
    let temporary = r
        .root
        .join("cache")
        .join(format!(".download-{}", model::uuid()?));
    let result = (|| {
        println!("Downloading {distribution}…");
        let status = Command::new("curl.exe")
            .args([
                "--proto",
                "=https",
                "--proto-redir",
                "=https",
                "--location",
                "--fail",
                "--silent",
                "--show-error",
                "--connect-timeout",
                "20",
                "--max-time",
                "180",
                "--output",
            ])
            .arg(&temporary)
            .arg(url)
            .stdin(Stdio::null())
            .status()?;
        if !status.success() {
            return Err("distribution download failed".into());
        }
        if registry::digest(&temporary)? != expected {
            return Err("download SHA-256 differs from the pinned distribution".into());
        }
        File::options()
            .read(true)
            .write(true)
            .open(&temporary)?
            .sync_all()?;
        fs::rename(&temporary, &destination)?;
        trames_platform::fs::sync_directory(destination.parent().unwrap())?;
        Ok(destination)
    })();
    if result.is_err() {
        let _ = fs::remove_file(temporary);
    }
    result
}
fn create(r: &Registry, name: &str, args: &[String]) -> Result<()> {
    registry::name(name)?;
    if r.directory(name)?.exists() {
        return Err("environment already exists".into());
    }
    let mut distribution = "debian";
    let (mut archive, mut custom, mut expected) = (None, None, None);
    let (options, remainder) = args.as_chunks::<2>();
    for option in options {
        match option[0].as_str() {
            "--distro" => distribution = &option[1],
            "--archive" => archive = Some(option[1].as_str()),
            "--rootfs" => custom = Some(option[1].as_str()),
            "--sha256" => expected = Some(option[1].as_str()),
            _ => return Err(format!("unknown create option: {}", option[0]).into()),
        }
    }
    if !remainder.is_empty() {
        return Err("create options require a value".into());
    }
    if custom.is_some() && archive.is_some() {
        return Err("choose --rootfs or --archive".into());
    }
    if expected.is_some() && custom.is_none() {
        return Err("--sha256 requires --rootfs".into());
    }
    let source = if let Some(custom) = custom {
        PathBuf::from(custom)
    } else {
        source(r, distribution, archive)?
    };
    let mut config = r.config()?.defaults.using_image(if custom.is_some() {
        "custom"
    } else {
        distribution
    });
    config.environment.name = name.into();
    config.environment.uuid = model::uuid()?;
    config.validate()?;
    let stage = r.stage()?;
    println!("Importing {} rootfs…", config.image.distribution);
    let mut vfs = Vfs::open_disk(stage.0.join("store"), DiskOptions::default())?;
    config.image.sha256 = vfs.populate_staged(|vfs| -> Result<String> {
        if custom.is_some() {
            return trames_distro::rootfs::install(&source, vfs, expected);
        }
        let mut input = File::open(&source)?;
        match distribution {
            "alpine" => {
                trames_distro::install_alpine(&mut input, vfs)?;
            }
            "debian" => {
                trames_distro::install_debian(&mut input, vfs)?;
            }
            _ => unreachable!(),
        }
        Ok(catalog(distribution)?.1.into())
    })?;
    trames_distro::systemd::ensure_machine_identity(&mut vfs)?;
    if custom.is_none() {
        match vfs.open_at(-100, b"/etc/resolv.conf", 0x201, 0) {
            Ok(fd) => {
                let result = vfs.write(fd, b"nameserver 169.254.0.53\n");
                let closed = vfs.close(fd);
                result?;
                closed?;
            }
            Err(trames_vfs::Errno(2)) => {
                trames_distro::install_resolver(&mut vfs, b"nameserver 169.254.0.53\n")?;
            }
            Err(error) => return Err(error.into()),
        }
    }
    vfs.sync()?;
    drop(vfs);
    r.register(&stage.0, &config, false)?;
    r.publish(&stage.0, &config)?;
    println!("Created {name} ({})", config.image.distribution);
    Ok(())
}
pub(super) fn validate(config: &Manifest) -> Result<()> {
    config.validate()?;
    if config.environment.kind != trames_distro::boot::Target::Linux
        || config.boot.mode != model::Init::Shell
    {
        return Err("this Windows session currently requires Linux shell boot".into());
    }
    config.components.vulkan.resolve(true)?;
    config.components.vaapi.resolve(false)?;
    config.components.thunking.resolve(false)?;
    if config.components.audio || config.components.audio_input || !config.mounts.is_empty() {
        return Err("requested native audio or host mount is not yet available on Windows".into());
    }
    if config.network.mode == model::NetworkMode::Bridge {
        return Err(
            "use host or none while the Windows product network manager is being connected".into(),
        );
    }
    Ok(())
}
type Runtime = trames_session::Runtime<trames_whpx::Cpu>;
struct Prepared {
    runtime: Runtime,
    managed: bool,
    wayland: Option<trames_wayland::Server>,
    terminals: Option<trames_distro::terminals::NativeTerminals>,
    environment: Vec<String>,
    config: Manifest,
}
fn prepare(
    r: &Registry,
    directory: &Path,
    arguments: &[String],
    resident: bool,
) -> Result<Prepared> {
    let mut vfs = Vfs::open_disk(directory.join("store"), DiskOptions::default())?;
    let config = {
        let _metadata = r.metadata_lock()?;
        registry::effective(directory, &r.config()?.defaults, &mut vfs)?
    };
    validate(&config)?;
    let bundle = std::env::var_os("TRAMES_GUEST_ASSETS")
        .map(PathBuf::from)
        .unwrap_or(
            std::env::current_exe()?
                .parent()
                .ok_or("missing executable directory")?
                .join("guest"),
        );
    let exists = |vfs: &mut Vfs, path: &[u8]| -> Result<bool> {
        match vfs.stat_at(-100, path) {
            Ok(_) => Ok(true),
            Err(trames_vfs::Errno(2)) => Ok(false),
            Err(e) => Err(e.into()),
        }
    };
    let libc = match (
        exists(&mut vfs, b"/lib/ld-musl-x86_64.so.1")?,
        exists(&mut vfs, b"/lib64/ld-linux-x86-64.so.2")?,
    ) {
        (true, false) => Some("musl"),
        (false, true) => Some("glibc"),
        _ => None,
    };
    let bundled = libc.is_some_and(|libc| {
        bundle
            .join("amd64")
            .join(libc)
            .join("libtrames_vulkan_icd.so")
            .is_file()
    });
    let installed = match vfs.stat_at(-100, b"/usr/lib/libtrames_vulkan_icd.so") {
        Ok(_) => true,
        Err(trames_vfs::Errno(2)) => false,
        Err(e) => return Err(e.into()),
    };
    let vulkan = match &config.components.vulkan {
        model::Switch::Auto(_) => config.components.vulkan.resolve(bundled || installed)?,
        _ => config.components.vulkan.resolve(true)?,
    };
    if vulkan {
        trames_distro::prepare_vulkan_icd(&bundle, &mut vfs)?;
    }
    config.kernel.apply(&vfs)?;
    vfs.configure_network(match config.network.mode {
        model::NetworkMode::None => trames_vfs::NetworkMode::Off,
        _ => trames_vfs::NetworkMode::Full,
    })?;
    trames_distro::boot::prepare_runtime_mounts(&mut vfs)?;
    let login = config.resolve_login(&mut vfs);
    if !login.user_found && config.session.user != "root" {
        return Err("configured login user does not exist in the guest".into());
    }
    let arguments = arguments.strip_prefix(&["--".into()]).unwrap_or(arguments);
    let terminals = if resident {
        Some(
            trames_distro::terminals::NativeTerminals::new(&mut vfs)
                .map_err(std::io::Error::other)?,
        )
    } else {
        None
    };
    let wayland = if config.display.windows {
        let directory = format!("/run/user/{}", login.uid);
        let server = vfs.enable_wayland(directory.as_bytes())?;
        vfs.chown_at(-100, directory.as_bytes(), login.uid, login.gid, false)?;
        vfs.chown_at(
            -100,
            format!("{directory}/wayland-0").as_bytes(),
            login.uid,
            login.gid,
            false,
        )?;
        Some(server)
    } else {
        None
    };
    if !resident {
        vfs.credentials = trames_vfs::Credentials::user(login.uid, login.gid);
    }
    vfs.chdir(login.cwd.as_bytes())?;
    let argv = if resident {
        vec![
            "/bin/sh".into(),
            "-c".into(),
            trames_distro::terminals::launcher_for_session(&config.session),
        ]
    } else if arguments.is_empty() {
        login.argv.clone()
    } else {
        arguments.to_vec()
    };
    let bytes = vfs.executable(argv.first().ok_or("guest command is empty")?.as_bytes())?;
    let mut environment = vec![
        "PATH=/usr/local/sbin:/usr/local/bin:/usr/sbin:/usr/bin:/sbin:/bin".into(),
        "LANG=C.UTF-8".into(),
        "TERM=xterm-256color".into(),
        format!("HOME={}", login.home),
        format!("USER={}", login.user),
        format!("LOGNAME={}", login.user),
        format!("SHELL={}", login.shell),
    ];
    if wayland.is_some() {
        environment.extend([
            format!("XDG_RUNTIME_DIR=/run/user/{}", login.uid),
            "WAYLAND_DISPLAY=wayland-0".into(),
            "GDK_BACKEND=wayland".into(),
            "QT_QPA_PLATFORM=wayland".into(),
            "MOZ_ENABLE_WAYLAND=1".into(),
        ]);
    }
    let mut options = trames_session::RuntimeOptions {
        vulkan_accelerator: vulkan,
        ..Default::default()
    };
    let memory = model::memory_mib(
        config
            .resources
            .memory_limit
            .as_deref()
            .unwrap_or(&config.resources.memory),
    )?;
    options.memory_limits = match memory {
        None => trames_session::MemoryLimits::host_managed(),
        Some(mib) => {
            let bytes = usize::try_from(mib)?
                .checked_mul(1 << 20)
                .ok_or("memory size overflow")?;
            trames_session::MemoryLimits {
                per_process: bytes,
                total: bytes,
            }
        }
    };
    let mut runtime = trames_session::Runtime::<trames_whpx::Cpu>::load_with_options(
        &bytes,
        &argv,
        &environment,
        vfs,
        options,
    )?;
    runtime.linux.trace = std::env::var_os("TRAMES_TRACE").is_some();
    runtime.cpu_count = config.resources.cpus.resolve(
        std::thread::available_parallelism()
            .map_or(1, usize::from)
            .min(32),
    )?;
    Ok(Prepared {
        runtime,
        managed: memory.is_none(),
        wayland,
        terminals,
        environment,
        config,
    })
}
#[derive(serde::Serialize, serde::Deserialize)]
#[serde(deny_unknown_fields)]
struct Owner {
    version: u32,
    run: String,
    pid: u32,
    created: u64,
    control: PathBuf,
    user: String,
    cwd: String,
}
struct OwnedRecord {
    path: PathBuf,
    run: String,
}
impl Drop for OwnedRecord {
    fn drop(&mut self) {
        if fs::read(&self.path)
            .ok()
            .and_then(|bytes| serde_json::from_slice::<Owner>(&bytes).ok())
            .is_some_and(|owner| owner.run == self.run)
        {
            let _ = fs::remove_file(&self.path);
        }
    }
}
fn record(directory: &Path, control: &Path, config: &Manifest) -> Result<OwnedRecord> {
    super::native::publish_identity()?;
    let owner = Owner {
        version: 1,
        run: model::uuid()?,
        pid: std::process::id(),
        created: super::native::created(unsafe {
            windows_sys::Win32::System::Threading::GetCurrentProcess()
        })?,
        control: control.into(),
        user: config.session.user.clone(),
        cwd: config.session.cwd.clone(),
    };
    let path = directory.join("owner.json");
    registry::atomic_write(&path, &serde_json::to_vec(&owner)?)?;
    Ok(OwnedRecord {
        path,
        run: owner.run,
    })
}
fn complete<I: trames_linux::GuestOutput>(
    runtime: &mut Runtime,
    output: &mut super::memory::Output<super::services::Output<I>>,
) -> Result<u8> {
    let result = runtime.run(output, u64::MAX);
    runtime.linux.vfs.sync()?;
    match result {
        Ok(exit) => Ok(exit.code),
        Err(trames_session::RuntimeError::Cancelled) if output.inner.control.stopped => Ok(0),
        Err(error) => Err(error.into()),
    }
}
fn run(r: &Registry, name: &str, arguments: &[String]) -> Result<u8> {
    let (terminal, arguments) = match arguments.split_first() {
        Some((flag, rest)) if flag == "--pty" => (Some(true), rest),
        Some((flag, rest)) if flag == "--no-pty" => (Some(false), rest),
        _ => (None, arguments),
    };
    let directory = selected(r, name)?;
    let identity = registry::instance(&directory)?;
    let _owner = r.owner_lock(&identity.uuid)?;
    let mut prepared = prepare(r, &directory, arguments, false)?;
    let socket = r.socket(&identity.uuid)?;
    let control_path = socket.with_extension("gui");
    let control = super::control::Server::bind(&control_path, prepared.wayland)?;
    let exec = trames_host::exec::Server::bind(&socket, prepared.environment)?;
    let _record = record(&directory, &control_path, &prepared.config)?;
    let inner = super::console::Output::new()?;
    if terminal.unwrap_or_else(|| inner.is_terminal()) {
        prepared.runtime.enable_terminal(Default::default())?;
    }
    let mut output = super::memory::Output::new(
        super::services::Output {
            inner,
            control,
            exec,
        },
        prepared.managed,
    )?;
    complete(&mut prepared.runtime, &mut output)
}
fn boot(r: &Registry, name: &str, ready: &str) -> Result<u8> {
    use std::os::windows::io::AsRawHandle;
    // Open in the resident process: no parent console, pipe, lock or socket
    // handle is inherited by the new lifetime.
    let identity = registry::instance(&selected(r, name)?)?;
    let log = File::options()
        .create(true)
        .append(true)
        .open(r.root.join("logs").join(format!("{}.log", identity.uuid)))?;
    unsafe {
        use windows_sys::Win32::System::Console::*;
        if SetStdHandle(STD_OUTPUT_HANDLE, log.as_raw_handle()) == 0
            || SetStdHandle(STD_ERROR_HANDLE, log.as_raw_handle()) == 0
        {
            return Err(std::io::Error::last_os_error().into());
        }
    }
    // Standard handles must outlive boot() returning an error: main reports
    // that error after this function unwinds. Windows closes the log at exit.
    static LOG: std::sync::OnceLock<File> = std::sync::OnceLock::new();
    LOG.set(log)
        .map_err(|_| "resident log was already installed")?;
    let directory = selected(r, name)?;
    let identity = registry::instance(&directory)?;
    let _owner = r.owner_lock(&identity.uuid)?;
    let mut prepared = prepare(r, &directory, &[], true)?;
    let socket = r.socket(&identity.uuid)?;
    let control_path = socket.with_extension("gui");
    let control = super::control::Server::bind(&control_path, prepared.wayland)?;
    let exec = trames_host::exec::Server::bind(&socket, prepared.environment)?;
    let console = trames_host::console::Console::bind(&socket)?;
    let inner = super::services::Hosted::new(
        console,
        prepared
            .terminals
            .take()
            .ok_or("terminal services missing")?,
    );
    let _record = record(&directory, &control_path, &prepared.config)?;
    let mut output = super::memory::Output::new(
        super::services::Output {
            inner,
            control,
            exec,
        },
        prepared.managed,
    )?;
    super::native::Ready::open(ready)?.signal()?;
    complete(&mut prepared.runtime, &mut output)
}
fn start(r: &Registry, name: &str) -> Result<()> {
    use std::os::windows::process::CommandExt;
    let directory = selected(r, name)?;
    let identity = registry::instance(&directory)?;
    let _lifecycle = r.lifecycle_lock(&identity.uuid)?;
    if r.running(&identity.uuid)? {
        println!("{} is already running", identity.name);
        return Ok(());
    }
    trames_whpx::probe()?;
    let event = format!("Local\\Trames-Ready-{}", model::uuid()?);
    let ready = super::native::Ready::create(&event)
        .map_err(|error| format!("create startup event: {error}"))?;
    let log = r.root.join("logs").join(format!("{}.log", identity.uuid));
    File::options()
        .create(true)
        .append(true)
        .open(&log)
        .map_err(|error| format!("open resident log: {error}"))?;
    let mut child = Command::new(std::env::current_exe()?)
        .args(["env", "_boot", &identity.uuid, &event])
        .creation_flags(
            windows_sys::Win32::System::Threading::CREATE_NO_WINDOW
                | windows_sys::Win32::System::Threading::CREATE_BREAKAWAY_FROM_JOB,
        )
        .inherit_handles(false)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()
        .map_err(|error| format!("cannot create resident Windows process: {error}"))?;
    if let Err(error) = ready.wait(&child) {
        let _ = child.kill();
        let _ = child.wait();
        return Err(format!(
            "environment startup failed: {error}; log: {}",
            log.display()
        )
        .into());
    }
    println!("Started {}", identity.name);
    Ok(())
}
fn stop(r: &Registry, name: &str) -> Result<()> {
    super::native::publish_identity()?;
    use std::os::windows::io::AsRawHandle;
    let directory = selected(r, name)?;
    let identity = registry::instance(&directory)?;
    let _lifecycle = r.lifecycle_lock(&identity.uuid)?;
    if !r.running(&identity.uuid)? {
        println!("{} is already stopped", identity.name);
        return Ok(());
    }
    let owner: Owner = serde_json::from_slice(&fs::read(directory.join("owner.json"))?)?;
    let mut socket = trames_platform::local_net::UnixStream::connect(
        r.socket(&identity.uuid)?.with_extension("gui"),
    )?;
    let process = super::native::Process::peer(&socket, false)?;
    if owner.version != 1 || owner.pid != process.pid || owner.created != process.created {
        return Err("environment process identity changed; refresh and retry".into());
    }
    super::control::send(&mut socket, serde_json::json!({"kind":"stop"}))?;
    if unsafe {
        windows_sys::Win32::System::Threading::WaitForSingleObject(
            process.handle.as_raw_handle(),
            30000,
        )
    } != windows_sys::Win32::Foundation::WAIT_OBJECT_0
    {
        return Err("environment did not stop within 30 seconds".into());
    }
    println!("Stopped {}", identity.name);
    Ok(())
}
fn exec(r: &Registry, name: &str, arguments: &[String]) -> Result<u8> {
    super::native::publish_identity()?;
    use std::io::{Read, Write};
    let directory = selected(r, name)?;
    let identity = registry::instance(&directory)?;
    let owner: Owner = serde_json::from_slice(&fs::read(directory.join("owner.json"))?)?;
    if !r.running(&identity.uuid)? {
        return Err("start the environment first".into());
    }
    let arguments = arguments.strip_prefix(&["--".into()]).unwrap_or(arguments);
    if arguments.is_empty() {
        return Err("guest command is empty".into());
    }
    let request = trames_host::exec::Request {
        argv: arguments.to_vec(),
        user: Some(owner.user),
        cwd: (!owner.cwd.is_empty()).then_some(owner.cwd),
        ..Default::default()
    };
    let mut socket = trames_platform::local_net::UnixStream::connect(trames_host::exec::path(
        &r.socket(&identity.uuid)?,
    ))?;
    let process = super::native::Process::peer(&socket, false)?;
    if owner.version != 1 || owner.pid != process.pid || owner.created != process.created {
        return Err("environment process identity changed; refresh and retry".into());
    }
    let bytes = serde_json::to_vec(&request)?;
    if bytes.len() > trames_host::exec::LIMIT {
        return Err("exec request exceeds 64 KiB".into());
    }
    socket.write_all(trames_host::exec::MAGIC)?;
    socket.write_all(&(bytes.len() as u32).to_be_bytes())?;
    socket.write_all(&bytes)?;
    socket.write_all(&[1, 0, 0, 0, 0])?; // explicit input EOF; interactive windows use guest PTYs
    loop {
        let mut header = [0; 5];
        socket.read_exact(&mut header)?;
        let size = u32::from_be_bytes(header[1..].try_into().unwrap()) as usize;
        if size > trames_host::exec::LIMIT {
            return Err("invalid exec response length".into());
        }
        let mut bytes = vec![0; size];
        socket.read_exact(&mut bytes)?;
        match header[0] {
            1 => {
                std::io::stdout().write_all(&bytes)?;
                std::io::stdout().flush()?;
            }
            2 | 4 => {
                std::io::stderr().write_all(&bytes)?;
                std::io::stderr().flush()?;
            }
            3 if size == 4 => {
                let code = i32::from_be_bytes(bytes.try_into().unwrap());
                return Ok(exec_status(code));
            }
            _ => return Err("invalid exec response kind".into()),
        }
    }
}
fn exec_status(status: i32) -> u8 {
    if status < 0 {
        1
    } else if status & 0x7f == 0 {
        (status >> 8) as u8
    } else {
        128u8.saturating_add((status & 0x7f) as u8)
    }
}
fn put(r: &Registry, name: &str, host: &str, guest: &str, executable: bool) -> Result<()> {
    if !guest.starts_with('/') || guest.as_bytes().contains(&0) {
        return Err("guest destination must be an absolute Linux path".into());
    }
    let directory = selected(r, name)?;
    let identity = registry::instance(&directory)?;
    let _lifecycle = r.lifecycle_lock(&identity.uuid)?;
    let _owner = r.owner_lock(&identity.uuid)?;
    let mut vfs = Vfs::open_disk(directory.join("store"), DiskOptions::default())?;
    let mut input = File::open(host)?;
    vfs.import_reader(guest.as_bytes(), &mut input, executable)?;
    vfs.sync()?;
    println!("Imported {guest}");
    Ok(())
}
pub(super) fn dispatch(args: &[OsString], manager: bool) -> Result<u8> {
    let args = args
        .iter()
        .map(|arg| {
            arg.to_str()
                .map(str::to_owned)
                .ok_or("arguments must be Unicode")
        })
        .collect::<std::result::Result<Vec<_>, _>>()?;
    let r = root()?;
    match args.as_slice() {
        [command] if (manager && command == "snapshot") || (!manager && command == "list") => {
            println!("{}", serde_json::to_string(&snapshot(&r)?)?)
        }
        [command, name] if manager && (command == "validate" || command == "save") => {
            println!("{}", super::manager::edit(&r, name, command == "save")?);
        }
        [command, name, rest @ ..] if !manager && command == "create" => create(&r, name, rest)?,
        [command, name, rest @ ..] if !manager && command == "run" => return run(&r, name, rest),
        [command, name] if !manager && command == "start" => start(&r, name)?,
        [command, name] if !manager && command == "stop" => stop(&r, name)?,
        [command, name, event] if !manager && command == "_boot" => return boot(&r, name, event),
        [command, name, rest @ ..] if !manager && command == "exec" => return exec(&r, name, rest),
        [command, name, host, guest] if !manager && command == "put" => {
            put(&r, name, host, guest, false)?
        }
        [command, name, host, guest, flag]
            if !manager && command == "put" && flag == "--executable" =>
        {
            put(&r, name, host, guest, true)?
        }
        _ => return Err(
            "usage: trames env list|create NAME [--distro alpine|debian]|run NAME [-- COMMAND...]"
                .into(),
        ),
    }
    Ok(0)
}

#[cfg(test)]
mod status_tests {
    #[test]
    fn original_host_wait_status_becomes_command_exit_code() {
        for (status, expected) in [
            (0, 0),
            (37 << 8, 37),
            (255 << 8, 255),
            (15, 143),
            (11 | 128, 139),
            (-2, 1),
        ] {
            assert_eq!(super::exec_status(status), expected);
        }
    }
}
