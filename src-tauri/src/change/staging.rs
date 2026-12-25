use super::*;
#[cfg(windows)]
use std::os::windows::fs::OpenOptionsExt;
#[cfg(windows)]
use windows_sys::Win32::Storage::FileSystem::FILE_SHARE_READ;

// TempDir's recursive drop could erase unrelated files placed in the staging
// area. Track only what we created and never traverse a directory on cleanup.
pub(super) struct Staging {
    root: PathBuf,
    identity: String,
    entries: Vec<(PathBuf, String, bool)>,
    published: bool,
}

impl Staging {
    pub(super) fn new(project: &Path) -> R<Self> {
        let mut builder = tempfile::Builder::new();
        builder.prefix(".filemind-stage-").rand_bytes(6);
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            builder.permissions(fs::Permissions::from_mode(0o700));
        }
        let root = builder.tempdir_in(project)?.keep();
        let identity = key(&root)?;
        Ok(Self {
            root,
            identity,
            entries: Vec::new(),
            published: false,
        })
    }

    pub(super) fn path(&self) -> &Path {
        &self.root
    }

    pub(super) fn write_file(
        &mut self,
        path: &Path,
        write: impl FnOnce(&mut fs::File) -> R<()>,
    ) -> R<()> {
        let mut options = fs::File::options();
        #[cfg(windows)]
        options.share_mode(FILE_SHARE_READ);
        let mut out = options.create_new(true).write(true).open(path)?;
        let result = write(&mut out);
        #[cfg(windows)]
        self.track(path)?;
        #[cfg(unix)]
        {
            // Derive the cleanup stamp from our own handle. Unix allows a
            // different file to take the same path even while this is open.
            let meta = out.metadata()?;
            let expected = format!(
                "{}-{}-{:?}",
                opened_key(&out)?,
                meta.len(),
                meta.modified()?
            );
            if stamp(path)? != expected {
                return err("SOURCE_CHANGED", "暂存文件已被替换，保留现场");
            }
            self.entries.push((path.to_owned(), expected, false));
        }
        result
    }

    pub(super) fn track(&mut self, path: &Path) -> R<()> {
        let directory = normal(path)?.is_dir();
        let expected = if directory { key(path)? } else { stamp(path)? };
        self.entries.push((path.to_owned(), expected, directory));
        Ok(())
    }

    pub(super) fn published(&mut self) {
        // Even an identical-looking item appearing here later is not ours.
        self.published = true;
    }

    // Check the staged objects again at their published locations before
    // binding descriptions or associations. Open handles verify the two
    // top-level identities because a Windows rename may change their keys.
    pub(super) fn verify_copy(&self, published: Option<&Plan>) -> R<()> {
        let main = self.root.join("item");
        let companion = self.root.join("companion");
        if key(&self.root)? != self.identity {
            return err("SOURCE_CHANGED", "暂存目录已被替换");
        }
        let mut children = 0;
        let mut roots = 0;
        for (staged, expected, directory) in &self.entries {
            let path = if let Some(plan) = published {
                if staged == &main || staged == &companion {
                    continue;
                }
                if let Ok(tail) = staged.strip_prefix(&main) {
                    plan.to.join(tail)
                } else {
                    let (_, dest) = plan.paired.as_ref().ok_or_else(invalid)?;
                    dest.join(staged.strip_prefix(&companion).map_err(|_| invalid())?)
                }
            } else {
                staged.clone()
            };
            let current = if *directory {
                key(&path)?
            } else {
                stamp(&path)?
            };
            if current != *expected {
                return err("SOURCE_CHANGED", "复制内容已变化，请核对目录");
            }
            if published.is_none() {
                roots += usize::from(staged.parent() == Some(self.root.as_path()));
                if *directory {
                    for item in fs::read_dir(&path)? {
                        item?;
                        children += 1;
                    }
                }
            }
        }
        if published.is_none() && children + roots != self.entries.len() {
            return err("SOURCE_CHANGED", "暂存目录出现额外内容，已停止复制");
        }
        Ok(())
    }
}

impl Drop for Staging {
    fn drop(&mut self) {
        if key(&self.root).as_ref().ok() != Some(&self.identity) {
            return;
        }
        if self.published {
            let _ = fs::remove_dir(&self.root);
            return;
        }
        for (path, expected, directory) in self.entries.iter().rev() {
            if fs::canonicalize(path).as_ref().ok() != Some(path) {
                continue;
            }
            if *directory {
                if key(path).as_ref().ok() == Some(expected) {
                    let _ = fs::remove_dir(path);
                }
            } else if stamp(path).as_ref().ok() == Some(expected) {
                let _ = fs::remove_file(path);
            }
        }
        let _ = fs::remove_dir(&self.root);
    }
}
