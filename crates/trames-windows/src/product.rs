// SPDX-License-Identifier: GPL-3.0-or-later
//! Native product lifetime around the original cold registry and guest store.
mod deployment;
use deployment::{Kernel, Profile};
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
    let path = super::channel::Channel::data_root()?;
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
            Ok(config) => {
                let (grants, grants_error) = match super::networks::grants(&path, &config) {
                    Ok(g) => (Some(g), None), Err(e) => (None, Some(e.to_string())),
                };
                let running = r.running(&identity.uuid)?;
                let current_kernel = running.then(|| {
                    fs::read(path.join("owner.json")).ok().and_then(|bytes| serde_json::from_slice::<Owner>(&bytes).ok())
                        .and_then(|o| o.kernel.or_else(|| (o.control.extension()? == "ctl").then_some(Kernel::Guest)))
                }).flatten();
                let (deployment, deployment_error) = match Profile::load(&path, &config) {
                    Ok(p) => (p, None), Err(e) => (Profile::defaults(&config), Some(e.to_string())),
                };
                let profile = path.join("env.toml");
                let explicit = profile.is_file();
                rows.push(serde_json::json!({"path":path,"profile":profile,"source":if explicit {"host"} else {"guest"},"source_note":if explicit {"Explicit host profile"} else {"Guest profile, cached at last start; omitted values use defaults"},"config":config,"running":running,"current_kernel":current_kernel,"deployment":deployment,"deployment_error":deployment_error,"control":r.socket(&identity.uuid)?.with_extension("gui"),"revision":super::manager::revision(&path)?,"grants":grants,"grants_error":grants_error,"error":null}));
            },
            Err(error) => rows.push(serde_json::json!({"path":path,"config":{"environment":{"name":identity.name,"uuid":identity.uuid},"image":{"distribution":identity.distribution}},"running":false,"error":error.to_string()})),
        }
    }
    let (global, global_error) = match r.config() {
        Ok(c) => (c, None),
        Err(e) => (registry::CliConfig::default(), Some(e.to_string())),
    };
    let (networks, networks_error) = match trames_distro::networks::Networks::at(&r.root).listing()
    {
        Ok(n) => (n, None),
        Err(e) => (Vec::new(), Some(e.to_string())),
    };
    Ok(
        serde_json::json!({"version":1,"app_version":env!("CARGO_PKG_VERSION"),"channel":super::channel::Channel::installed()?.name(),"registry":r.root,"global_path":r.root.join("config.toml"),"environments":rows,"global":global,"global_error":global_error,"product":"Trames","networks":networks,"networks_error":networks_error,"capabilities":[{"key":"clipboard","title":"Clipboard","help":"Clipboard permission for guest integrations. Windows Terminal copy and paste is separate.","device":"clipboard"},{"key":"ports","title":"Port management","help":"Authorize host port publication; changes apply on restart","device":"port-forward"}],"fields":super::manager::fields()}),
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
fn has_systemd(directory: &Path) -> Result<bool> {
    let vfs = Vfs::open_disk(directory.join("store"), DiskOptions::default())?;
    Ok(vfs.open_executable(b"/usr/lib/systemd/systemd").is_ok()
        && vfs.open_executable(b"/usr/bin/dbus-daemon").is_ok())
}

// Called on a private stage or with exclusive ownership of a stopped guest.
fn ensure_systemd(r: &Registry, directory: &Path) -> Result<()> {
    if has_systemd(directory)? {
        return Ok(());
    }
    if registry::instance(directory)?.distribution != "debian" {
        return Err(
            "This image needs systemd and D-Bus preinstalled. Select shell or use Debian.".into(),
        );
    }
    provision_debian(r, directory, true, "minimal")
}

fn provision_debian(r: &Registry, directory: &Path, systemd: bool, packages: &str) -> Result<()> {
    let mut args: Vec<String> = vec![
        "/bin/sh".into(),
        "-ec".into(),
        r#"export DEBIAN_FRONTEND=noninteractive
apt-get -o Acquire::Retries=1 -o Acquire::http::Timeout=30 update --error-on=any
apt-get install -y --no-install-recommends "$@"
apt-get clean
test -x /usr/bin/whiptail && test -x /bin/bash
"#
        .into(),
        "trames-setup".into(),
        "whiptail".into(),
    ];
    if packages != "minimal" {
        args.extend(
            trames_distro::packages::STANDARD
                .split_whitespace()
                .map(String::from),
        );
    }
    if packages == "development" {
        args.extend(
            trames_distro::packages::DEVELOPMENT
                .split_whitespace()
                .map(String::from),
        );
    }
    if systemd {
        args.extend(["systemd".into(), "dbus".into()]);
    }
    println!("Preparing Debian packages: {}", args[4..].join(" "));
    let mut prepared = prepare(r, directory, &args, HostedLaunch::Install)?;
    let mut output = super::memory::Output::new(super::console::Output::new()?, prepared.managed)?;
    let result = prepared.runtime.run(&mut output, u64::MAX);
    prepared.runtime.linux.vfs.sync()?;
    drop(prepared);
    if result?.code != 0 || (systemd && !has_systemd(directory)?) {
        return Err("Debian package setup failed. Check networking and apt.".into());
    }
    Ok(())
}

fn maintain(r: &Registry, name: &str, remove: bool) -> Result<()> {
    let directory = selected(r, name)?;
    let id = registry::instance(&directory)?.uuid;
    let _lifecycle = r.lifecycle_lock(&id)?;
    let _owner = r.owner_lock(&id)?;
    if !remove {
        return ensure_systemd(r, &directory);
    }
    // Detach atomically so readers never see a partially erased registry entry.
    let trash = r
        .root
        .join("environments")
        .join(format!(".deleted-{}", model::uuid()?));
    {
        let _metadata = r.metadata_lock()?;
        if registry::instance(&directory)?.uuid != id
            || directory.file_name() != Some(std::ffi::OsStr::new(&id))
        {
            return Err("environment identity changed".into());
        }
        fs::rename(&directory, &trash)?;
    }
    fs::remove_dir_all(&trash).map_err(|e| {
        format!(
            "Environment detached but cleanup failed at {}: {e}",
            trash.display()
        )
    })?;
    Ok(())
}

fn create(r: &Registry, name: &str, args: &[String]) -> Result<()> {
    registry::name(name)?;
    if r.directory(name)?.exists() {
        return Err("environment already exists".into());
    }
    let mut init = None;
    let mut distribution = "debian";
    let (mut profile, mut packages, mut cpus, mut memory, mut clipboard) =
        (None, None, None, None, None);
    let mut seen = std::collections::BTreeSet::new();
    let (mut archive, mut custom, mut expected) = (None, None, None);
    let (options, remainder) = args.as_chunks::<2>();
    for option in options {
        if !seen.insert(option[0].as_str()) {
            return Err(format!("repeated create option: {}", option[0]).into());
        }
        match option[0].as_str() {
            "--config" => profile = Some(Path::new(&option[1])),
            "--packages" => packages = Some(option[1].as_str()),
            "--cpus" => cpus = Some(option[1].as_str()),
            "--memory" => memory = Some(option[1].as_str()),
            "--clipboard" => {
                clipboard = Some(match option[1].as_str() {
                    "on" => true,
                    "off" => false,
                    _ => return Err("expected --clipboard on or off".into()),
                })
            }
            "--init" if init.is_none() => {
                init = Some(match option[1].as_str() {
                    "shell" => model::Init::Shell,
                    "systemd" => model::Init::Systemd,
                    _ => return Err("expected shell or systemd".into()),
                })
            }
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
    let mut config = if let Some(path) = profile {
        if seen.contains("--distro") || custom.is_some() || archive.is_some() || expected.is_some()
        {
            return Err("use --config without other image options".into());
        }
        Manifest::parse(&fs::read_to_string(path)?)?
    } else {
        r.config()?.defaults.using_image(if custom.is_some() {
            "custom"
        } else {
            distribution
        })
    };
    let custom = custom.map(PathBuf::from).or_else(|| {
        config.image.source.as_ref().map(|source| {
            profile
                .and_then(Path::parent)
                .unwrap_or(Path::new("."))
                .join(source)
        })
    });
    if custom.is_some() && archive.is_some() {
        return Err("choose --rootfs or --archive".into());
    }
    if expected.is_some() && custom.is_none() {
        return Err("--sha256 requires --rootfs".into());
    }
    if custom.is_some() {
        config.image.distribution = "custom".into();
    }
    let distribution = config.image.distribution.clone();
    let distribution = distribution.as_str();
    let packages = packages.unwrap_or(if distribution == "debian" {
        "standard"
    } else {
        "minimal"
    });
    if !matches!(packages, "minimal" | "standard" | "development")
        || (distribution != "debian" && packages != "minimal")
    {
        return Err("tool presets require the built-in Debian image".into());
    }
    let explicit = profile.is_some() || init.is_some() || cpus.is_some() || memory.is_some();
    if let Some(mode) = init {
        config.boot.mode = mode;
    }
    if distribution == "alpine" && config.boot.mode == model::Init::Systemd {
        return Err("Alpine uses shell. Choose Debian for systemd.".into());
    }
    if let Some(value) = cpus {
        config.resources.cpus = if value == "all" {
            model::CpuCount::default()
        } else {
            model::CpuCount::Count(value.parse()?)
        };
    }
    if let Some(value) = memory {
        config.resources.memory = value.into();
    }
    config.environment.name = name.into();
    config.environment.uuid = model::uuid()?;
    validate(&config)?;
    config.resources.cpus.resolve(
        std::thread::available_parallelism()
            .map_or(1, usize::from)
            .min(32),
    )?;
    let profile_sha = config.image.sha256.clone();
    let expected = expected.or_else(|| (!profile_sha.is_empty()).then_some(profile_sha.as_str()));
    let source = if let Some(path) = custom.as_ref() {
        path.clone()
    } else {
        let (_, pinned) = catalog(distribution)?;
        if expected.is_some_and(|hash| hash != pinned) {
            return Err("profile SHA-256 does not match the pinned amd64 image".into());
        }
        source(r, distribution, archive)?
    };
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
    r.register(&stage.0, &config, explicit)?;
    if let Some(enabled) = clipboard {
        let mut grant = super::networks::grants(&stage.0, &config)?;
        grant.clipboard = enabled;
        registry::atomic_write(
            &stage.0.join("grants.toml"),
            model::encode(&model::Authorization {
                environment_uuid: config.environment.uuid.clone(),
                grant,
            })?
            .as_bytes(),
        )?;
    }
    if config.image.distribution == "debian" {
        provision_debian(
            r,
            &stage.0,
            config.boot.mode == model::Init::Systemd,
            packages,
        )?;
    } else if config.boot.mode == model::Init::Systemd {
        ensure_systemd(r, &stage.0)?;
    }
    r.publish(&stage.0, &config)?;
    println!("Created {name} ({})", config.image.distribution);
    Ok(())
}
pub(super) fn validate(config: &Manifest) -> Result<()> {
    config.validate()?;
    let mut published = std::collections::BTreeSet::new();
    for p in &config.network.publish {
        if p.host.port() == 0 || !published.insert((&p.protocol, p.host)) {
            return Err(
                "published host endpoints must use nonzero, unique protocol/address ports".into(),
            );
        }
    }
    if let Some(name) = &config.network.bridge {
        registry::name(name)?;
    }
    config.components.vulkan.resolve(true)?;
    config.components.vaapi.resolve(true)?;
    config.components.thunking.resolve(false)?;
    Ok(())
}
type Runtime = trames_session::Runtime<trames_whpx::Cpu>;
struct Prepared {
    runtime: Runtime,
    login_argv: Vec<String>,
    managed: bool,
    wayland: Option<trames_wayland::Server>,
    terminals: Option<trames_distro::terminals::NativeTerminals>,
    environment: Vec<String>,
    config: Manifest,
    init: Option<trames_distro::systemd::Monitor>,
    _network: Option<trames_net::Fabric>,
}
// Both deployments select the same guest driver assets and toolkit defaults.
fn guest_bundle() -> Result<PathBuf> {
    Ok(std::env::var_os("TRAMES_GUEST_ASSETS")
        .map(PathBuf::from)
        .unwrap_or(
            std::env::current_exe()?
                .parent()
                .ok_or("missing executable directory")?
                .join("guest"),
        ))
}
fn graphics(config: &Manifest, vfs: &mut Vfs) -> Result<(bool, Vec<String>)> {
    let bundle = guest_bundle()?;
    let exists = |vfs: &mut Vfs, path: &[u8]| -> Result<bool> {
        match vfs.stat_at(-100, path) {
            Ok(_) => Ok(true),
            Err(trames_vfs::Errno(2)) => Ok(false),
            Err(e) => Err(e.into()),
        }
    };
    let libc = match (
        exists(vfs, b"/lib/ld-musl-x86_64.so.1")?,
        exists(vfs, b"/lib64/ld-linux-x86-64.so.2")?,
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
        trames_distro::prepare_vulkan_icd(&bundle, vfs)?;
    }
    let zink = vulkan && trames_distro::prepare_zink(&bundle, vfs)?;
    let mut environment = Vec::new();
    if config.display.windows {
        environment.extend([
            "WAYLAND_DISPLAY=wayland-0".into(),
            "GDK_BACKEND=wayland".into(),
            "QT_QPA_PLATFORM=wayland".into(),
            "MOZ_ENABLE_WAYLAND=1".into(),
            trames_wayland::NATIVE_DECORATION_ENV.into(),
        ]);
    }
    if zink {
        let vendor = trames_distro::ZINK_VENDOR_MANIFEST;
        if libc == Some("glibc") && exists(vfs, vendor.as_bytes())? {
            environment.push(format!("__EGL_VENDOR_LIBRARY_FILENAMES={vendor}"));
        }
        environment.extend([
            format!("LD_LIBRARY_PATH={}", trames_distro::ZINK_LIBRARY_PATH),
            "GALLIUM_DRIVER=zink".into(),
            "MESA_LOADER_DRIVER_OVERRIDE=zink".into(),
            "LIBGL_KOPPER_WAYLAND_NO_DRM=true".into(),
            "VK_DRIVER_FILES=/usr/share/vulkan/icd.d/trames.json".into(),
        ]);
    }
    Ok((vulkan, environment))
}
enum HostedLaunch {
    Install,
    Run { cuda: bool },
    Service,
}

fn prepare(
    r: &Registry,
    directory: &Path,
    arguments: &[String],
    launch: HostedLaunch,
) -> Result<Prepared> {
    let installing = matches!(launch, HostedLaunch::Install);
    let resident = matches!(launch, HostedLaunch::Service);
    let cuda = !installing
        && (matches!(launch, HostedLaunch::Run { cuda: true })
            || trames_distro::resident::cuda_requested());
    let mut vfs = Vfs::open_disk(directory.join("store"), DiskOptions::default())?;
    let config = if installing {
        // Provision as guest root even when repairing a broken PID 1 selection.
        let mut config = registry::load(directory)?;
        config.boot.mode = model::Init::Shell;
        config.session.user = "root".into();
        config.session.cwd = "/".into();
        config.display.windows = false;
        config
    } else {
        let _metadata = r.metadata_lock()?;
        registry::effective(directory, &r.config()?.defaults, &mut vfs)?
    };
    validate(&config)?;
    if config.boot.mode == model::Init::Android {
        return Err("Android requires the Guest kernel on Windows".into());
    }
    let (vulkan, mut display_env) = if installing {
        (false, Vec::new())
    } else {
        graphics(&config, &mut vfs)?
    };
    let audio_output = !installing && config.components.audio;
    let audio_input = !installing && config.components.audio_input;
    if audio_output || audio_input {
        trames_distro::audio::prepare_available(&guest_bundle()?, &mut vfs)?;
    }
    let video = if installing {
        false
    } else {
        trames_distro::prepare_vaapi(&guest_bundle()?, &mut vfs, &config.components.vaapi)?
    };
    if video {
        trames_distro::add_vaapi_environment(&mut display_env);
    }
    if cuda {
        let backend =
            trames_platform::dxg::backend().ok_or("native D3DKMT discovery is unavailable")?;
        vfs.enable_dxg(backend)?;
    }
    config.kernel.apply(&vfs)?;
    let network = super::networks::assemble(r, directory, &config, &mut vfs)?;
    let systemd = config.boot.mode == model::Init::Systemd;
    trames_distro::systemd::ensure_machine_identity(&mut vfs)?;
    let init = if systemd {
        Some(trames_distro::systemd::prepare(&mut vfs)?)
    } else {
        trames_distro::boot::prepare_runtime_mounts(&mut vfs)?;
        trames_distro::boot::prepare_hostname(&mut vfs)?;
        None
    };
    if !installing && !config.mounts.is_empty() {
        let grants = super::networks::grants(directory, &config)?;
        if !systemd {
            // Shell boot normally publishes /dev only when its session starts.
            vfs.set_runtime_info(1, trames_vfs::RuntimeInfo::default());
        }
        super::shares::attach(&mut vfs, &config, &grants)?;
    }
    let login = config.resolve_login(&mut vfs);
    if !login.user_found && config.session.user != "root" {
        return Err("configured login user does not exist in the guest".into());
    }
    let arguments = arguments.strip_prefix(&["--".into()]).unwrap_or(arguments);
    if systemd && !arguments.is_empty() {
        return Err("systemd boot takes no command; use env exec after startup".into());
    }
    let terminals = if resident {
        let launcher = trames_distro::terminals::launcher_for_session(&config.session);
        Some(
            if systemd {
                trames_distro::terminals::NativeTerminals::for_systemd_launcher(&mut vfs, &launcher)
            } else {
                trames_distro::terminals::NativeTerminals::new(&mut vfs)
            }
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
    if !resident && !systemd {
        vfs.credentials = trames_vfs::Credentials::user(login.uid, login.gid);
    }
    vfs.chdir(login.cwd.as_bytes())?;
    let argv = if systemd {
        trames_distro::systemd::manager_argv()
    } else if resident {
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
    let executable =
        vfs.open_executable(argv.first().ok_or("guest command is empty")?.as_bytes())?;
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
        environment.push(format!("XDG_RUNTIME_DIR=/run/user/{}", login.uid));
    }
    environment.extend(display_env);
    if cuda {
        trames_distro::resident::add_cuda_environment(&mut environment);
    }
    if systemd {
        environment.extend([
            "container=trames".into(),
            "NOTIFY_SOCKET=/run/host/notify".into(),
        ]);
        if wayland.is_some() {
            trames_distro::systemd::file(&mut vfs,
                b"/run/systemd/system/console-getty.service.d/60-wayland.conf",
                format!("[Service]\nEnvironment=XDG_RUNTIME_DIR=/run/user/0 WAYLAND_DISPLAY=wayland-0 GDK_BACKEND=wayland QT_QPA_PLATFORM=wayland MOZ_ENABLE_WAYLAND=1 {}\n", trames_wayland::NATIVE_DECORATION_ENV).as_bytes())?;
        }
    }
    let mut options = trames_session::RuntimeOptions {
        vulkan_accelerator: vulkan,
        audio_output,
        audio_input,
        video_accelerator: video,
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
    let mut runtime = trames_session::Runtime::<trames_whpx::Cpu>::load_file_with_options(
        executable,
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
        login_argv: login.argv,
        managed: memory.is_none(),
        wayland,
        terminals,
        environment,
        config,
        init,
        _network: network,
    })
}
#[derive(serde::Serialize, serde::Deserialize)]
#[serde(deny_unknown_fields)]
struct Owner {
    #[serde(default)]
    kernel: Option<Kernel>,
    version: u32,
    run: String,
    pid: u32,
    created: u64,
    control: PathBuf,
    user: String,
    cwd: String,
    #[serde(default)]
    login_argv: Vec<String>,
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
fn record(
    kernel: Kernel,
    directory: &Path,
    control: &Path,
    config: &Manifest,
    login_argv: Vec<String>,
) -> Result<OwnedRecord> {
    super::native::publish_identity()?;
    let owner = Owner {
        kernel: Some(kernel),
        version: 1,
        run: model::uuid()?,
        pid: std::process::id(),
        created: super::native::created(unsafe {
            windows_sys::Win32::System::Threading::GetCurrentProcess()
        })?,
        control: control.into(),
        user: config.session.user.clone(),
        cwd: config.session.cwd.clone(),
        login_argv,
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
    let (cuda, options) = super::args::cuda_launch(arguments)?;
    let (guest, arguments) = match options.as_ref() {
        [flag, kernel, rest @ ..] if flag == "--kernel" && kernel == "guest" => (
            Some(trames_distro::resident::Foreground::parse(rest)?.with_cuda(cuda)),
            rest,
        ),
        [flag, kernel, rest @ ..] if flag == "--kernel" && kernel == "hosted" => (None, rest),
        [flag, ..] if flag == "--kernel" => return Err(trames_distro::resident::USAGE.into()),
        _ => (None, options.as_ref()),
    };
    let (terminal, arguments) = match arguments.split_first() {
        Some((flag, rest)) if flag == "--pty" => (Some(true), rest),
        Some((flag, rest)) if flag == "--no-pty" => (Some(false), rest),
        _ => (None, arguments),
    };
    let directory = selected(r, name)?;
    let identity = registry::instance(&directory)?;
    let _owner = r.owner_lock(&identity.uuid)?;
    if let Some(command) = guest {
        let mut vfs = Vfs::open_disk(directory.join("store"), DiskOptions::default())?;
        let config = {
            let _metadata = r.metadata_lock()?;
            registry::effective(&directory, &r.config()?.defaults, &mut vfs)?
        };
        validate(&config)?;
        let available = std::thread::available_parallelism().map_or(1, usize::from);
        if command.pty() {
            return super::exec::terminal(command, &config, &directory, vfs, available);
        }
        return command.run(&config, &directory, vfs, available);
    }
    let mut prepared = prepare(r, &directory, arguments, HostedLaunch::Run { cuda })?;
    let socket = r.socket(&identity.uuid)?;
    let control_path = socket.with_extension("gui");
    let control = super::control::Server::bind(&control_path, prepared.wayland)?;
    let exec = trames_host::exec::Server::bind(&socket, prepared.environment)?;
    let _record = record(
        Kernel::Hosted,
        &directory,
        &control_path,
        &prepared.config,
        prepared.login_argv,
    )?;
    let inner = super::console::Output::new()?;
    if terminal.unwrap_or_else(|| inner.is_terminal()) {
        prepared.runtime.enable_terminal(Default::default())?;
    }
    let mut output = super::memory::Output::new(
        super::services::Output {
            inner,
            control,
            exec,
            init: prepared.init.take(),
            ready: None,
            root_signal: None,
        },
        prepared.managed,
    )?;
    complete(&mut prepared.runtime, &mut output)
}
fn boot(r: &Registry, name: &str, ready: &str, options: &[String]) -> Result<u8> {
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
    if let [flag, mode, args @ ..] = options {
        if flag != "--kernel" || mode != "guest" {
            return Err("invalid deployment".into());
        }
        let failed = |stage: &str| {
            use std::io::Write;
            let _ = writeln!(std::io::stderr(), "Guest failed while {stage}");
        };
        let command = trames_distro::resident::Foreground::service(args)?;
        let mut vfs = Vfs::open_disk(directory.join("store"), DiskOptions::default())?;
        let config = {
            let _metadata = r.metadata_lock()?;
            registry::effective(&directory, &r.config()?.defaults, &mut vfs)?
        };
        validate(&config)?;
        let socket = r
            .socket(&identity.uuid)
            .inspect_err(|_| failed("resolving the control endpoint"))?;
        // The owner retains the authenticated stop endpoint through final
        // disk teardown. Only the monitor can duplicate its scene handles.
        let (command, control_path) = if config.display.windows {
            let (vulkan, environment) = if config.boot.mode == model::Init::Android {
                (config.components.vulkan.resolve(true)?, Vec::new())
            } else {
                graphics(&config, &mut vfs).inspect_err(|_| failed("preparing graphics"))?
            };
            (
                command.desktop(socket.with_extension("gui"), vulkan, environment),
                socket.with_extension("ctl"),
            )
        } else {
            (command, socket.with_extension("gui"))
        };
        let mut control = super::control::Server::bind(&control_path, None)
            .inspect_err(|_| failed("binding the stop socket"))?;
        let _record = record(
            Kernel::Guest,
            &directory,
            &control_path,
            &config,
            config.resolve_login(&mut vfs).argv,
        )?;
        let event =
            super::native::Ready::open(ready).inspect_err(|_| failed("opening the ready event"))?;
        let available = std::thread::available_parallelism().map_or(1, usize::from);
        return command.run_with_terminal(
            &config,
            &directory,
            vfs,
            available,
            (24, 80),
            |device| {
                trames_host::resident::serve(
                    device,
                    &socket,
                    || event.signal(),
                    |wait| {
                        control.bind_wake(wait.wake());
                        control.interest(wait)?;
                        control.poll()?;
                        Ok(control.stopped)
                    },
                )
            },
        );
    }
    let mut prepared = prepare(r, &directory, &[], HostedLaunch::Service)?;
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
    let _record = record(
        Kernel::Hosted,
        &directory,
        &control_path,
        &prepared.config,
        prepared.login_argv,
    )?;
    let mut output = super::memory::Output::new(
        super::services::Output {
            inner,
            control,
            exec,
            init: prepared.init.take(),
            ready: Some(super::native::Ready::open(ready)?),
            root_signal: None,
        },
        prepared.managed,
    )?;
    output.inner.signal_shell_ready()?;
    complete(&mut prepared.runtime, &mut output)
}
fn start(r: &Registry, name: &str, requested: &[String], restart: bool) -> Result<()> {
    use std::os::windows::process::CommandExt;
    let directory = selected(r, name)?;
    let identity = registry::instance(&directory)?;
    let _lifecycle = r.lifecycle_lock(&identity.uuid)?;
    if !restart && r.running(&identity.uuid)? {
        if !requested.is_empty() {
            return Err("environment already running; use restart to switch deployment".into());
        }
        println!("{} is already running", identity.name);
        return Ok(());
    }
    trames_whpx::probe()?;
    let (cuda, requested) = super::args::cuda_launch(requested)?;
    let options = deployment::resolve(r, &directory, &requested)?;
    if restart {
        stop_locked(r, &directory)?;
    }
    let event = format!("Local\\Trames-Ready-{}", model::uuid()?);
    let ready = super::native::Ready::create(&event)
        .map_err(|error| format!("create startup event: {error}"))?;
    let log = r.root.join("logs").join(format!("{}.log", identity.uuid));
    File::options()
        .create(true)
        .append(true)
        .open(&log)
        .map_err(|error| format!("open resident log: {error}"))?;
    use windows_sys::Win32::{
        Foundation::ERROR_ACCESS_DENIED,
        System::Threading::{CREATE_BREAKAWAY_FROM_JOB, CREATE_NO_WINDOW},
    };
    let mut command = Command::new(std::env::current_exe()?);
    if cuda {
        command.env("TRAMES_DXG_EXPERIMENTAL", "1");
    }
    command
        .args(["env", "_boot", &identity.uuid, &event])
        .args(options)
        .inherit_handles(false)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null());
    // Outlive short-lived launchers where permitted. Task Scheduler can deny
    // breakaway while allowing a child that stays in the launcher's job.
    let mut child = command
        .creation_flags(CREATE_NO_WINDOW | CREATE_BREAKAWAY_FROM_JOB)
        .spawn()
        .or_else(|error| {
            if error.raw_os_error() != Some(ERROR_ACCESS_DENIED as i32) {
                return Err(error);
            }
            command.creation_flags(CREATE_NO_WINDOW).spawn()
        })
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
    let directory = selected(r, name)?;
    let identity = registry::instance(&directory)?;
    let _lifecycle = r.lifecycle_lock(&identity.uuid)?;
    stop_locked(r, &directory)
}
fn stop_locked(r: &Registry, directory: &Path) -> Result<()> {
    super::native::publish_identity()?;
    use std::os::windows::io::AsRawHandle;
    let identity = registry::instance(directory)?;
    if !r.running(&identity.uuid)? {
        println!("{} is already stopped", identity.name);
        return Ok(());
    }
    let owner: Owner = serde_json::from_slice(&fs::read(directory.join("owner.json"))?)?;
    let endpoint = r.socket(&identity.uuid)?;
    if owner.control != endpoint.with_extension("gui")
        && owner.control != endpoint.with_extension("ctl")
    {
        return Err("unknown owner endpoint".into());
    }
    let mut socket = trames_platform::local_net::UnixStream::connect(&owner.control)?;
    let process = super::native::Process::peer(&socket, false)?;
    if owner.version != 1 || owner.pid != process.pid || owner.created != process.created {
        return Err("environment process identity changed; refresh and retry".into());
    }
    super::control::send(&mut socket, serde_json::json!({"kind":"stop"}))?;
    // Stock systemd services may legitimately spend 90 seconds in ExecStop.
    // Retain the authenticated process through shutdown and storage teardown;
    // the earlier 30-second client deadline could report failure during a
    // successful shutdown of a loaded desktop session.
    match unsafe {
        windows_sys::Win32::System::Threading::WaitForSingleObject(
            process.handle.as_raw_handle(),
            120_000,
        )
    } {
        windows_sys::Win32::Foundation::WAIT_OBJECT_0 => {}
        windows_sys::Win32::Foundation::WAIT_TIMEOUT => {
            return Err("environment did not stop within 120 seconds".into());
        }
        _ => return Err(std::io::Error::last_os_error().into()),
    }
    // Waiting for termination alone also succeeds on an aborted monitor.
    // Reject that result before a restart opens the same volume.
    let mut code = 0;
    if unsafe {
        windows_sys::Win32::System::Threading::GetExitCodeProcess(
            process.handle.as_raw_handle(),
            &mut code,
        )
    } == 0
    {
        return Err(std::io::Error::last_os_error().into());
    }
    if code != 0 {
        return Err(format!("environment shutdown failed with exit code {code}").into());
    }
    println!("Stopped {}", identity.name);
    Ok(())
}
fn exec(r: &Registry, name: &str, arguments: &[String]) -> Result<u8> {
    super::native::publish_identity()?;
    let directory = selected(r, name)?;
    let identity = registry::instance(&directory)?;
    if !r.running(&identity.uuid)? {
        return Err("start the environment first".into());
    }
    let owner: Owner = serde_json::from_slice(&fs::read(directory.join("owner.json"))?)?;
    let options = super::args::Exec::parse(arguments)?;
    let argv = if !options.argv.is_empty() {
        options.argv
    } else if !owner.login_argv.is_empty()
        && options.user.as_ref().is_none_or(|user| user == &owner.user)
    {
        owner.login_argv
    } else {
        // Older residents and alternate users do not have a resolved session.
        vec!["/bin/sh".into(), "-l".into()]
    };
    let request = trames_host::exec::Request {
        argv,
        user: options.user.or(Some(owner.user)),
        cwd: options
            .cwd
            .or_else(|| (!owner.cwd.is_empty()).then_some(owner.cwd)),
        environment: options.environment,
        ..Default::default()
    };
    let socket = trames_platform::local_net::UnixStream::connect(trames_host::exec::path(
        &r.socket(&identity.uuid)?,
    ))?;
    let process = super::native::Process::peer(&socket, false)?;
    if owner.version != 1 || owner.pid != process.pid || owner.created != process.created {
        return Err("environment process identity changed; refresh and retry".into());
    }
    super::exec::run(socket, request, options.tty).map_err(Into::into)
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
pub(super) fn network(args: &[OsString]) -> Result<u8> {
    let args = args
        .iter()
        .map(|s| {
            s.to_str()
                .map(str::to_owned)
                .ok_or("arguments must be Unicode")
        })
        .collect::<std::result::Result<Vec<_>, _>>()?;
    super::networks::dispatch(&root()?, &args)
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
        [command, name, capability, value, revision] if manager && command == "permission" => {
            println!(
                "{}",
                super::networks::permission(&r, name, capability, value, Some(revision))?
            );
        }
        [command, name, action, alias, source, mode]
            if !manager && command == "grant" && action == "share" =>
        {
            super::shares::grant(&r, name, alias, Some((source, mode)))?;
        }
        [command, name, action, alias] if !manager && command == "grant" && action == "unshare" => {
            super::shares::grant(&r, name, alias, None)?;
        }
        [command, name, capability, value] if !manager && command == "grant" => {
            println!(
                "{}",
                super::networks::permission(&r, name, capability, value, None)?
            );
        }
        [command, name] if !manager && command == "grant" => {
            let directory = selected(&r, name)?;
            println!(
                "{}",
                model::encode(&super::networks::grants(
                    &directory,
                    &registry::load(&directory)?
                )?)?
            );
        }
        [command, name, host, guest, rest @ ..]
            if !manager && command == "publish" && rest.len() <= 1 =>
        {
            super::networks::publication(
                &r,
                name,
                host,
                Some(guest),
                rest.first().map_or("tcp", String::as_str),
            )?;
        }
        [command, name, host, rest @ ..]
            if !manager && command == "unpublish" && rest.len() <= 1 =>
        {
            super::networks::publication(
                &r,
                name,
                host,
                None,
                rest.first().map_or("tcp", String::as_str),
            )?;
        }
        [command, rest @ ..] if !manager && command == "config" => {
            println!("{}", super::manager::cli(&r, rest)?);
        }
        [command] if (manager && command == "snapshot") || (!manager && command == "list") => {
            println!("{}", serde_json::to_string(&snapshot(&r)?)?)
        }
        [command, name] if manager && (command == "validate" || command == "save") => {
            println!("{}", super::manager::edit(&r, name, command == "save")?);
        }
        [command, name, path] if !manager && command == "backup" => {
            let id = registry::instance(&selected(&r, name)?)?.uuid;
            trames_distro::registry_data::backup(&r, &id, Path::new(path))?;
        }
        [command, name, path] if !manager && command == "restore" => {
            trames_distro::registry_data::restore(&r, name, Path::new(path), validate)?;
        }
        [command, name, path] if !manager && command == "import-store" => {
            trames_distro::registry_data::import_store(&r, name, Path::new(path), validate)?;
        }
        [command, name, rest @ ..] if !manager && command == "create" => create(&r, name, rest)?,
        [command, name, rest @ ..] if !manager && command == "run" => return run(&r, name, rest),
        [command, name] if command == "kernel" => {
            println!("{}", deployment::edit(&r, name, None)?);
        }
        [command, name, action, revision] if command == "kernel" && action == "set" => {
            println!("{}", deployment::edit(&r, name, Some(revision))?);
        }
        [command, name, args @ ..]
            if !manager && matches!(command.as_str(), "start" | "restart") =>
        {
            start(&r, name, args, command == "restart")?;
        }
        [command, name] if !manager && command == "remove" => maintain(&r, name, true)?,
        [command, name, flag, mode]
            if !manager && command == "setup" && flag == "--init" && mode == "systemd" =>
        {
            maintain(&r, name, false)?
        }
        [command, name] if !manager && command == "stop" => stop(&r, name)?,
        [command, name, event, options @ ..] if !manager && command == "_boot" => {
            return boot(&r, name, event, options);
        }
        [command, name, rest @ ..] if !manager && (command == "exec" || command == "shell") => {
            return exec(&r, name, rest);
        }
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
