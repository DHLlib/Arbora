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
            let expected = format!("{}-{}-{:?}", opened_key(&out)?, meta.len(), meta.modified()?);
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
        self.entries.clear();
    }
}

impl Drop for Staging {
    fn drop(&mut self) {
        if key(&self.root).as_ref().ok() != Some(&self.identity) {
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
