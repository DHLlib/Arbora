//! A logical file can own a sibling directory with an arbitrary real name.
//! Walk the verified index in parent order. Never infer ownership from a suffix.
use super::*;
use std::hash::{Hash, Hasher};

impl Project {
    // Project::path permits missing keys while a copied map is being
    // reconciled. Never base a copy, move or deletion on those names alone.
    pub(super) fn check_branch_path(&self, uid: &str) -> R<()> {
        let uncertain: bool = self.db.query_row(
            "WITH RECURSIVE path(id) AS (
                SELECT ?1 UNION SELECT parent_id FROM nodes JOIN path ON nodes.id=path.id
             )
             SELECT EXISTS(SELECT 1 FROM nodes n JOIN path ON n.id=path.id
               WHERE n.state!='ok' OR n.file_key IS NULL
                  OR (n.container IS NOT NULL AND n.container_file_key IS NULL)
                  OR EXISTS(SELECT 1 FROM issues WHERE node_id=n.id))",
            [uid],
            |row| row.get(0),
        )?;
        if uncertain {
            return err("REPAIR_REQUIRED", "路径中有未确认的文件或目录，请先核对");
        }
        Ok(())
    }

    pub(super) fn check_branch_owner(&self, uid: &str, dir: &Path) -> R<()> {
        let expected: Option<String> = self.db.query_row(
            "SELECT CASE WHEN kind='directory' THEN file_key ELSE container_file_key END
             FROM nodes WHERE id=?",
            [uid],
            |row| row.get(0),
        )?;
        if !normal(dir)?.is_dir() || expected.as_ref() != Some(&key(dir)?) {
            return err("REPAIR_REQUIRED", "无法确认目录归属，请先重新核对");
        }
        Ok(())
    }

    // Both slots are reserved in the same parent. An absent disk entry can
    // still own a branch in the map. Copy must never restore it like import.
    pub(super) fn branch_target(
        &self,
        parent: &str,
        candidate: &Path,
        allow: bool,
        reserved: Option<&Path>,
    ) -> R<PathBuf> {
        let reserved = reserved.map(name).transpose()?.as_deref().map(name_key);
        let stem = candidate.file_stem().ok_or_else(invalid)?.to_string_lossy();
        let ext = candidate
            .extension()
            .map(|s| format!(".{}", s.to_string_lossy()))
            .unwrap_or_default();
        let mut occupied = self.db.prepare_cached(
            "SELECT EXISTS(SELECT 1 FROM nodes WHERE parent_id=?1 AND (name_key=?2 OR container_key=?2))",
        )?;
        for i in 1..100000 {
            let path = if i == 1 {
                candidate.to_owned()
            } else {
                candidate.with_file_name(format!("{stem} ({i}){ext}"))
            };
            let slot = name_key(&name(&path)?);
            let absent = match fs::symlink_metadata(&path) {
                Ok(_) => false,
                Err(e) if e.kind() == std::io::ErrorKind::NotFound => true,
                Err(e) => return Err(e.into()),
            };
            if absent
                && reserved.as_ref() != Some(&slot)
                && !occupied.query_row(params![parent, slot], |row| row.get::<_, bool>(0))?
            {
                return Ok(path);
            }
            if !allow {
                return err("NAME_CONFLICT", "文件或目录名称已被占用，是否保留两者？");
            }
        }
        err("NAME_CONFLICT", "无法确定可用名称")
    }
}

#[derive(Hash)]
struct Entry {
    uid: String,
    parent: String,
    name: String,
    directory: bool,
    companion: Option<String>,
    mode: String,
    scan: String,
    version: i64,
    description: Option<String>,
    legacy_title: Option<String>,
}

pub(super) struct Branch(Vec<Entry>);

impl Branch {
    pub(super) fn descendants(&self) -> i64 {
        self.0.len() as i64 - 1
    }

