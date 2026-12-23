use rusqlite::ffi;
use std::{ffi::CString, fs, io, path::Path};

pub const DATA_DIR: &str = "./.filemind-data";

/// Call once at startup, before any threads use SQLite. Large transactions
/// can spill to a temporary file even when the project itself is writable.
pub fn configure_sqlite(executable: &Path) -> io::Result<()> {
    let dir = executable
        .parent()
        .ok_or_else(|| io::Error::other("无法确定程序目录"))?
        .join(DATA_DIR)
        .join("sqlite-tmp");
    fs::create_dir_all(&dir)?;
    // Fail early if an existing directory is read-only.
    tempfile::tempfile_in(&dir)?;
    let path = CString::new(
        dir.to_str()
            .ok_or_else(|| io::Error::other("程序目录无法转换为 UTF-8"))?,
    )?;
    // SQLite copies the UTF-8 path. Only this process's SQLite temp files
    // are redirected. The database and rollback journal stay together.
    let result = unsafe {
        ffi::sqlite3_win32_set_directory8(ffi::SQLITE_WIN32_TEMP_DIRECTORY_TYPE as _, path.as_ptr())
    };
    if result != ffi::SQLITE_OK {
        return Err(io::Error::other(ffi::Error::new(result)));
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn spill_without_system_temp() {
        // The SQLite setting is process-wide. Isolate it from other tests
        // and deliberately avoid the build script's writable TEMP path.
        const CHILD: &str = "FILEMIND_SQLITE_TEST_DIR";
        let Some(base) = std::env::var_os(CHILD) else {
            let scratch = tempfile::tempdir().unwrap();
            let missing = scratch.path().join("missing");
            let status = std::process::Command::new(std::env::current_exe().unwrap())
                .args(["--exact", "portable::tests::spill_without_system_temp"])
                .env(CHILD, scratch.path())
                .env("TEMP", &missing)
                .env("TMP", &missing)
                .status()
                .unwrap();
            assert!(status.success());
            assert!(scratch
                .path()
                .join("便携 版/.filemind-data/sqlite-tmp")
                .is_dir());
            assert!(!missing.exists());
            return;
        };
        let exe = Path::new(&base).join("便携 版/FileMind.exe");
        configure_sqlite(&exe).unwrap();
        let db = rusqlite::Connection::open_in_memory().unwrap();
        db.execute_batch(
            "PRAGMA temp_store=FILE;
             PRAGMA temp.cache_size=4;
             CREATE TEMP TABLE spill(data BLOB);
             INSERT INTO spill VALUES(zeroblob(1048576));",
        )
        .unwrap();
        let bytes: i64 = db
            .query_row("SELECT length(data) FROM spill", [], |r| r.get(0))
            .unwrap();
        assert_eq!(bytes, 1048576);
    }
}
