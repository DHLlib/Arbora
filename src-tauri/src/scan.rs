use crate::{
    directory::{Entry, Listing, Reader},
    disk::*,
    project::Project,
};
use rusqlite::{params, Connection, OptionalExtension};
use std::{
    collections::{HashMap, HashSet},
    path::{Path, PathBuf},
    time::{Duration, Instant},
};

struct Task {
    uid: String,
    path: PathBuf,
    identity: String,
    mode: String,
    scope: Scope,
}

enum Scope {
    Branch,
    ChangedDirectory,
    ParentOf(String),
    FilesOnly,
}

// Depth first. Only pending directories and one directory listing are retained.
// The actual directory tree bounds traversal (no reparse points or virtual edges).
#[derive(Default)]
pub struct Scan {
    pending: Vec<Task>,
    reader: Reader,
    pub processed: u64,
}
impl Scan {
    // A file is an entry in its parent's listing, even when it has no
    // companion directory. Reconcile one level before resolving its own path.
    pub fn refresh(p: &Project, uid: &str) -> R<Self> {
        let n = p.get(uid)?;
        if uid == p.rid {
            return Self::start(p, uid);
        }
        let mut scan = Self::default();
        let scope = if n["kind"] == "directory" {
            Scope::ParentOf(uid.to_owned())
        } else {
            Scope::FilesOnly
        };
        scan.enqueue(p, field(&n, "parentId")?, scope)?;
        Ok(scan)
    }
    pub fn start(p: &Project, uid: &str) -> R<Self> {
        let mut scan = Self::default();
        scan.enqueue(p, uid, Scope::Branch)?;
        Ok(scan)
    }
    fn enqueue(&mut self, p: &Project, uid: &str, scope: Scope) -> R<()> {
        let node = p.get(uid)?;
        if node["indexMode"] != "entryOnly" {
            if let Some(path) = p.container(uid)? {
                self.pending.push(Task {
                    uid: uid.into(),
                    identity: key(&path)?,
                    path,
                    scope,
                    mode: field(&node, "indexMode")?.to_owned(),
                });
            }
        }
        Ok(())
    }

    // Resolve OS notifications by indexed path components, including companions.
    // Only new directories require descent. Existing siblings are not revisited.
    pub fn changes(p: &Project, parents: &HashSet<PathBuf>) -> R<Self> {
        let mut scan = Self::default();
        let mut seen = HashSet::new();
        let mut find=p.db.prepare_cached("SELECT id,index_mode,scan FROM nodes WHERE parent_id=?1 AND (name_key=?2 OR container_key=?2)")?;
        'parent: for path in parents {
            let mut uid = p.rid.clone();
            let Ok(tail) = path.strip_prefix(&p.root) else {
                return Self::start(p, &p.rid);
            };
            for part in tail.iter() {
                let name = part.to_str().ok_or_else(invalid)?;
                safe(name)?;
                let row: Option<(String, String, String)> = find
                    .query_row(params![uid, name_key(name)], |r| {
                        Ok((r.get(0)?, r.get(1)?, r.get(2)?))
                    })
                    .optional()?;
                let Some((child, mode, status)) = row else {
                    break;
                };
                if mode == "entryOnly" || (mode == "lazy" && status == "unscanned") {
                    continue 'parent;
                }
                uid = child;
            }
            if seen.insert(uid.clone()) {
                scan.enqueue(p, &uid, Scope::ChangedDirectory)?;
            }
        }
        Ok(scan)
    }
    pub fn done(&self) -> bool {
        self.pending.is_empty()
    }

    // Called inside the import transaction after a no-overwrite move. Use the
    // normal sibling/companion checks, then verify that this exact copy won.
    pub(crate) fn reconcile_import(p: &Project, uid: &str, dest: &Path) -> R<()> {
        let mut scan = Self::refresh(p, uid)?;
        let task = scan.pending.pop().ok_or_else(invalid)?;
        let listing = scan.reader.list(&p.root, &task.path, &task.identity)?;
        reconcile(&p.db, task, listing, &mut scan.pending)?;
        if p.path(uid)? != dest {
            return err("SOURCE_CHANGED", "导入时文件位置已变化，请重新核对");
        }
        Ok(())
    }

    // Commit only whole directory snapshots. Release the service lock between
    // slices, even on a slow volume. Never weaken SQLite durability.
    pub fn batch(
        &mut self,
        p: &Project,
        first_only: bool,
        mut progress: impl FnMut(u64) -> R<()>,
    ) -> R<bool> {
        let start = Instant::now();
        let before = self.processed;
        let t = p.db.unchecked_transaction()?;
        let mut dirty = false;
        let mut dirs = 0;
        while let Some(task) = self.pending.pop() {
            progress(self.processed)?;
            match self.reader.list(&p.root, &task.path, &task.identity) {
                Ok(listing) => {
                    self.processed += listing.entries.len() as u64;
                    dirty |= reconcile(&t, task, listing, &mut self.pending)?;
                }
                Err(e)
                    if task.uid != p.rid
                        && matches!(
                            e.0,
                            "ACCESS_DENIED"
                                | "NOT_FOUND"
                                | "FILE_IN_USE"
                                | "SOURCE_CHANGED"
                                | "UNSAFE_LINK"
                        ) =>
                {
                    dirty |= finish_listing(&t, &task.uid, true, false)?;
                }
                Err(e) => return Err(e),
            }
            dirs += 1;
            if first_only
                || dirs >= 1024
                || self.processed - before >= 4096
                || start.elapsed() >= Duration::from_millis(200)
            {
                break;
            }
        }
        progress(self.processed)?;
        if dirty {
            p.resolve_published()?;
            t.execute("UPDATE project SET revision=revision+1", [])?;
        }
        t.commit()?;
        Ok(dirty)
    }
}

