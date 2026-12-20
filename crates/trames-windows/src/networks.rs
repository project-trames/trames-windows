// SPDX-License-Identifier: GPL-3.0-or-later
//! Windows selects the existing registry; network policy and transport are shared.
use super::product::{Result, selected, validate};
use std::{fs, path::Path};
use trames_distro::{
    environment::{self as model, Grant, Manifest},
    networks::Networks,
    registry::{self, Registry},
};

pub(super) fn grants(directory: &Path, config: &Manifest) -> Result<Grant> {
    match fs::read_to_string(directory.join("grants.toml")) {
        Ok(text) => {
            let auth: model::Authorization = model::decode(&text)?;
            Ok(auth.for_environment(&config.environment.uuid)?.clone())
        }
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(Grant::default()),
        Err(e) => Err(e.into()),
    }
}
pub(super) fn dispatch(r: &Registry, args: &[String]) -> Result<u8> {
    Networks::at(&r.root).dispatch(args)
}
pub(super) fn assemble(
    r: &Registry,
    directory: &Path,
    config: &Manifest,
    vfs: &mut trames_vfs::Vfs,
) -> Result<Option<trames_net::Fabric>> {
    match config.network.mode {
        model::NetworkMode::Host => vfs.configure_network(trames_vfs::NetworkMode::Full)?,
        model::NetworkMode::None => vfs.configure_network(trames_vfs::NetworkMode::Off)?,
        model::NetworkMode::Bridge => {
            let args = Networks::at(&r.root).arguments(config, &grants(directory, config)?)?;
            let value = |flag: &str| {
                args.windows(2)
                    .find(|p| p[0] == flag)
                    .map(|p| p[1].as_str())
                    .ok_or("missing shared network argument")
            };
            let directory = Path::new(value("--network-link")?);
            let id: u8 = value("--network-id")?.parse()?;
            let nat: bool = value("--network-nat")?.parse()?;
            let fabric = trames_net::Fabric::new()?;
            fabric.attach_named(directory, id, nat, Some(&config.environment.name))?;
            for p in &config.network.publish {
                let ip = if p.host.is_ipv4() {
                    std::net::Ipv4Addr::new(10, 0, 0, id).into()
                } else {
                    std::net::Ipv6Addr::new(0xfd00, 0, 0, 0, 0, 0, 0, u16::from(id)).into()
                };
                fabric.publish(
                    p.host,
                    std::net::SocketAddr::new(ip, p.guest),
                    if p.protocol == "tcp" { 1 } else { 2 },
                )?;
            }
            // Loopback would also reject bridge peers. The attachment's NAT
            // policy gates egress independently of ordinary virtual L2 traffic.
            vfs.configure_virtual_network(&fabric, id, trames_vfs::NetworkMode::Outbound)?;
            return Ok(Some(fabric));
        }
    }
    Ok(None)
}
pub(super) fn permission(
    r: &Registry,
    name: &str,
    capability: &str,
    value: &str,
    expected: Option<&str>,
) -> Result<serde_json::Value> {
    if !matches!(capability, "ports" | "clipboard") {
        return Err("unsupported Windows host grant".into());
    }
    let enabled = match value {
        "on" => true,
        "off" => false,
        _ => return Err("grant value must be on or off".into()),
    };
    let directory = selected(r, name)?;
    let _metadata = r.metadata_lock()?;
    if let Some(expected) = expected {
        if super::manager::revision(&directory)? != expected {
            return Err("configuration changed; refresh before changing the host grant".into());
        }
    }
    let config = registry::load(&directory)?;
    let mut grant = grants(&directory, &config)?;
    grant.set_permission(capability, enabled)?;
    registry::atomic_write(
        &directory.join("grants.toml"),
        model::encode(&model::Authorization {
            environment_uuid: config.environment.uuid,
            grant: grant.clone(),
        })?
        .as_bytes(),
    )?;
    Ok(
        serde_json::json!({"grants":grant,"revision":super::manager::revision(&directory)?,"applies_on_restart":true}),
    )
}
pub(super) fn publication(
    r: &Registry,
    name: &str,
    host: &str,
    guest: Option<&str>,
    protocol: &str,
) -> Result<()> {
    if !matches!(protocol, "tcp" | "udp") {
        return Err("publication protocol must be tcp or udp".into());
    }
    let host = host.parse::<std::net::SocketAddr>()?;
    if host.port() == 0 {
        return Err("published host port must be 1..65535".into());
    }
    let directory = selected(r, name)?;
    let _metadata = r.metadata_lock()?;
    let mut config = registry::load(&directory)?;
    let position = config
        .network
        .publish
        .iter()
        .position(|p| p.host == host && p.protocol == protocol);
    if let Some(guest) = guest {
        if position.is_some() {
            return Err("host endpoint is already published; unpublish it first".into());
        }
        config.network.publish.push(model::Publish {
            protocol: protocol.into(),
            host,
            guest: guest.parse()?,
        });
    } else {
        config
            .network
            .publish
            .remove(position.ok_or("host endpoint is not published")?);
    }
    validate(&config)?;
    r.save(&directory, &config)?;
    println!("Port configuration saved; restart the environment to apply");
    Ok(())
}
