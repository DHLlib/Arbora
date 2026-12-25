use crate::disk::{display_path, err, id, invalid, normal, path_error, Fault, R};
use crate::project::validate;
use chrono::Utc;
use rusqlite::{params, Connection, OpenFlags, OptionalExtension};
use serde_json::{json, Value};
use std::{
    fs::{self, File},
    path::{Path, PathBuf},
};
#[cfg(windows)]
use std::os::windows::fs::OpenOptionsExt;
#[cfg(windows)]
use windows_sys::Win32::Storage::FileSystem::{FILE_SHARE_READ, FILE_SHARE_WRITE};

pub fn remember(file: &Path, root: &Path, project_id: &str) -> R<()> {
    fs::create_dir_all(file.parent().ok_or_else(invalid)?)?;
    let mut db = Connection::open(file)?;
    let tx = db.transaction_with_behavior(rusqlite::TransactionBehavior::Immediate)?;
    tx.execute_batch(
        "CREATE TABLE IF NOT EXISTS recent (
            seq INTEGER PRIMARY KEY, recent_id TEXT UNIQUE NOT NULL, path TEXT UNIQUE NOT NULL,
            project_id TEXT NOT NULL, opened TEXT NOT NULL
        )",
    )?;
    let path = root.to_str().ok_or_else(invalid)?;
    let recent_id = tx
        .query_row(
            "SELECT recent_id FROM recent WHERE path=?1 AND project_id=?2",
            params![path, project_id],
            |row| row.get::<_, String>(0),
        )
        .optional()?
        .unwrap_or_else(id);
    tx.execute("DELETE FROM recent WHERE path=?", [path])?;
    tx.execute(
        "INSERT INTO recent(recent_id,path,project_id,opened) VALUES(?,?,?,?)",
        params![recent_id, path, project_id, Utc::now().to_rfc3339()],
    )?;
    tx.execute(
        "DELETE FROM recent WHERE seq IN (SELECT seq FROM recent ORDER BY seq DESC LIMIT -1 OFFSET 12)",
        [],
    )?;
    tx.commit()?;
    Ok(())
}

pub fn list(file: &Path) -> R<Value> {
    if !file.try_exists()? {
        return Ok(json!({"projects":[]}));
    }
    let db = Connection::open_with_flags(file, OpenFlags::SQLITE_OPEN_READ_ONLY)?;
    let mut statement = db.prepare("SELECT recent_id,path,opened FROM recent ORDER BY seq DESC")?;
    let rows = statement.query_map([], |row| {
        let display = display_path(&row.get::<_, String>(1)?);
        let name = Path::new(&display)
            .file_name()
            .and_then(|n| n.to_str())
            .unwrap_or(&display);
        Ok(
            json!({"recentId":row.get::<_,String>(0)?, "name":name, "displayRoot":display,
                  "lastOpenedAt":row.get::<_,String>(2)?}),
        )
    })?;
    Ok(json!({"projects":rows.collect::<rusqlite::Result<Vec<_>>>()?}))
}

pub(crate) struct IndexPin {
    file: File,
    project_id: String,
}

impl IndexPin {
    pub(crate) fn verify(&self, path: &Path, db: &Connection) -> R<()> {
        // A Unix file descriptor keeps the inode alive, not its directory entry.
        let actual: String = db.query_row("SELECT project_id FROM project", [], |row| row.get(0))?;
        if actual != self.project_id || crate::disk::key(path)? != crate::disk::opened_key(&self.file)? {
            return err("SOURCE_CHANGED", "目录中的索引已更换，请重新选择根目录");
        }
        Ok(())
    }
}

pub(crate) fn resolve(file: &Path, recent_id: &str) -> R<(PathBuf, IndexPin)> {
    let missing = || Fault("NOT_FOUND", "找不到该最近项目，请重新选择根目录".into());
    if !file.try_exists()? {
        return Err(missing());
    }
    let db = Connection::open_with_flags(file, OpenFlags::SQLITE_OPEN_READ_ONLY)?;
    let (path, expected): (String, String) = db
        .query_row(
            "SELECT path,project_id FROM recent WHERE recent_id=?",
            [recent_id],
            |row| Ok((row.get(0)?, row.get(1)?)),
        )
        .optional()?
        .ok_or_else(missing)?;
    let root = PathBuf::from(path);
    normal(&root).map_err(path_error("读取根目录", &root))?;
    let index = root.join(".filemind");
    normal(&index).map_err(path_error("检查项目索引", &index))?;
    #[cfg(windows)]
    let pin = File::options()
        .read(true)
        .share_mode(FILE_SHARE_READ | FILE_SHARE_WRITE)
        .open(&index).map_err(path_error("读取项目索引", &index))?;
    #[cfg(unix)]
    let pin = crate::platform::open_read(&index).map_err(path_error("读取项目索引", &index))?;
    let pin = IndexPin { file: pin, project_id: expected };
    let db = crate::disk::open_index_file(&index, OpenFlags::SQLITE_OPEN_READ_ONLY)
        .map_err(path_error("读取项目索引", &index))?;
    validate(&db)?;
    pin.verify(&index, &db)?;
    Ok((root, pin))
}