struct Existing {
    uid: String,
    name: String,
    key: Option<String>,
    container: Option<String>,
    container_key: Option<String>,
    state: String,
    mode: String,
    scan: String,
    kind: String,
    has_issues: bool,
}

// Directory readability is independent of the entry's identity in its parent.
// Keep this warning until this directory itself has been successfully enumerated.
fn finish_listing(db: &Connection, uid: &str, incomplete: bool, mut dirty: bool) -> R<bool> {
    let issue = format!("listing:{uid}");
    let scan = if incomplete {
        dirty |= db.prepare_cached("INSERT OR IGNORE INTO issues(id,node_id,part,reason,message,paths_json) SELECT ?1,id,CASE WHEN kind='directory' THEN 'self' ELSE 'container' END,'inaccessible','目录内容未能完整读取，请核对访问权限或链接','[]' FROM nodes WHERE id=?2")?
            .execute(params![issue, uid])? > 0;
        "incomplete"
    } else {
        dirty |= db.prepare_cached("DELETE FROM issues WHERE id=?")?.execute([issue])? > 0;
        "complete"
    };
    Ok(db.prepare_cached("UPDATE nodes SET scan=?1,version=version+1 WHERE id=?2 AND (?3 OR scan<>?1)")?
        .execute(params![scan, uid, dirty])? > 0)
}

fn sync_entry_issues(db: &Connection, uid: &str, has_issues: bool, mut observed: Vec<(&str, &str)>) -> R<bool> {
    let mut dirty = false;
    if has_issues {
        let mut query = db.prepare_cached("SELECT id,part,reason FROM issues WHERE node_id=? AND part IN ('self','container') AND reason IN ('missing','inaccessible','ambiguous','replaced') AND id<>('listing:' || node_id) ORDER BY id")?;
        let old = query.query_map([uid], |r| Ok((r.get::<_,String>(0)?, r.get::<_,String>(1)?, r.get::<_,String>(2)?)))?
            .collect::<rusqlite::Result<Vec<_>>>()?;
        for (issue, part, reason) in old {
            if let Some(i) = observed.iter().position(|pair| *pair == (part.as_str(),reason.as_str())) {
                observed.swap_remove(i);
            } else {
                db.prepare_cached("DELETE FROM issues WHERE id=?")?.execute([issue])?;
                dirty = true;
            }
        }
    }
    for (part, reason) in observed {
        let subject = if part == "self" { "节点" } else { "伴生目录" };
        let detail = match reason {
            "missing" => "在原位置缺失",
            "replaced" => "身份已变化，请核对原位置",
            "ambiguous" => "有多个可能的匹配项，请核对原位置",
            _ => "未能访问，请核对原位置",
        };
        db.prepare_cached("INSERT INTO issues(id,node_id,part,reason,message,paths_json) VALUES(?,?,?,?,?, '[]')")?
            .execute(params![id(),uid,part,reason,format!("{subject}{detail}")])?;
        dirty = true;
    }
    Ok(dirty)
}

