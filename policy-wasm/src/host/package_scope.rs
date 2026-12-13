//! Select validation from a complete local Cargo dependency closure.
use super::{Result, checked};
use serde::Deserialize;
use std::{
    collections::{BTreeMap, BTreeSet},
    path::{Path, PathBuf},
    process::Command,
};

#[derive(Deserialize)]
struct Metadata {
    packages: Vec<Package>,
}

#[derive(Deserialize)]
struct Package {
    name: String,
    manifest_path: PathBuf,
    dependencies: Vec<Dependency>,
}

#[derive(Deserialize)]
struct Dependency {
    path: Option<PathBuf>,
}

pub(super) fn run(root: &Path, args: &[String]) -> Result<()> {
    let [package, base, head] = args else {
        return Err("usage: cargo-package-scope PACKAGE BASE HEAD".into());
    };
    let metadata: Metadata = serde_json::from_str(&checked(
        "cargo metadata",
        Command::new("cargo")
            .current_dir(root)
            .args(["metadata", "--locked", "--no-deps", "--format-version", "1"])
            .output()?,
    )?)?;
    let mut graph = BTreeMap::new();
    let mut starts = Vec::new();
    for entry in metadata.packages {
        let directory = entry
            .manifest_path
            .parent()
            .ok_or("missing manifest directory")?
            .to_owned();
        if entry.name == *package {
            starts.push(directory.clone());
        }
        graph.insert(
            directory,
            entry
                .dependencies
                .into_iter()
                .filter_map(|edge| edge.path)
                .collect::<Vec<_>>(),
        );
    }
    let [start] = starts.as_slice() else {
        return Err(format!("Expected one package: {package}").into());
    };
    let mut pending = vec![start.clone()];
    let mut reachable = BTreeSet::new();
    let mut unresolved = false;
    while let Some(directory) = pending.pop() {
        if reachable.insert(directory.clone()) {
            if let Some(edges) = graph.get(&directory) {
                pending.extend(edges.iter().cloned());
            } else {
                unresolved = true;
            }
        }
    }
    let changed = checked(
        "git diff",
        Command::new("git")
            .current_dir(root)
            .args([
                "diff",
                "--no-renames",
                "--no-ext-diff",
                "--no-textconv",
                "--name-only",
                "-z",
                base,
                head,
                "--",
            ])
            .output()?,
    )?;
    let affected = changed
        .split('\0')
        .filter(|path| !path.is_empty())
        .any(|path| {
            let path = root.join(path);
            unresolved
                || graph
                    .keys()
                    .filter(|directory| directory.starts_with(root) && path.starts_with(directory))
                    .max_by_key(|directory| directory.components().count())
                    .is_none_or(|directory| directory == root || reachable.contains(directory))
        });
    println!("{affected}");
    Ok(())
}
