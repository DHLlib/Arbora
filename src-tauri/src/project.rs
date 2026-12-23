use crate::{disk::*, scan::Scan};
use rusqlite::{params, Connection, OptionalExtension};
use serde_json::{json, Value as V};
use std::{
    collections::{HashMap, HashSet},
    fs,
    os::windows::io::{FromRawHandle, OwnedHandle},
    path::{Path, PathBuf},
};
pub struct Project {
    pub db: Connection,
    pub root: PathBuf,
    pub session: String,
    pub rid: String,
    pub project_id: String,
    _lock: OwnedHandle,
}
// A project can be opened from different portable copies, with different
// profile and temporary directories. Keep the reservation in Windows instead.
fn reserve_project(root: &Path) -> R<OwnedHandle> {
    use windows_sys::Win32::{
        Foundation::{GetLastError, ERROR_ALREADY_EXISTS},
        System::Threading::CreateMutexW,
    };
    let name: Vec<u16> = format!(r"Global\FileMind.Project.{}", key(root)?)
        .encode_utf16()
        .chain(Some(0))
        .collect();
    // We only need object existence, never thread-affine mutex ownership.
    let raw = unsafe { CreateMutexW(std::ptr::null(), 0, name.as_ptr()) };
    if raw.is_null() {
        return Err(std::io::Error::last_os_error().into());
    }
    let existing = unsafe { GetLastError() } == ERROR_ALREADY_EXISTS;
    let handle = unsafe { OwnedHandle::from_raw_handle(raw) };
    if existing {
        return err("INDEX_BUSY", "该项目已由另一窗口打开");
    }
    Ok(handle)
}
// Keep the original IDs, titles and file keys for recovery. An ignored warning
// still describes a missing path. Losing a companion hides its children only.
const COLUMNS: &str = "SELECT id,parent_id,name,kind,custom_title,container,version,state,collapsed,index_mode,scan,
    CASE WHEN EXISTS (SELECT 1 FROM issues WHERE node_id=n.id AND reason='missing')
         THEN 0 ELSE (SELECT count(*) FROM nodes c WHERE c.parent_id=n.id
              AND NOT EXISTS (SELECT 1 FROM issues WHERE node_id=c.id AND part='self' AND reason='missing'))
    END FROM nodes n";
const HIDDEN: &str = "WITH RECURSIVE hidden(id) AS (
    SELECT node_id FROM issues WHERE node_id IS NOT NULL AND part='self' AND reason='missing'
    UNION SELECT n.id FROM nodes n JOIN issues i ON i.node_id=n.parent_id
          WHERE i.part='container' AND i.reason='missing'
    UNION SELECT n.id FROM nodes n JOIN hidden h ON h.id=n.parent_id
)";
fn view(r: &rusqlite::Row, root: &Path) -> rusqlite::Result<V> {
    let n: String = r.get(2)?;
    let k: String = r.get(3)?;
    let label: Option<String> = r.get(4)?;
    let auto = if n == "." {
        name(root).unwrap_or_else(|_| root.display().to_string())
    } else {
        title(&n, &k)
    };
    let scan: String = r.get(10)?;
    Ok(
        json!({"nodeId":r.get::<_,String>(0)?,"parentId":r.get::<_,Option<String>>(1)?,"name":n,"kind":k,
 "title":label.as_ref().unwrap_or(&auto),"titleMode":if label.is_some(){"custom"}else{"auto"},
 "container":r.get::<_,Option<String>>(5)?,"version":r.get::<_,i64>(6)?,"state":r.get::<_,String>(7)?,
 "collapsed":r.get::<_,bool>(8)?,"indexMode":r.get::<_,String>(9)?,"scan":scan,
 "childCount":if scan=="complete"{Some(r.get::<_,i64>(11)?)}else{None}}),
    )
}
pub fn add(db: &Connection, uid: &str, parent: &str, p: &Path, mode: &str) -> R<()> {
    let n = name(p)?;
    safe(&n)?;
    let k = kind(p);
    let mode = if k == "directory" { mode } else { "full" };
    db.execute("INSERT INTO nodes(id,parent_id,name,name_key,kind,file_key,sort_key,scan,index_mode) VALUES(?1,?2,?3,?4,?5,?6,(SELECT coalesce(max(sort_key),0)+1024 FROM nodes WHERE parent_id=?2),?7,?8)",
 params![uid,parent,n,n.to_uppercase(),k,key(p)?,if mode=="entryOnly"{"excluded"}else if k=="directory"{"unscanned"}else{"complete"},mode])?;
    Ok(())
}
pub fn bump(db: &Connection, uid: &str) -> R<()> {
    db.execute("UPDATE nodes SET version=version+1 WHERE id=?", [uid])?;
    db.execute("UPDATE project SET revision=revision+1", [])?;
    Ok(())
}
pub fn validate(db: &Connection) -> R<()> {
    if db.query_row("PRAGMA application_id", [], |r| r.get::<_, i64>(0))? != 0x464D4E44
        || db.query_row("PRAGMA user_version", [], |r| r.get::<_, i64>(0))? != 1
    {
        return err("INDEX_INVALID", "不支持此索引，已保留原件");
    }
    Ok(())
}

