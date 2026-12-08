//! Shared read-only Git object/index transport. Porcelain mutations and
//! authenticated remote operations remain with Git itself.
use super::Result;
use gix::index::{
    State,
    entry::{Flags, Mode},
};
use std::{collections::BTreeMap, path::Path};

pub struct Checkout {
    repo: gix::Repository,
}
impl Checkout {
    pub fn open(root: &Path) -> Result<Self> {
        let repo = gix::open(root)?;
        if repo
            .workdir()
            .ok_or("Expected a Git working tree")?
            .canonicalize()?
            != root
        {
            return Err("Git working tree does not match the selected checkout".into());
        }
        Ok(Self { repo })
    }
    fn blob(&self, id: gix::ObjectId) -> Result<String> {
        let mut blob = self.repo.find_blob(id)?;
        Ok(String::from_utf8(std::mem::take(&mut blob.data))?)
    }
    pub fn blobs(
        &self,
        revision: &str,
        select: impl Fn(&str) -> bool,
    ) -> Result<BTreeMap<String, String>> {
        let commit = self
            .repo
            .rev_parse_single(revision)?
            .object()?
            .peel_to_commit()?;
        let index = self.repo.index_from_tree(commit.tree_id()?.as_ref())?;
        let mut files = BTreeMap::new();
        for entry in index.entries() {
            let path = std::str::from_utf8(entry.path(&index))?;
            if !select(path) {
                continue;
            }
            if !matches!(entry.mode, Mode::FILE | Mode::FILE_EXECUTABLE) {
                return Err(
                    format!("Baseline input must be a regular tracked blob: {path}").into(),
                );
            }
            files.insert(path.to_owned(), self.blob(entry.id)?);
        }
        Ok(files)
    }
    // A skip-worktree entry absent from the sparse working tree is still
    // part of the candidate. Keep its exact index blob, including when
    // Git represents an entire excluded directory by a single tree entry.
    fn entries(
        &self,
        index: &State,
        prefix: &str,
        omitted: bool,
        select: &impl Fn(&str) -> bool,
        files: &mut BTreeMap<String, Option<String>>,
    ) -> Result<()> {
        for entry in index.entries() {
            let name = std::str::from_utf8(entry.path(index))?;
            let path = format!("{prefix}{name}");
            let omitted = omitted || entry.flags.contains(Flags::SKIP_WORKTREE);
            if entry.mode == Mode::DIR {
                let subtree = self.repo.index_from_tree(entry.id.as_ref())?;
                self.entries(
                    &subtree,
                    &format!("{}/", path.trim_end_matches('/')),
                    true,
                    select,
                    files,
                )?;
                continue;
            }
            if !select(&path) {
                continue;
            }
            if entry.stage_raw() != 0 || !matches!(entry.mode, Mode::FILE | Mode::FILE_EXECUTABLE) {
                return Err(format!("Input is not a resolved regular tracked file: {path}").into());
            }
            let content = if omitted {
                Some(self.blob(entry.id)?)
            } else {
                None
            };
            files.insert(path, content);
        }
        Ok(())
    }
    pub fn tracked(
        &self,
        select: impl Fn(&str) -> bool,
    ) -> Result<BTreeMap<String, Option<String>>> {
        let index = self.repo.index()?;
        let mut files = BTreeMap::new();
        self.entries(&index, "", false, &select, &mut files)?;
        Ok(files)
    }
}
