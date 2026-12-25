// SPDX-License-Identifier: GPL-3.0-or-later
//! Cold configuration editing using the original manifest codec and validator.
use super::product::{validate, Result};
use serde_json::{json, Value};
use sha2::{Digest, Sha256};
use std::{
    collections::BTreeMap,
    fs,
    io::{self, Read},
    path::Path,
};
use trames_distro::{
    environment::Manifest,
    registry::{self, Registry},
};
pub(super) fn fields() -> Value {
    json!([
        {"path":"resources.cpus","title":"CPU cores","kind":"cpu"},
        {"path":"resources.memory","title":"Memory","kind":"text"},
        {"path":"resources.memory_limit","title":"Optional hard limit","kind":"optional"},
        {"path":"session.user","title":"Login user","kind":"text"},
        {"path":"session.cwd","title":"Working directory","kind":"text"},
        {"path":"components.vulkan","title":"Vulkan GPU","kind":"switch"},
        {"path":"components.audio","title":"Audio output","kind":"bool"},
        {"path":"components.audio_input","title":"Microphone","kind":"bool"},
        {"path":"components.vaapi","title":"Video acceleration","kind":"switch"},
        {"path":"display.windows","title":"Application windows","kind":"bool"},
        {"path":"network.mode","title":"Network mode","kind":"text"},
        {"path":"network.bridge","title":"Trames network","kind":"optional"},
        {"path":"network.publish","title":"Published ports","kind":"publish"},
        {"path":"interop.ports.enabled","title":"Request port publication","kind":"bool"},
        {"path":"boot.mode","title":"Boot mode","kind":"text"}
    ])
}
pub(super) fn revision(directory: &Path) -> Result<String> {
    let mut hash = Sha256::new();
    for file in [
        "instance.toml",
        "env.toml",
        "effective.toml",
        "grants.toml",
        "deployment.json",
    ] {
        hash.update(file.as_bytes());
        match fs::read(directory.join(file)) {
            Ok(bytes) => {
                hash.update([1]);
                hash.update(bytes)
            }
            Err(error) if error.kind() == io::ErrorKind::NotFound => hash.update([0]),
            Err(error) => return Err(error.into()),
        }
    }
    Ok(format!("{:x}", hash.finalize()))
}
#[derive(serde::Deserialize)]
#[serde(deny_unknown_fields)]
struct Patch {
    version: u32,
    revision: String,
    changes: BTreeMap<String, Value>,
}
fn prepare(directory: &Path, patch: Patch) -> Result<(Manifest, Value)> {
    if patch.version != 1 {
        return Err("unsupported manager protocol version".into());
    }
    if revision(directory)? != patch.revision {
        return Err("Configuration changed outside the manager. Reload before saving; your draft was preserved.".into());
    }
    let before = registry::load(directory)?;
    let mut after = before.clone();
    let mut changes = Vec::new();
    let descriptors = fields();
    for (path, value) in patch.changes {
        if path != "network"
            && path != "mounts"
            && !descriptors
                .as_array()
                .unwrap()
                .iter()
                .any(|field| field["path"] == path)
        {
            return Err(format!("unsupported manager field: {path}").into());
        }
        let original = serde_json::to_value(&before)?;
        let old = path
            .split('.')
            .try_fold(&original, |v, key| v.get(key))
            .cloned()
            .unwrap_or(Value::Null);
        registry::set(&mut after, &path, &serde_json::to_string(&value)?)?;
        if old != value {
            changes.push(json!({"path":path,"before":old,"after":value}))
        }
    }
    validate(&after)?;
    let reply =
        json!({"version":1,"toml":trames_distro::environment::encode(&after)?,"changes":changes});
    Ok((after, reply))
}
pub(super) fn edit(r: &Registry, name: &str, save: bool) -> Result<Value> {
    let mut bytes = Vec::new();
    io::stdin().take(1024 * 1024 + 1).read_to_end(&mut bytes)?;
    if bytes.len() > 1024 * 1024 {
        return Err("manager request exceeds 1 MiB".into());
    }
    let patch: Patch = serde_json::from_slice(&bytes)?;
    let directory = super::product::selected(r, name)?;
    let _metadata = r.metadata_lock()?;
    apply(r, &directory, patch, save)
}
fn apply(r: &Registry, directory: &Path, patch: Patch, save: bool) -> Result<Value> {
    let (config, mut reply) = prepare(directory, patch)?;
    if save {
        r.save(directory, &config)?;
        reply["revision"] = revision(directory)?.into();
        reply["config"] = serde_json::to_value(config)?;
    }
    Ok(reply)
}

/// Public CLI uses the same field set, manifest validator and atomic save as WinUI.
pub(super) fn cli(r: &Registry, args: &[String]) -> Result<Value> {
    match args {
        [command] if command == "fields" => Ok(fields()),
        [command, name, rest @ ..] if command == "get" && rest.len() <= 1 => {
            let directory = super::product::selected(r, name)?;
            let _metadata = r.metadata_lock()?;
            let config = serde_json::to_value(registry::load(&directory)?)?;
            if let Some(key) = rest.first() {
                key.split('.')
                    .try_fold(&config, |v, key| v.get(key))
                    .cloned()
                    .ok_or_else(|| format!("unknown configuration field: {key}").into())
            } else {
                Ok(json!({"revision":revision(&directory)?,"config":config}))
            }
        }
        [command, name, rest @ ..] if command == "set" => {
            let directory = super::product::selected(r, name)?;
            let _metadata = r.metadata_lock()?;
            let edit = super::args::ConfigEdit::parse(rest)?;
            let expected = edit.revision.unwrap_or(revision(&directory)?);
            let preview = edit.preview;
            let patch = Patch {
                version: 1,
                revision: expected,
                changes: edit
                    .fields
                    .into_iter()
                    .map(|(key, value)| {
                        let value = serde_json::from_str(&value).unwrap_or(Value::String(value));
                        (key, value)
                    })
                    .collect(),
            };
            let mut reply = apply(r, &directory, patch, !preview)?;
            reply["saved"] = (!preview).into();
            let identity = registry::instance(&directory)?;
            reply["applies_on_restart"] = r.running(&identity.uuid)?.into();
            Ok(reply)
        }
        _ => Err("invalid config arguments; use trames env config --help".into()),
    }
}