fn migrate_issues(db: &Connection) -> R<()> {
    let has_ignored: bool = db.query_row(
        "SELECT EXISTS(SELECT 1 FROM pragma_table_info('issues') WHERE name='ignored')",
        [],
        |r| r.get(0),
    )?;
    if !has_ignored {
        let tx = db.unchecked_transaction()?;
        tx.execute_batch(
            "ALTER TABLE issues ADD COLUMN ignored INTEGER NOT NULL DEFAULT 0 CHECK (ignored IN (0,1));",
        )?;
        tx.commit()?;
    }
    Ok(())
}

// Run before exposing the first page, including for unopened lazy branches.
// Only remove leaf records. A user may have attached a real companion folder
// to an old node, in which case its subtree must remain recoverable.
fn remove_legacy_owner_files(db: &Connection) -> R<()> {
    let tx = db.unchecked_transaction()?;
    // Existing v1 databases build this tiny partial index only once.
    tx.execute_batch("CREATE INDEX IF NOT EXISTS owner_file_candidates ON nodes(name_key) WHERE name_key GLOB '~$*';")?;
    // Older deletion paths could leave entry warnings after their node was
    // removed. Project warnings are independent records and must survive.
    let orphaned = tx.execute(
        "DELETE FROM issues WHERE node_id IS NULL AND part IN ('self','container')",
        [],
    )?;
    let mut parents = HashSet::new();
    {
        let mut candidates = tx.prepare(
            "SELECT id,parent_id,name FROM nodes n
             WHERE name_key GLOB '~$*' AND kind!='directory' AND container IS NULL
             AND NOT EXISTS (SELECT 1 FROM nodes c WHERE c.parent_id=n.id)",
        )?;
        let mut rows = candidates.query([])?;
        let mut obsolete = Vec::new();
        while let Some(row) = rows.next()? {
            if office_owner_name(&row.get::<_, String>(2)?) {
                obsolete.push(row.get::<_, String>(0)?);
                parents.insert(row.get::<_, String>(1)?);
            }
        }
        for uid in obsolete {
            // The FK otherwise leaves an orphaned warning with NULL node_id.
            tx.prepare_cached("DELETE FROM issues WHERE node_id=?")?
                .execute([&uid])?;
            tx.prepare_cached("DELETE FROM nodes WHERE id=?")?
                .execute([uid])?;
        }
    }
    if !parents.is_empty() || orphaned > 0 {
        for parent in parents {
            tx.prepare_cached("UPDATE nodes SET version=version+1 WHERE id=?")?
                .execute([parent])?;
        }
        tx.execute("UPDATE project SET revision=revision+1", [])?;
    }
    tx.commit()?;
    Ok(())
}
impl Project {
    #[cfg(test)]
    pub fn open(dir: &Path, bind: bool) -> R<Self> {
        Ok(Self::open_with_scan(dir, bind)?.0)
    }
    pub fn open_with_scan(dir: &Path, bind: bool) -> R<(Self, Scan)> {
        Self::open_index(dir, bind, &dir.join(".filemind"))
    }
    pub(crate) fn open_index(dir: &Path, bind: bool, index: &Path) -> R<(Self, Scan)> {
        normal(dir)?;
        let root = fs::canonicalize(dir)?;
        // Production stores .filemind in the root. A benchmark operating on a
        // private database copy must never reserve the user's live session.
        let lock = reserve_project(index.parent().ok_or_else(invalid)?)?;
        if bind {
            if root.join(".filemind.json").try_exists()? {
                return err("INDEX_INVALID", "检测到旧索引，未修改文件");
            }
            fs::File::create_new(index)?;
        }
        normal(index)?;
        let db = Connection::open_with_flags(index, rusqlite::OpenFlags::SQLITE_OPEN_READ_WRITE)?;
        db.execute_batch(
            "PRAGMA trusted_schema=OFF; PRAGMA foreign_keys=ON; PRAGMA synchronous=FULL;",
        )?;
        if bind {
            // Larger pages reduce small random writes during bulk initialization.
            db.execute_batch("PRAGMA page_size=16384;")?;
            db.execute_batch(include_str!("../../contracts/v1/index.sql"))?;
            let t = db.unchecked_transaction()?;
            let rid = id();
            t.execute("INSERT INTO nodes(id,name,name_key,kind,sort_key,collapsed,file_key) VALUES(?1,'.','.','directory',0,0,?2)",params![rid,key(&root)?])?;
            t.execute("INSERT INTO project VALUES(1,?1,?2,0)", params![id(), rid])?;
            t.commit()?;
        }
        validate(&db)?;
        migrate_issues(&db)?;
        let (project_id, rid): (String, String) =
            db.query_row("SELECT project_id,root_id FROM project", [], |r| {
                Ok((r.get(0)?, r.get(1)?))
            })?;
        let this = Self {
            db,
            root,
            session: id(),
            rid,
            project_id,
            _lock: lock,
        };
        let root_key = key(&this.root)?;
        let old: Option<String> =
            this.db
                .query_row("SELECT file_key FROM nodes WHERE id=?", [&this.rid], |r| {
                    r.get(0)
                })?;
        if old.as_deref() != Some(root_key.as_str()) {
            let t = this.db.unchecked_transaction()?;
            t.execute("UPDATE nodes SET file_key=NULL,container_file_key=NULL", [])?;
            t.execute(
                "UPDATE nodes SET file_key=? WHERE id=?",
                params![root_key, this.rid],
            )?;
            t.commit()?;
        }
        if !bind {
            remove_legacy_owner_files(&this.db)?;
            // Open every map at its root and first row of children. Old indexes
            // can retain expanded descendants from an earlier session.
            let tx = this.db.unchecked_transaction()?;
            let changed = tx.execute(
                "UPDATE nodes SET collapsed=(id != ?1),version=version+1
                 WHERE collapsed != (id != ?1)",
                [&this.rid],
            )?;
            if changed > 0 {
                tx.execute("UPDATE project SET revision=revision+1", [])?;
            }
            tx.commit()?;
        }
        let mut scan = Scan::start(&this, &this.rid)?;
        // Never publish a stale root listing after offline changes. Descendants
        // remain queued for the background worker.
        scan.batch(&this, true, |_| Ok(()))?;
        Ok((this, scan))
    }
    pub fn rev(&self) -> R<i64> {
        Ok(self
            .db
            .query_row("SELECT revision FROM project", [], |r| r.get(0))?)
    }
    pub fn get(&self, uid: &str) -> R<V> {
        self.db
            .query_row(&format!("{COLUMNS} WHERE id=?"), [uid], |r| {
                view(r, &self.root)
            })
            .optional()?
            .ok_or_else(|| Fault("NOT_FOUND", "节点不存在，请刷新".into()))
    }
    pub fn chain(&self, uid: &str) -> R<Vec<String>> {
        let mut out = vec![];
        let mut seen = HashSet::new();
        let mut next = Some(uid.to_string());
        while let Some(current) = next {
            if !seen.insert(current.clone()) {
                return err("CYCLE", "索引包含循环关系");
            }
            next =
                self.db
                    .query_row("SELECT parent_id FROM nodes WHERE id=?", [&current], |r| {
                        r.get(0)
                    })?;
            out.push(current);
        }
        out.reverse();
        if out.first() != Some(&self.rid) {
            return err("INDEX_INVALID", "节点不属于当前根目录");
        }
        Ok(out)
    }
    pub fn path(&self, uid: &str) -> R<PathBuf> {
        let mut p = self.root.clone();
        for item in self.chain(uid)?.iter().skip(1) {
            let (n, k, c, f, cf): (
                String,
                String,
                Option<String>,
                Option<String>,
                Option<String>,
            ) = self.db.query_row(
                "SELECT name,kind,container,file_key,container_file_key FROM nodes WHERE id=?",
                [item],
                |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?, r.get(4)?)),
            )?;
            let (part, identity) = if item != uid && k != "directory" {
                (c.ok_or_else(invalid)?, cf)
            } else {
                (n, f)
            };
            safe(&part)?;
            p.push(part);
            if let Some(expected) = identity {
                if expected != key(&p)? {
                    return err("SOURCE_CHANGED", "文件身份已更改，请先刷新");
                }
            } else {
                normal(&p)?;
            }
        }
        if !fs::canonicalize(&p)?.starts_with(&self.root) {
            return err("OUTSIDE_ROOT", "路径超出项目");
        }
        Ok(p)
    }
    pub fn open_path(&self, uid: &str) -> R<PathBuf> {
        match self.path(uid) {
            Err(Fault("NOT_FOUND", _)) => {
                // A click can beat the OS event. Reconcile the nearest surviving
                // parent, even if a whole directory was moved out of the project.
                for parent in self.chain(uid)?.into_iter().rev().skip(1) {
                    match Scan::start(self, &parent) {
                        Ok(mut scan) => {
                            scan.batch(self, true, |_| Ok(()))?;
                            break;
                        }
                        Err(Fault("NOT_FOUND", _)) => continue,
                        Err(other) => return Err(other),
                    }
                }
                match self.path(uid) {
                    Err(Fault("NOT_FOUND", _)) => err("NOT_FOUND", "文件或目录已移走或删除，已重新核对所在目录"),
                    result => result,
                }
            }
            Err(Fault("SOURCE_CHANGED", _)) if self.get(uid)?["kind"] != "directory" => {
                // A double click can beat the watcher. Let the same reconciliation
                // rules decide whether this is a safe same-name file replacement.
                Scan::refresh(self, uid)?.batch(self, true, |_| Ok(()))?;
                self.path(uid)
            }
            result => result,
        }
    }
    pub fn write_content(&self, uid: &str, d: &V) -> R<V> {
        let node = self.get(uid)?;
        if d["expectedVersion"] != node["version"] {
            return err("STALE_VERSION", "该节点已更新，请刷新");
        }
        let path = self.path(uid)?;
        let mut value = save(&path, d)?;
        let t = self.db.unchecked_transaction()?;
        t.execute(
            "UPDATE nodes SET file_key=? WHERE id=?",
            params![key(&path)?, uid],
        )?;
        bump(&t, uid)?;
        t.commit()?;
        value["node"] = self.get(uid)?;
        value["revision"] = json!(self.rev()?);
        Ok(value)
    }
    pub fn container(&self, uid: &str) -> R<Option<PathBuf>> {
        let n = self.get(uid)?;
        let p = self.path(uid)?;
        if n["kind"] == "directory" {
            return Ok(Some(p));
        }
        if let Some(c) = n["container"].as_str() {
            safe(c)?;
            let q = p.with_file_name(c);
            normal(&q)?;
            let ck: Option<String> = self.db.query_row(
                "SELECT container_file_key FROM nodes WHERE id=?",
                [uid],
                |r| r.get(0),
            )?;
            if ck.is_some_and(|v| Some(v) != key(&q).ok()) {
                return err("SOURCE_CHANGED", "伴生目录已改变");
            }
            return Ok(Some(q));
        }
        Ok(None)
    }
    pub fn issues_page(&self, d: &V) -> R<V> {
        let limit = d["limit"].as_i64().filter(|n| (1..=500).contains(n)).ok_or_else(invalid)?;
        let rev = self.rev()?;
        let prefix = format!("{rev}-{limit}-issues:");
        let after = if d["cursor"].is_null() {
            ""
        } else {
            field(d, "cursor")?.strip_prefix(&prefix)
                .ok_or_else(|| Fault("CURSOR_STALE", "问题清单已更新，请重新加载".into()))?
        };
        let mut q = self.db.prepare_cached("SELECT i.id,i.node_id,i.part,i.reason,i.message,i.paths_json,
            CASE WHEN i.part='container' THEN n.container ELSE n.name END
            FROM issues i LEFT JOIN nodes n ON n.id=i.node_id
            WHERE i.id>?1 AND i.ignored=0 ORDER BY i.id LIMIT ?2")?;
        let mut rows = q.query(params![after, limit + 1])?;
        let mut items = Vec::new();
        while let Some(r) = rows.next()? {
            let mut paths = serde_json::from_str::<Vec<String>>(&r.get::<_,String>(5)?)
                .map_err(|_| Fault("INDEX_INVALID", "问题记录路径无效".into()))?;
            if paths.is_empty() {
                if let Some(name) = r.get::<_, Option<String>>(6)? {
                    paths.push(name);
                }
            }
            items.push(json!({"issueId":r.get::<_,String>(0)?,"nodeId":r.get::<_,Option<String>>(1)?,"part":r.get::<_,String>(2)?,"reason":r.get::<_,String>(3)?,"message":r.get::<_,String>(4)?,"paths":paths}));
        }
        let next = if items.len() > limit as usize {
            items.pop();
            Some(format!("{prefix}{}", field(items.last().unwrap(),"issueId")?))
        } else {
            None
        };
        Ok(json!({"revision":rev,"items":items,"nextCursor":next}))
    }
    pub fn ignore_issue(&self, issue_id: &str) -> R<V> {
        if issue_id.trim().is_empty() {
            return Err(invalid());
        }
        let t = self.db.unchecked_transaction()?;
        if t.execute("UPDATE issues SET ignored=1 WHERE id=?1", [issue_id])? == 0 {
            return err("NOT_FOUND", "问题记录不存在，请刷新");
        }
        t.execute("UPDATE project SET revision=revision+1", [])?;
        let revision: i64 =
            t.query_row("SELECT revision FROM project", [], |r| r.get(0))?;
        t.commit()?;
        Ok(json!({"revision":revision}))
    }
    // Resolve just this page's distinct ancestors from the index, including
    // collapsed branches. A file parent's children live in its companion folder.
    fn search_paths(&self, items: &mut [V]) -> R<()> {
        if items.is_empty() {
            return Ok(());
        }
        let parents: Vec<_> = items.iter().map(|item| &item["parentId"]).collect();
        let mut stmt = self.db.prepare_cached(
            "WITH RECURSIVE ancestors(id) AS (
                SELECT value FROM json_each(?1)
                UNION SELECT n.parent_id FROM ancestors a JOIN nodes n ON n.id=a.id
                      WHERE n.parent_id IS NOT NULL
             )
             SELECT n.id, n.parent_id, CASE WHEN n.kind='directory' THEN n.name ELSE n.container END
             FROM ancestors a JOIN nodes n ON n.id=a.id WHERE n.parent_id IS NOT NULL",
        )?;
        let folders = stmt
            .query_map([json!(parents).to_string()], |row| {
                Ok((row.get::<_, String>(0)?, (row.get::<_, String>(1)?, row.get::<_, String>(2)?)))
            })?
            .collect::<rusqlite::Result<HashMap<_, _>>>()?;
        for item in items {
            let mut parts = vec![field(item, "name")?];
            let mut current = field(item, "parentId")?;
            while current != self.rid {
                if parts.len() > folders.len() {
                    return err("INDEX_INVALID", "搜索结果的上级目录缺失或存在循环");
                }
                let (parent, folder) = folders.get(current)
                    .ok_or_else(|| Fault("INDEX_INVALID", "搜索结果的上级目录缺失".into()))?;
                parts.push(folder);
                current = parent;
            }
            if parts.len() == 1 {
                parts.push(".");
            }
            parts.reverse();
            item["relativePath"] = V::String(parts.join("\\"));
        }
        Ok(())
    }
    pub fn page(&self, d: &V, search: bool) -> R<V> {
        let limit = d["limit"]
            .as_i64()
            .filter(|i| (1..=500).contains(i))
            .ok_or_else(invalid)?;
        let target = field(d, if search { "query" } else { "nodeId" })?;
        let rev = self.rev()?;
        let prefix = format!("{rev}-{limit}-{}-{target}:", if search { "s" } else { "c" });
        let offset = if d["cursor"].is_null() {
            0usize
        } else {
            field(d, "cursor")?
                .strip_prefix(&prefix)
                .and_then(|s| s.parse().ok())
                .ok_or_else(|| Fault("CURSOR_STALE", "数据已更新，请重新加载".into()))?
        };
        let (prefix_sql, clause) = if search {
            (HIDDEN, "WHERE parent_id IS NOT NULL AND (instr(lower(name),lower(?1)) OR instr(lower(custom_title),lower(?1)))
                AND id NOT IN hidden ORDER BY lower(coalesce(custom_title,name)),id")
        } else {
            // A page needs just its ancestor chain, not a traversal of every
            // missing subtree. Filter before applying LIMIT and OFFSET.
            ("WITH RECURSIVE lineage(id) AS (SELECT ?1 UNION SELECT n.parent_id FROM nodes n
                JOIN lineage l ON l.id=n.id WHERE n.parent_id IS NOT NULL)",
             "WHERE parent_id=?1 AND NOT EXISTS (SELECT 1 FROM lineage l JOIN issues i ON i.node_id=l.id
                  WHERE i.reason='missing' AND i.part IN ('self','container'))
                AND NOT EXISTS (SELECT 1 FROM issues WHERE node_id=n.id AND part='self' AND reason='missing')
                ORDER BY sort_key,id")
        };
        let mut stmt = self
            .db
            .prepare(&format!("{prefix_sql} {COLUMNS} {clause} LIMIT ?2 OFFSET ?3"))?;
        let mut items = stmt
            .query_map(params![target, limit + 1, offset], |r| view(r, &self.root))?
            .collect::<rusqlite::Result<Vec<_>>>()?;
        let cursor = if items.len() > limit as usize {
            items.pop();
            Some(format!("{prefix}{}", offset + items.len()))
        } else {
            None
        };
        if search {
            self.search_paths(&mut items)?;
        }
        let mut page = json!({"items":items,"revision":rev,"nextCursor":cursor});
        if search {
            page["partial"] = json!(self.db.query_row(
                &format!("{HIDDEN} SELECT EXISTS(SELECT 1 FROM nodes WHERE scan!='complete' AND id NOT IN hidden)"),
                [],
                |r| r.get::<_, bool>(0)
            )?)
        }
        Ok(page)
    }
}