    pub(super) fn inspect(
        p: &Project,
        uid: &str,
        source: &Path,
        pair: Option<&(PathBuf, PathBuf)>,
        tag: &mut String,
    ) -> R<Self> {
        let mut starts = vec![source.to_owned()];
        if let Some((dir, _)) = pair {
            starts.push(dir.clone());
        }
        for path in &starts {
            reject_running(path)?;
        }
        let (snapshot, paths) = actual_tree(&p.root, starts)?;
        let mut disk: HashSet<_> = paths.into_iter().collect();
        let mut folders = HashMap::<String, PathBuf>::new();
        let mut nodes = Vec::new();
        let mut hash = std::hash::DefaultHasher::new();
        let mut descriptions = if p.has_descriptions()? {
            Some(p.db.prepare_cached(
                "SELECT directory_key,description FROM directory_descriptions WHERE node_id=?",
            )?)
        } else {
            None
        };
        let mut stmt = p.db.prepare_cached(&format!(
            "{PRESENT_BRANCH}
             SELECT n.id,parent_id,name,kind,container,index_mode,scan,version,file_key,container_file_key,
                    state='ok' AND NOT EXISTS(SELECT 1 FROM issues WHERE node_id=n.id),custom_title
             FROM tree JOIN nodes n ON n.id=tree.id ORDER BY depth,parent_id,sort_key,n.id"
        ))?;
        let mut rows = stmt.query([uid])?;
        while let Some(row) = rows.next()? {
            let mut entry = Entry {
                uid: row.get(0)?,
                parent: row.get(1)?,
                name: row.get(2)?,
                directory: row.get::<_, String>(3)? == "directory",
                companion: row.get(4)?,
                mode: row.get(5)?,
                scan: row.get(6)?,
                version: row.get(7)?,
                description: None,
                legacy_title: row.get(11)?,
            };
            safe(&entry.name)?;
            if !row.get::<_, bool>(10)?
                || matches!(entry.scan.as_str(), "scanning" | "incomplete")
                || (!entry.directory && office_owner_name(&entry.name))
            {
                return err("REPAIR_REQUIRED", "分支含未核实的节点或伴生目录，请先核对");
            }
            let path = if entry.uid == uid {
                source.to_owned()
            } else {
                folders
                    .get(&entry.parent)
                    .ok_or_else(invalid)?
                    .join(&entry.name)
            };
            let verify = |disk: &mut HashSet<PathBuf>, path: &Path, column, dir| -> R<String> {
                if !disk.remove(path) || normal(path)?.is_dir() != dir {
                    return err("SOURCE_CHANGED", "分支中的名称或类型已改变，请先核对");
                }
                let identity = key(path)?;
                if row.get::<_, Option<String>>(column)?.as_ref() != Some(&identity) {
                    return err("SOURCE_CHANGED", "无法核实分支内的文件或目录身份，请先核对");
                }
                Ok(identity)
            };
            let identity = verify(&mut disk, &path, 8, entry.directory)?;
            let folder = if let Some(c) = &entry.companion {
                safe(c)?;
                let dir = path.with_file_name(c);
                let identity = verify(&mut disk, &dir, 9, true)?;
                Some((dir, identity))
            } else {
                entry.directory.then_some((path, identity))
            };
            if let Some(stmt) = &mut descriptions {
                let saved: Option<(String, String)> = stmt
                    .query_row([&entry.uid], |r| Ok((r.get(0)?, r.get(1)?)))
                    .optional()?;
                if let Some((expected, text)) = saved {
                    if folder.as_ref().map(|(_, k)| k) != Some(&expected) {
                        return err("REPAIR_REQUIRED", "目录身份与旧描述不一致，请核对后再复制");
                    }
                    entry.description = Some(text);
                }
            }
            if let Some((dir, _)) = folder {
                folders.insert(entry.uid.clone(), dir);
            }
            entry.hash(&mut hash);
            nodes.push(entry);
        }
        tag.push_str(&format!(":{snapshot}:{:x}", hash.finish()));
        Ok(Self(nodes))
    }

    // Called inside the publication transaction. The two root names may
    // have changed independently. All other names are relative to their owner.
    pub(super) fn insert(self, p: &Project, plan: &Plan, root: &str, parent: &str) -> R<()> {
        let mut owners = HashMap::<String, (String, PathBuf)>::new();
        let mut indexed = HashSet::new();
        let mut pending = VecDeque::new();
        for (i, entry) in self.0.into_iter().enumerate() {
            let (uid, owner, path, companion) = if i == 0 {
                (
                    root.to_owned(),
                    parent,
                    plan.to.clone(),
                    plan.paired.as_ref().map(|(_, to)| to.clone()),
                )
            } else {
                let (owner, base) = owners.get(&entry.parent).ok_or_else(invalid)?;
                (
                    id(),
                    owner.as_str(),
                    base.join(&entry.name),
                    entry.companion.as_ref().map(|c| base.join(c)),
                )
            };
            add(&p.db, &uid, owner, &path, &entry.mode)?;
            indexed.insert(path.clone());
            if let Some(title) = entry.legacy_title {
                p.db.execute(
                    "UPDATE nodes SET custom_title=? WHERE id=?",
                    params![title, uid],
                )?;
            }
            let dir = if let Some(dir) = companion {
                let n = name(&dir)?;
                p.db.execute(
                    "UPDATE nodes SET container=?,container_key=?,container_file_key=? WHERE id=?",
                    params![n, name_key(&n), key(&dir)?, uid],
                )?;
                indexed.insert(dir.clone());
                dir
            } else if entry.directory {
                path
            } else {
                continue;
            };
            if let Some(text) = entry.description {
                p.db.execute("INSERT INTO directory_descriptions(node_id,description,directory_key) VALUES(?,?,?)",
                    params![uid, text, key(&dir)?])?;
            }
            if entry.mode == "full" || (entry.mode == "lazy" && entry.scan == "complete") {
                pending.push_back((uid.clone(), dir.clone(), entry.mode));
            }
            owners.insert(entry.uid, (uid, dir));
        }
        // Pick up files that were on disk but not yet indexed, without
        // exposing a companion as another sibling or expanding lazy folders.
        while let Some((uid, dir, mode)) = pending.pop_front() {
            for item in fs::read_dir(&dir)? {
                let path = item?.path();
                if indexed.contains(&path) || office_owner_file(&path) {
                    continue;
                }
                let meta = normal(&path)?;
                let child = id();
                add(&p.db, &child, &uid, &path, &mode)?;
                if meta.is_dir() && mode == "full" {
                    pending.push_back((child, path, mode.clone()));
                }
            }
            p.db.execute("UPDATE nodes SET scan='complete' WHERE id=?", [&uid])?;
        }
        Ok(())
    }
}
