use crate::disk::*;
use rusqlite::{params, Connection, OptionalExtension};
use serde_json::{json, Value as V};
use std::{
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
    _lock: fs::File,
}
const COLUMNS:&str="SELECT id,parent_id,name,kind,custom_title,container,version,state,collapsed,index_mode,scan,(SELECT count(*) FROM nodes c WHERE c.parent_id=n.id) FROM nodes n";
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
impl Project {
    pub fn open(dir: &Path, bind: bool) -> R<Self> {
        normal(dir)?;
        let root = fs::canonicalize(dir)?;
        let index = root.join(".filemind");
        if bind {
            if root.join(".filemind.json").try_exists()? {
                return err("INDEX_INVALID", "检测到旧索引，未修改文件");
            }
            fs::File::create_new(&index)?;
        }
        normal(&index)?;
        let lock_dir = std::env::temp_dir().join("filemind-session-locks");
        fs::create_dir_all(&lock_dir)?;
        let lock = fs::File::options()
            .read(true)
            .write(true)
            .create(true)
            .truncate(false)
            .open(lock_dir.join(key(&root)?))?;
        lock.try_lock()
            .map_err(|_| Fault("INDEX_BUSY", "该项目已由另一窗口打开".into()))?;
        let db = Connection::open_with_flags(index, rusqlite::OpenFlags::SQLITE_OPEN_READ_WRITE)?;
        db.execute_batch(
            "PRAGMA trusted_schema=OFF; PRAGMA foreign_keys=ON; PRAGMA synchronous=FULL;",
        )?;
        if bind {
            db.execute_batch(include_str!("../../contracts/v1/index.sql"))?;
            let t = db.unchecked_transaction()?;
            let rid = id();
            t.execute("INSERT INTO nodes(id,name,name_key,kind,sort_key,collapsed,file_key) VALUES(?1,'.','.','directory',0,0,?2)",params![rid,key(&root)?])?;
            t.execute("INSERT INTO project VALUES(1,?1,?2,0)", params![id(), rid])?;
            t.commit()?;
        }
        validate(&db)?;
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
        this.scan_one(&this.rid)?;
        Ok(this)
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
        let clause = if search {
            "WHERE parent_id IS NOT NULL AND (instr(lower(name),lower(?1)) OR instr(lower(custom_title),lower(?1))) ORDER BY lower(coalesce(custom_title,name)),id"
        } else {
            "WHERE parent_id=?1 ORDER BY sort_key,id"
        };
        let mut stmt = self
            .db
            .prepare(&format!("{COLUMNS} {clause} LIMIT ?2 OFFSET ?3"))?;
        let mut items = stmt
            .query_map(params![target, limit + 1, offset], |r| view(r, &self.root))?
            .collect::<rusqlite::Result<Vec<_>>>()?;
        let cursor = if items.len() > limit as usize {
            items.pop();
            Some(format!("{prefix}{}", offset + items.len()))
        } else {
            None
        };
        let mut page = json!({"items":items,"revision":rev,"nextCursor":cursor});
        if search {
            page["partial"] = json!(self.db.query_row(
                "SELECT EXISTS(SELECT 1 FROM nodes WHERE scan!='complete')",
                [],
                |r| r.get::<_, bool>(0)
            )?)
        }
        Ok(page)
    }
    // Match only unique same-directory identities. Ambiguous entries stay visible for review.
    pub fn scan_one(&self, uid: &str) -> R<Vec<String>> {
        let Some(path) = self.container(uid)? else {
            return Ok(vec![]);
        };
        let parent = self.get(uid)?;
        if parent["indexMode"] == "entryOnly" {
            return Ok(vec![]);
        }
        let mut entries = HashMap::new();
        let mut identities: HashMap<String, Vec<String>> = HashMap::new();
        let mut incomplete = false;
        for item in fs::read_dir(&path)? {
            let p = item?.path();
            let Ok(n) = name(&p) else {
                incomplete = true;
                continue;
            };
            if safe(&n).is_err() {
                continue;
            }
            let Ok(k) = key(&p) else {
                incomplete = true;
                continue;
            };
            let nk = n.to_uppercase();
            identities.entry(k.clone()).or_default().push(nk.clone());
            entries.insert(nk, (p, k));
        }
        let t = self.db.unchecked_transaction()?;
        let rows=t.prepare("SELECT id,name,file_key,container,container_file_key,state,index_mode FROM nodes WHERE parent_id=?")?.query_map([uid],|r|Ok((r.get::<_,String>(0)?,r.get::<_,String>(1)?,r.get::<_,Option<String>>(2)?,r.get::<_,Option<String>>(3)?,r.get::<_,Option<String>>(4)?,r.get::<_,String>(5)?,r.get::<_,String>(6)?)))?.collect::<rusqlite::Result<Vec<_>>>()?;
        let mut dirty = false;
        let mut children = vec![];
        for (nid, n, f, c, cf, state, mode) in rows {
            let mut st = "ok";
            let mut descend = false;
            for (is_container, old, previous) in [(false, Some(n), f), (true, c, cf)] {
                let Some(old) = old else { continue };
                let nk = old.to_uppercase();
                let candidate = entries.remove(&nk).or_else(|| {
                    let keys = identities.get(previous.as_ref()?)?;
                    if keys.len() == 1 {
                        entries.remove(&keys[0])
                    } else {
                        None
                    }
                });
                let Some((p, k)) = candidate else {
                    st = if incomplete {
                        "inaccessible"
                    } else {
                        "missing"
                    };
                    continue;
                };
                if previous.as_ref().is_some_and(|v| v != &k) {
                    st = "conflict";
                    continue;
                }
                let new_name = name(&p)?;
                if old != new_name || previous.is_none() {
                    let sql = if is_container {
                        "UPDATE nodes SET container=?1,container_key=?2,container_file_key=?3,version=version+1 WHERE id=?4"
                    } else {
                        "UPDATE nodes SET name=?1,name_key=?2,file_key=?3,version=version+1,kind=?5 WHERE id=?4"
                    };
                    let mut stmt = t.prepare(sql)?;
                    if is_container {
                        stmt.execute(params![new_name, new_name.to_uppercase(), k, nid])?;
                    } else {
                        stmt.execute(params![new_name, new_name.to_uppercase(), k, nid, kind(&p)])?;
                    }
                    dirty = true;
                }
                descend |= p.is_dir();
            }
            if st != state {
                t.execute(
                    "UPDATE nodes SET state=?,version=version+1 WHERE id=?",
                    params![st, nid],
                )?;
                t.execute("DELETE FROM issues WHERE node_id=?", [&nid])?;
                if st != "ok" {
                    t.execute(
                        "INSERT INTO issues VALUES(?,?,'self',?,?, '[]')",
                        params![
                            id(),
                            nid,
                            if st == "conflict" { "replaced" } else { st },
                            "文件或伴生目录已变化，请核对原位置"
                        ],
                    )?;
                }
                dirty = true;
            }
            if st == "ok" && descend && mode == "full" {
                children.push(nid)
            }
        }
        let mut rest = entries.into_values().collect::<Vec<_>>();
        rest.sort_by_cached_key(|(p, _)| {
            (
                !p.is_dir(),
                p.file_name().unwrap_or_default().to_os_string(),
            )
        });
        for (p, _) in rest {
            let nid = id();
            add(
                &t,
                &nid,
                uid,
                &p,
                if parent["indexMode"] == "lazy" {
                    "lazy"
                } else {
                    "full"
                },
            )?;
            if p.is_dir() && parent["indexMode"] != "lazy" {
                children.push(nid)
            }
            dirty = true;
        }
        let scan = if incomplete { "incomplete" } else { "complete" };
        if dirty || parent["scan"] != scan {
            t.execute("UPDATE nodes SET scan=? WHERE id=?", params![scan, uid])?;
            bump(&t, uid)?;
        }
        t.commit()?;
        Ok(children)
    }
}
