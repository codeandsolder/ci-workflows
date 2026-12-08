//! Verified producer/consumer archive and timing transport.
use super::{
    Policy, Result, checked,
    runner_io::{hash_file, path_text, read_json, setting_path, write_json},
};
use crate::impact_types::Suite;
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::{
    collections::{BTreeMap, BTreeSet},
    env, fs,
    os::unix::fs::PermissionsExt,
    path::{Path, PathBuf},
    process::Command,
};

#[derive(Clone, Copy, Debug, Deserialize, Serialize, PartialEq, Eq)]
#[serde(rename_all = "lowercase")]
pub enum Phase {
    Full,
    Archive,
    Shard,
    Merge,
}

#[derive(Clone, Deserialize, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Manifest {
    version: u32,
    pub group: String,
    pub count: u32,
    pub collector: String,
    collector_sha256: String,
    pub assets: Vec<String>,
    assets_sha256: Option<String>,
    pub suites: Vec<Suite>,
    timings: BTreeMap<String, String>,
}

#[derive(Deserialize, Serialize)]
pub struct Context {
    pub phase: Phase,
    pub group: String,
    pub count: u32,
    pub index: u32,
    pub assets: Vec<String>,
    pub manifest: Option<Manifest>,
}

fn count(value: u32) -> Result<u32> {
    if !(2..=256).contains(&value) {
        return Err("test-shard-count must be an integer from 2 through 256".into());
    }
    Ok(value)
}
impl Context {
    pub fn from_env(policy: &Policy, revision: &str) -> Result<Self> {
        let phase = match env::var("TEST_PHASE").as_deref().unwrap_or("full") {
            "full" | "" => Phase::Full,
            "archive" => Phase::Archive,
            "shard" => Phase::Shard,
            "merge" => Phase::Merge,
            _ => return Err("Unknown test phase".into()),
        };
        let mut ctx = Self {
            phase,
            group: String::new(),
            count: 0,
            index: 0,
            assets: Vec::new(),
            manifest: None,
        };
        if phase == Phase::Full {
            return Ok(ctx);
        }
        ctx.group = env::var("TEST_ARTIFACT_GROUP")?;
        if !crate::suite_types::valid_name(&ctx.group) {
            return Err(
                "Sharded execution requires a unique filesystem-safe test-artifact-group".into(),
            );
        }
        if phase == Phase::Archive {
            ctx.count = count(env::var("TEST_SHARD_COUNT")?.parse()?)?;
            let assets: Value = serde_json::from_str(
                &env::var("TEST_ARCHIVE_ASSETS").unwrap_or_else(|_| "[]".into()),
            )?;
            ctx.assets = policy.execute("impact-assets", &assets)?;
            return Ok(ctx);
        }
        let manifest: Manifest = read_json(&ctx.archive_root()?.join("manifest.json"))?;
        if manifest.version != 2 || manifest.group != ctx.group || manifest.collector != revision {
            return Err("Archive artifact belongs to a different provider or group".into());
        }
        ctx.count = count(manifest.count)?;
        ctx.assets = policy.execute("impact-assets", &serde_json::to_value(&manifest.assets)?)?;
        if phase == Phase::Shard {
            ctx.index = env::var("TEST_SHARD_INDEX")?.parse()?;
            if !(1..=ctx.count).contains(&ctx.index) {
                return Err("Shard index outside archive matrix".into());
            }
        }
        let names: BTreeSet<_> = manifest.suites.iter().map(|s| s.name.as_str()).collect();
        if names.len() != manifest.suites.len()
            || names.is_empty()
            || names
                .iter()
                .any(|name| !crate::suite_types::valid_name(name))
            || names != manifest.timings.keys().map(String::as_str).collect()
        {
            return Err("Invalid archive timing inventory".into());
        }
        ctx.manifest = Some(manifest);
        Ok(ctx)
    }
    pub fn archive_root(&self) -> Result<PathBuf> {
        Ok(setting_path("RUNNER_TEMP")?.join(format!("rust-test-archive-{}", self.group)))
    }
    pub fn shard_root(&self) -> Result<PathBuf> {
        Ok(setting_path("RUNNER_TEMP")?
            .join(format!("rust-test-shard-{}-{}", self.group, self.index)))
    }
    pub fn shards(&self) -> Result<Vec<PathBuf>> {
        let root = setting_path("RUNNER_TEMP")?.join(format!("rust-test-shards-{}", self.group));
        let expected: Vec<_> = (1..=self.count)
            .map(|i| format!("rust-test-shard-{}-{i}", self.group))
            .collect();
        let actual: BTreeSet<_> = fs::read_dir(&root)?
            .map(|e| {
                Ok(e?
                    .file_name()
                    .into_string()
                    .map_err(|_| "Non-UTF8 shard name")?)
            })
            .collect::<Result<_>>()?;
        if actual != expected.iter().cloned().collect() {
            return Err("Incomplete or unexpected shard artifacts".into());
        }
        Ok(expected.into_iter().map(|name| root.join(name)).collect())
    }
    pub fn install_archived(&self) -> Result<PathBuf> {
        let root = self.archive_root()?;
        let manifest = self.manifest.as_ref().ok_or("Missing archive manifest")?;
        let path = root.join("cargo-affected");
        if hash_file(&path)? != manifest.collector_sha256 {
            return Err("Archived collector digest mismatch".into());
        }
        if !self.assets.is_empty()
            && Some(hash_file(&root.join("assets.tar"))?) != manifest.assets_sha256
        {
            return Err("Archived runtime assets digest mismatch".into());
        }
        for (name, digest) in &manifest.timings {
            if hash_file(&root.join(name).join("timings.json"))? != *digest {
                return Err(format!("Archived test timings digest mismatch: {name}").into());
            }
        }
        fs::set_permissions(path, fs::Permissions::from_mode(0o755))?;
        Ok(root)
    }
    pub fn publish(&self, suites: &[Suite], revision: &str, collector: &Path) -> Result<()> {
        let root = self.archive_root()?;
        let destination = root.join("cargo-affected");
        fs::copy(collector, &destination)?;
        let target = setting_path("CARGO_TARGET_DIR")?.canonicalize()?;
        for asset in &self.assets {
            let path = target.join(asset).canonicalize()?;
            if path == target || !path.starts_with(&target) {
                return Err(format!("Test asset escapes target directory: {asset}").into());
            }
        }
        let assets_sha256 = if self.assets.is_empty() {
            None
        } else {
            let path = root.join("assets.tar");
            let mut tar = Command::new("tar");
            tar.arg("-cf")
                .arg(&path)
                .arg("-C")
                .arg(&target)
                .arg("--")
                .args(&self.assets);
            checked("tar", tar.output()?)?;
            Some(hash_file(&path)?)
        };
        let timings = suites
            .iter()
            .map(|suite| {
                Ok((
                    suite.name.clone(),
                    hash_file(&root.join(&suite.name).join("timings.json"))?,
                ))
            })
            .collect::<Result<_>>()?;
        let manifest = Manifest {
            version: 2,
            group: self.group.clone(),
            count: self.count,
            collector: revision.into(),
            collector_sha256: hash_file(&destination)?,
            assets: self.assets.clone(),
            assets_sha256,
            suites: suites.to_vec(),
            timings,
        };
        write_json(&root.join("manifest.json"), &manifest)
    }
    pub fn restore_assets(&self) -> Result<()> {
        if self.assets.is_empty() {
            return Ok(());
        }
        let target = setting_path("CARGO_TARGET_DIR")?.canonicalize()?;
        for asset in &self.assets {
            if fs::symlink_metadata(target.join(asset)).is_ok() {
                return Err(format!("Test asset already exists: {asset}").into());
            }
        }
        let path = self.archive_root()?.join("assets.tar");
        checked(
            "tar",
            Command::new("tar")
                .args(["-xf", path_text(&path)?, "-C", path_text(&target)?])
                .output()?,
        )?;
        Ok(())
    }
}
