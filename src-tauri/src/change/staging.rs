use super::*;
use std::os::windows::fs::OpenOptionsExt;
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
        let root = tempfile::Builder::new()
            .prefix(".filemind-stage-")
            .tempdir_in(project)?
            .keep();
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
        // Exclude replacement and other writers through the final identity
        // check, including cancellation and partial writes.
        let mut out = fs::File::options()
            .create_new(true)
            .write(true)
            .share_mode(FILE_SHARE_READ)
            .open(path)?;
        let result = write(&mut out);
        self.track(path)?;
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
