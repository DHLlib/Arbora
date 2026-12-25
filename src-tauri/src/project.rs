use crate::{disk::*, scan::Scan};
use rusqlite::{params, Connection, OptionalExtension};
use serde_json::{json, Value as V};
use std::{
    cell::RefCell,
    collections::{HashMap, HashSet},
    fs,
    path::{Path, PathBuf},
};
pub struct Project {
    pub db: Connection,
    pub root: PathBuf,
    pub session: String,
    pub rid: String,
    pub project_id: String,
    // Owned by this open project only. The service already serializes access.
    expanded: RefCell<HashSet<String>>,
    _lock: crate::platform::ProjectLock,
}
// Classify missing entries on read so existing indexes need no rewrites.
const ACTIVE_ISSUE: &str = "i.ignored=0 AND i.reason<>'missing'";

// Keep the original IDs and metadata. Losing a companion hides its children only.
const COLUMNS: &str = "SELECT id,parent_id,name,kind,custom_title,container,version,state,index_mode,scan,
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
pub fn add(db: &Connection, uid: &str, parent: &str, p: &Path, mode: &str) -> R<()> {
    let n = name(p)?;
    safe(&n)?;
    let k = kind(p);
    let mode = if k == "directory" { mode } else { "full" };
    db.execute("INSERT INTO nodes(id,parent_id,name,name_key,kind,file_key,sort_key,scan,index_mode) VALUES(?1,?2,?3,?4,?5,?6,(SELECT coalesce(max(sort_key),0)+1024 FROM nodes WHERE parent_id=?2),?7,?8)",
 params![uid,parent,n,name_key(&n),k,key(p)?,if mode=="entryOnly"{"excluded"}else if k=="directory"{"unscanned"}else{"complete"},mode])?;
    Ok(())
}
pub fn bump(db: &Connection, uid: &str) -> R<()> {
    db.execute("UPDATE nodes SET version=version+1 WHERE id=?", [uid])?;
    db.execute("UPDATE project SET revision=revision+1", [])?;
    Ok(())
}
// A v1 request may echo the existing title. Never accept a new alias, or
// silently apply a different one from an old edit session.
pub(crate) fn validate_legacy_title(node: &V, d: &V) -> R<()> {
    match field(d, "titleMode")? {
        "auto" => Ok(()),
        "custom" => {
            let title = field(d, "title")?;
            if node["titleMode"] == "custom" && node["title"] == title {
                Ok(())
            } else {
                err("FORBIDDEN", "只支持真实文件名，不能新增或修改旧标题")
            }
        }
        _ => Err(invalid()),
    }
}
mod descriptions;
pub fn validate(db: &Connection) -> R<()> {
    let version = descriptions::format_version(db)?;
    if db.query_row("PRAGMA application_id", [], |r| r.get::<_, i64>(0))? != 0x464D4E44
        || !matches!(version, 1 | 2)
        || (version == 2 && db.prepare(
            "SELECT node_id,description,directory_key FROM directory_descriptions LIMIT 0"
        ).is_err())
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
        Self::open_pinned(dir, bind, index, None)
    }
    pub(crate) fn open_pinned(dir: &Path, bind: bool, index: &Path,
        pin: Option<&crate::recent_projects::IndexPin>) -> R<(Self, Scan)> {
        normal(dir).map_err(path_error("读取根目录", dir))?;
        let root = fs::canonicalize(dir).map_err(path_error("解析根目录", dir))?;
        if root.to_str().is_none() {
            return err("INVALID_ARGUMENT", "暂不支持非 UTF-8 的项目路径");
        }
        // Production stores .filemind in the root. A benchmark operating on a
        // private database copy must never reserve the user's live session.
        let parent = index.parent().ok_or_else(invalid)?;
        let lock = crate::platform::reserve_project(parent)
            .map_err(path_error("锁定项目目录", parent))?;
        if bind {
            let legacy = root.join(".filemind.json");
            if legacy.try_exists().map_err(path_error("检查旧索引", &legacy))? {
                return err("INDEX_INVALID", "检测到旧索引，未修改文件");
            }
            fs::File::create_new(index).map_err(path_error("创建项目索引", index))?;
        }
        let db = open_index_file(index, rusqlite::OpenFlags::SQLITE_OPEN_READ_WRITE)
            .map_err(path_error("打开项目索引", index))?;
        if let Some(pin) = pin {
            pin.verify(index, &db)?;
        }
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
            expanded: RefCell::new(HashSet::from([rid.clone()])),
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
            if old.as_deref().is_none_or(|k| k.starts_with("unix:") != cfg!(unix)) {
                crate::directory::rekey_names(&t)?;
            }
            // A copied project cannot prove that an interrupted operation's
            // original was restored simply because the name matches.
            t.execute(
                "UPDATE nodes SET file_key=NULL,container_file_key=NULL WHERE id NOT IN (
                 SELECT json_extract(steps_json,'$.nodeId') FROM operations
                 WHERE phase IN ('prepared','diskApplied','needsRepair')
                 AND json_type(steps_json,'$.nodeId')='text')",
                [],
            )?;
            t.execute(
                "UPDATE nodes SET file_key=? WHERE id=?",
                params![root_key, this.rid],
            )?;
            t.commit()?;
        }
        if !bind {
            // Performance tests can open a private copy of the index against
            // a real directory. Only the live project may restore staged items.
            if index == dir.join(".filemind") {
                this.recover_pending()?;
                // A failed maintenance batch can be retried on the next open.
                // It must not block access to the map or pending repairs.
                if let Err(error) = this.prune_finished_operations() {
                    eprintln!("清理已结束操作失败，将在下次打开时重试 ({})", error.0);
                }
            }
            remove_legacy_owner_files(&this.db)?;
        }
        let mut scan = Scan::start(&this, &this.rid)
            .map_err(path_error("读取根目录", &this.root))?;
        // Never publish a stale root listing after offline changes. Descendants
        // remain queued for the background worker.
        scan.batch(&this, true, |_| Ok(())).map_err(path_error("扫描根目录", &this.root))?;
        Ok((this, scan))
    }
    pub fn rev(&self) -> R<i64> {
        Ok(self
            .db
            .query_row("SELECT revision FROM project", [], |r| r.get(0))?)
    }
    fn view(&self, r: &rusqlite::Row) -> rusqlite::Result<V> {
        let uid: String = r.get(0)?;
        // The root's "." belongs only to the relative on-disk map.
        let filename: String = if uid == self.rid {
            name(&self.root).unwrap_or_else(|_| self.root.display().to_string())
        } else {
            r.get(2)?
        };
        let legacy: Option<String> = r.get(4)?;
        let scan: String = r.get(9)?;
        Ok(json!({
            "nodeId":uid, "parentId":r.get::<_,Option<String>>(1)?,
            "name":filename, "kind":r.get::<_,String>(3)?,
            "title":legacy.as_ref().unwrap_or(&filename),
            "titleMode":if legacy.is_some(){"custom"}else{"auto"},
            "container":r.get::<_,Option<String>>(5)?, "version":r.get::<_,i64>(6)?,
            "state":r.get::<_,String>(7)?, "collapsed":!self.expanded.borrow().contains(&uid),
            "indexMode":r.get::<_,String>(8)?, "scan":scan,
            "childCount":if scan=="complete"{Some(r.get::<_,i64>(10)?)}else{None}
        }))
    }
    pub(crate) fn set_expanded(&self, uid: &str, expanded: bool) {
        if expanded {
            self.expanded.borrow_mut().insert(uid.to_owned());
        } else {
            self.expanded.borrow_mut().remove(uid);
        }
    }
    pub(crate) fn collapse(&self, node: &V, collapsed: bool) -> R<()> {
        let uid = field(node, "nodeId")?;
        // Reconcile one level on expansion even if notifications haven't
        // arrived yet. Only the scan may advance the map revision.
        if !collapsed && node["state"] == "ok" && node["indexMode"] != "entryOnly"
            && (node["kind"] == "directory" || node["container"].is_string())
        {
            Scan::start(self, uid)?.batch(self, true, |_| Ok(()))?;
        }
        self.set_expanded(uid, !collapsed);
        Ok(())
    }
    pub(crate) fn legacy_title(&self, node: &V, d: &V) -> R<()> {
        validate_legacy_title(node, d)?;
        if d["titleMode"] == "auto" && node["titleMode"] == "custom" {
            let uid = field(node, "nodeId")?;
            let t = self.db.unchecked_transaction()?;
            t.execute("UPDATE nodes SET custom_title=NULL WHERE id=?", [uid])?;
            bump(&t, uid)?;
            t.commit()?;
        }
        Ok(())
    }
    pub fn get(&self, uid: &str) -> R<V> {
        self.db
            .query_row(&format!("{COLUMNS} WHERE id=?"), [uid], |r| {
                self.view(r)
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
        let saved = save(&path, d)?;
        let mut value = saved.value;
        (|| {
            let t = self.db.unchecked_transaction()?;
            t.execute(
                "UPDATE nodes SET file_key=? WHERE id=?",
                params![saved.file_key, uid],
            )?;
            bump(&t, uid)?;
            t.commit()?;
            value["node"] = self.get(uid)?;
            value["revision"] = json!(self.rev()?);
            Ok(value)
        })()
        .map_err(|e: Fault| {
            Fault(
                "REPAIR_REQUIRED",
                format!("内容已保存到磁盘，但索引更新或保存结果读取失败，请重新核对该文件，已保留当前草稿。原因：{}", e.1),
            )
        })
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
    pub fn issue_counts(&self) -> rusqlite::Result<(usize, usize)> {
        self.db.query_row(
            &format!("SELECT count(*) FILTER (WHERE {ACTIVE_ISSUE}),
                      count(*) FILTER (WHERE i.reason='missing') FROM issues i"),
            [],
            |r| Ok((r.get(0)?, r.get(1)?)),
        )
    }
    pub fn issues_page(&self, d: &V) -> R<V> {
        let limit = d["limit"].as_i64().filter(|n| (1..=500).contains(n)).ok_or_else(invalid)?;
        let rev = self.rev()?;
        let (scope, predicate) = match d.get("filter") {
            None => ("issues", ACTIVE_ISSUE),
            Some(v) if v == "active" => ("issues", ACTIVE_ISSUE),
            Some(v) if v == "missing" => ("missing", "i.reason='missing'"),
            _ => return Err(invalid()),
        };
        let prefix = format!("{rev}-{limit}-{scope}:");
        let after = if d["cursor"].is_null() {
            ""
        } else {
            field(d, "cursor")?.strip_prefix(&prefix)
                .ok_or_else(|| Fault("CURSOR_STALE", "问题清单已更新，请重新加载".into()))?
        };
        let mut q = self.db.prepare_cached(&format!("SELECT i.id,i.node_id,i.part,i.reason,i.message,i.paths_json,
            CASE WHEN i.part='container' THEN n.container ELSE n.name END, n.parent_id
            FROM issues i LEFT JOIN nodes n ON n.id=i.node_id
            WHERE i.id>?1 AND {predicate} ORDER BY i.id LIMIT ?2"))?;
        let mut rows = q.query(params![after, limit + 1])?;
        let mut items = Vec::new();
        let mut positions = Vec::new();
        let mut locations = Vec::new();
        while let Some(r) = rows.next()? {
            let mut paths = serde_json::from_str::<Vec<String>>(&r.get::<_,String>(5)?)
                .map_err(|_| Fault("INDEX_INVALID", "问题记录路径无效".into()))?;
            if paths.is_empty() {
                if let Some(name) = r.get::<_, Option<String>>(6)? {
                    if let Some(parent) = r.get::<_, Option<String>>(7)? {
                        positions.push(items.len());
                        locations.push(json!({"parentId":parent,"name":name}));
                    } else {
                        paths.push(name);
                    }
                }
            }
            items.push(json!({"issueId":r.get::<_,String>(0)?,"nodeId":r.get::<_,Option<String>>(1)?,"part":r.get::<_,String>(2)?,"reason":r.get::<_,String>(3)?,"message":r.get::<_,String>(4)?,"paths":paths}));
        }
        // Reuse the indexed parent chain, even for absent paths. Preserve
        // explicit locations from interrupted operations exactly as recorded.
        self.search_paths(&mut locations)?;
        for (i, location) in positions.into_iter().zip(locations) {
            items[i]["paths"] = json!([location["relativePath"]]);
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
                    return err("INDEX_INVALID", "索引中的上级目录缺失或存在循环");
                }
                let (parent, folder) = folders.get(current)
                    .ok_or_else(|| Fault("INDEX_INVALID", "索引中的上级目录缺失".into()))?;
                parts.push(folder);
                current = parent;
            }
            if parts.len() == 1 {
                parts.push(".");
            }
            parts.reverse();
            item["relativePath"] = V::String(parts.join(std::path::MAIN_SEPARATOR_STR));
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
            (HIDDEN, "WHERE parent_id IS NOT NULL AND instr(lower(name),lower(?1))
                AND id NOT IN hidden ORDER BY lower(name),id")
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
            .query_map(params![target, limit + 1, offset], |r| self.view(r))?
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
            let coverage = self.db.query_row(
                &format!("{HIDDEN} SELECT
                    count(*) FILTER (WHERE scan='unscanned'),
                    count(*) FILTER (WHERE scan='scanning'),
                    count(*) FILTER (WHERE scan='incomplete'),
                    count(*) FILTER (WHERE scan='excluded'),
                    count(*) FILTER (WHERE state='conflict'),
                    (SELECT count(*) FROM issues i WHERE {ACTIVE_ISSUE})
                    FROM nodes WHERE id NOT IN hidden"),
                [], |r| Ok([r.get::<_,i64>(0)?,r.get(1)?,r.get(2)?,r.get(3)?,r.get(4)?,r.get(5)?])
            )?;
            page["partial"] = json!(coverage[..4].iter().any(|&count| count > 0));
            let [unscanned, scanning, incomplete, excluded, conflicts, issues] = coverage;
            page["coverage"] = json!({ "unscanned":unscanned, "scanning":scanning,
                "incomplete":incomplete, "excluded":excluded, "conflicts":conflicts, "issues":issues });
        }
        Ok(page)
    }
}
#[cfg(test)]
mod description_tests;
#[cfg(test)]
mod view_tests;
#[cfg(test)]
mod write_tests;
