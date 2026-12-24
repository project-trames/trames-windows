// SPDX-License-Identifier: GPL-3.0-or-later
//! Owner grants and Hosted mounts. The monitor uses the same backend.
use super::product;
use std::{path::Path, sync::Arc};
use trames_distro::{
    environment::{self as model, Grant, Manifest},
    registry::{self, Registry},
};
use trames_vfs::{
    directory_export::{root, Share},
    Vfs,
};

pub(super) fn grant(
    r: &Registry,
    name: &str,
    alias: &str,
    source: Option<(&str, &str)>,
) -> product::Result<()> {
    if alias.is_empty()
        || !alias
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b"-_".contains(&b))
    {
        return Err("share alias must contain only letters, digits, - or _".into());
    }
    let directory = product::selected(r, name)?;
    let _lock = r.metadata_lock()?;
    let config = registry::load(&directory)?;
    let mut grant = super::networks::grants(&directory, &config)?;
    if let Some((path, mode)) = source {
        let readonly = match mode {
            "ro" => true,
            "rw" => false,
            _ => return Err("expected ro or rw".into()),
        };
        let host = Path::new(path).canonicalize()?;
        root(&host)?;
        grant.shares.insert(
            alias.into(),
            model::Share {
                host: host.to_str().ok_or("invalid share path")?.into(),
                readonly,
            },
        );
    } else {
        grant.shares.remove(alias).ok_or("unknown share")?;
    }
    registry::atomic_write(
        &directory.join("grants.toml"),
        model::encode(&model::Authorization {
            environment_uuid: config.environment.uuid,
            grant,
        })?
        .as_bytes(),
    )?;
    println!("Host grants updated. Changes apply on next start.");
    Ok(())
}

pub(super) fn attach(v: &mut Vfs, m: &Manifest, g: &Grant) -> product::Result<()> {
    if m.mounts
        .iter()
        .any(|item| item.share.is_none() || item.target == "/")
    {
        return Err("Windows mounts need a granted alias and a non-root target".into());
    }
    for item in g.mounts(m)? {
        let path = Path::new(item.host.as_deref().ok_or("missing resolved source")?);
        let backend = Share::open_root(path, item.readonly)?;
        trames_vfs::rootfs::mkdirs(v, item.target.as_bytes())?;
        v.mount_native(item.target.as_bytes(), item.readonly, Arc::new(backend))
            .map_err(|err| format!("mount {}: {err}", item.target))?;
    }
    Ok(())
}