fn reconcile(db: &Connection, task: Task, listing: Listing, pending: &mut Vec<Task>) -> R<bool> {
    let Task {
        uid,
        path,
        mode,
        scope,
        ..
    } = task;
    let incomplete = listing.incomplete;
    let mut entries = listing.entries;
    let rows=db.prepare_cached("SELECT id,name,file_key,container,container_file_key,state,index_mode,scan,kind,EXISTS(SELECT 1 FROM issues WHERE node_id=n.id) FROM nodes n WHERE parent_id=?")?
        .query_map([&uid],|r| Ok(Existing{uid:r.get(0)?,name:r.get(1)?,key:r.get(2)?,container:r.get(3)?,container_key:r.get(4)?,state:r.get(5)?,mode:r.get(6)?,scan:r.get(7)?,kind:r.get(8)?,has_issues:r.get(9)?}))?
        .collect::<rusqlite::Result<Vec<_>>>()?;
    let mut dirty = false;
    if !rows.is_empty() {
        // Match paths first. Build a reverse identity map only when a name vanished.
        let mut by_name = HashMap::with_capacity(entries.len());
        for (i, e) in entries.iter().enumerate() {
            if by_name.insert(name_key(&e.name), i).is_some() {
                return err("NAME_CONFLICT", "目录中存在仅大小写不同的名称");
            }
        }
        let identities = std::cell::OnceCell::new();
        let by_identity = || {
            identities.get_or_init(|| {
                let mut map = HashMap::with_capacity(entries.len());
                for (i, e) in entries.iter().enumerate() {
                    map.entry(&e.key)
                        .and_modify(|v| *v = None)
                        .or_insert(Some(i));
                }
                map
            })
        };
        let mut taken = vec![false; entries.len()];
        for row in rows {
            let mut observed = Vec::new();
            let mut descend = None;
            let mut renamed_directory = false;
            for (container, old, previous) in [
                (false, Some(row.name), row.key),
                (true, row.container, row.container_key),
            ] {
                let Some(old) = old else { continue };
                let mut index = by_name.get(&name_key(&old)).copied();
                let mut ambiguous = false;
                if let Some(identity) = previous.as_ref().filter(|_| index.is_none()) {
                    if let Some(&Some(i)) = by_identity().get(identity) {
                        // A surviving hard link can have its own indexed slot.
                        // Two vanished aliases cannot claim a single new name.
                        let (occupied, shared): (bool, bool) = db.prepare_cached(
                            "SELECT EXISTS(SELECT 1 FROM nodes WHERE parent_id=?1
                             AND (name_key=?2 OR container_key=?2)),
                             EXISTS(SELECT 1 FROM nodes WHERE parent_id=?1 AND file_key=?3 AND id<>?4)"
                        )?.query_row(params![uid, name_key(&entries[i].name), identity, row.uid],
                            |r| Ok((r.get(0)?, r.get(1)?)))?;
                        ambiguous = !occupied && shared;
                        index = (!occupied && !shared).then_some(i);
                    }
                }
                let Some(i) = index.filter(|&i| !taken[i]) else {
                    let reason = if ambiguous || previous.as_ref().is_some_and(|key| by_identity().get(key) == Some(&None)) {
                        "ambiguous"
                    } else if incomplete && (safe(&old).is_err() || !matches!(
                        std::fs::symlink_metadata(path.join(&old)),
                        Err(e) if e.kind() == std::io::ErrorKind::NotFound
                    )) {
                        // An unrelated junction can make the listing incomplete.
                        // Require a direct negative lookup before hiding an item.
                        "inaccessible"
                    } else {
                        "missing"
                    };
                    observed.push((if container { "container" } else { "self" }, reason));
                    continue;
                };
                taken[i] = true;
                let e = &entries[i];
                let replaced = previous.as_ref().is_some_and(|v| v != &e.key);
                // Regular files may be replaced by saves or copy-back recovery.
                // Keep the logical node only at its original name and type, never
                // for a directory, companion, or surviving old identity.
                let same_file_slot = replaced
                    && !container
                    && !e.directory
                    && row.kind == entry_kind(Path::new(&e.name), false)
                    && name_key(&old) == name_key(&e.name)
                    // A staged original must not give its branch to an
                    // unrelated file occupying the old path during recovery.
                    && !(row.has_issues && db.query_row(
                        "SELECT EXISTS(SELECT 1 FROM issues WHERE node_id=? AND reason='interrupted')",
                        [&row.uid], |r| r.get::<_, bool>(0),
                    )?)
                    && previous
                        .as_ref()
                        .is_some_and(|v| !by_identity().contains_key(v));
                if (replaced && !same_file_slot) || (container && !e.directory) {
                    observed.push((if container { "container" } else { "self" }, "replaced"));
                    continue;
                }
                if same_file_slot || old != e.name || previous.is_none() {
                    let nk = name_key(&e.name);
                    if container {
                        db.prepare_cached("UPDATE nodes SET container=?1,container_key=?2,container_file_key=?3,version=version+1 WHERE id=?4")?
                            .execute(params![e.name,nk,e.key,row.uid])?;
                    } else {
                        let kind = entry_kind(Path::new(&e.name), e.directory);
                        db.prepare_cached("UPDATE nodes SET name=?1,name_key=?2,file_key=?3,version=version+1,kind=?5 WHERE id=?4")?
                            .execute(params![e.name,nk,e.key,row.uid,kind])?;
                    }
                    dirty = true;
                } else if !container
                    && row.kind == "file"
                    && entry_kind(Path::new(&e.name), e.directory) == "text"
                {
                    // Older maps classified CSV and JSON as generic files. Only
                    // reclassify intact entries after the usual identity checks.
                    db.prepare_cached("UPDATE nodes SET kind='text',version=version+1 WHERE id=?")?
                        .execute([&row.uid])?;
                    dirty = true;
                }
                if e.directory {
                    renamed_directory = old != e.name;
                    descend = Some(e);
                }
            }
            let st = if observed.iter().any(|(_, r)| matches!(*r, "replaced" | "ambiguous")) {
                "conflict"
            } else {
                observed.first().map_or("ok", |(_, reason)| reason)
            };
            dirty |= sync_entry_issues(db, &row.uid, row.has_issues, observed)?;
            if st != row.state {
                db.prepare_cached("UPDATE nodes SET state=?,version=version+1 WHERE id=?")?
                    .execute(params![st, row.uid])?;
                dirty = true;
            }
            let visit = match &scope {
                Scope::Branch => {
                    row.mode == "full" || (row.mode == "lazy" && row.scan != "unscanned")
                }
                // A restored or moved directory may have changed while absent.
                // Catch up even when Windows only reports the directory itself.
                Scope::ChangedDirectory => {
                    (renamed_directory || row.state != "ok" || row.scan == "unscanned")
                        && (row.mode == "full" || (row.mode == "lazy" && row.scan != "unscanned"))
                }
                Scope::ParentOf(selected) => selected == &row.uid && row.mode != "entryOnly",
                _ => false,
            };
            if let Some(e) = descend.filter(|_| visit && st == "ok") {
                pending.push(Task {
                    uid: row.uid,
                    path: path.join(&e.name),
                    identity: e.key.clone(),
                    mode: row.mode,
                    scope: Scope::Branch,
                });
            }
        }
        let mut flags = taken.into_iter();
        entries.retain(|_| !flags.next().unwrap());
    }
    if !entries.is_empty() {
        entries.sort_unstable_by(|a, b| {
            b.directory
                .cmp(&a.directory)
                .then_with(|| a.name.cmp(&b.name))
        });
        let mut order: i64 = db
            .prepare_cached("SELECT coalesce(max(sort_key),0) FROM nodes WHERE parent_id=?")?
            .query_row([&uid], |r| r.get(0))?;
        let mut insert=db.prepare_cached("INSERT INTO nodes(id,parent_id,name,name_key,kind,file_key,sort_key,scan,index_mode) VALUES(?,?,?,?,?,?,?,?,?)")?;
        for Entry {
            name,
            key,
            directory,
        } in entries
        {
            // Time-ordered node IDs keep adjacent inserts on adjacent B-tree pages.
            // Source credentials and request IDs remain random UUIDv4.
            let nid = uuid::Uuid::now_v7().to_string();
            let kind = entry_kind(Path::new(&name), directory);
            let child_mode = if directory && mode == "lazy" {
                "lazy"
            } else {
                "full"
            };
            order = order.checked_add(1024).ok_or_else(invalid)?;
            insert.execute(params![
                nid,
                uid,
                name,
                name_key(&name),
                kind,
                key,
                order,
                if directory { "unscanned" } else { "complete" },
                child_mode
            ])?;
            if directory && child_mode == "full" && matches!(scope, Scope::Branch | Scope::ChangedDirectory) {
                pending.push(Task {
                    uid: nid,
                    path: path.join(name),
                    identity: key,
                    mode: child_mode.into(),
                    scope: Scope::Branch,
                });
            }
        }
        dirty = true;
    }
    finish_listing(db, &uid, incomplete, dirty)
}

#[cfg(test)]
pub mod tests;
