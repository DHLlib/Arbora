use crate::{disk::*, project::*, scan::Scan};
use chrono::{DateTime, Duration, Utc};
use rusqlite::{params, OptionalExtension};
use serde_json::{json, Value as V};
use std::{
    collections::{HashMap, HashSet, VecDeque},
    fs,
    io::{Read, Write},
    path::{Path, PathBuf},
};

mod copy;
#[cfg(test)]
mod copy_tests;
mod operations;
#[cfg(test)]
mod operations_tests;
mod recovery;
#[cfg(test)]
mod recovery_tests;
#[cfg(test)]
mod safety_tests;
mod staging;
#[cfg(test)]
mod text_format_tests;

// A missing entry is a record on the source map, not a file to be operated on.
// Still enumerate the physical tree separately. Unexpected surviving files
// (including orphaned companion folders) must be copied or shown for review.
const PRESENT_BRANCH: &str = "WITH RECURSIVE tree(id,depth) AS (
    SELECT ?1,0 UNION ALL SELECT n.id,t.depth+1 FROM nodes n JOIN tree t ON n.parent_id=t.id
    WHERE NOT (n.state='missing' AND EXISTS(
        SELECT 1 FROM issues WHERE node_id=n.id AND part='self' AND reason='missing')
        AND NOT EXISTS(SELECT 1 FROM issues WHERE node_id=n.id AND reason<>'missing'))
)";

#[derive(Clone)]
pub struct Plan {
    pub input: V,
    pub source: Option<PathBuf>,
    pub to: PathBuf,
    pub new_dir: Option<PathBuf>,
    pub paired: Option<(PathBuf, PathBuf)>,
    pub stamp: String,
    trash_snapshot: Option<String>,
    pub unindexed: Vec<String>,
    pub output: V,
    pub expires: DateTime<Utc>,
}
fn display(root: &Path, p: &Path) -> String {
    p.strip_prefix(root)
        .unwrap_or(p)
        .to_string_lossy()
        .replace('\\', "/")
}
fn stamp(path: &Path) -> R<String> {
    let m = normal(path)?;
    Ok(format!("{}-{}-{:?}", key(path)?, m.len(), m.modified()?))
}
fn actual_tree(root: &Path, starts: Vec<PathBuf>) -> R<(String, Vec<PathBuf>)> {
    use std::hash::Hasher;
    let mut queue = VecDeque::from(starts);
    let mut seen = HashSet::new();
    let mut paths = Vec::new();
    let mut entries = Vec::new();
    while let Some(path) = queue.pop_front() {
        if !seen.insert(path.clone()) {
            continue;
        }
        let identity = stamp(&path)?;
        entries.push((display(root, &path), identity));
        if path.is_dir() {
            for entry in fs::read_dir(&path)? {
                let child = entry?.path();
                let child_name = name(&child)?;
                if child_name.eq_ignore_ascii_case(".filemind") {
                    return err("FORBIDDEN", "分支中包含另一个 FileMind 项目，已停止操作");
                }
                safe(&child_name)?;
                normal(&child)?;
                queue.push_back(child);
            }
        }
        paths.push(path);
    }
    entries.sort_by(|a, b| a.0.cmp(&b.0));
    let mut hash = std::hash::DefaultHasher::new();
    for (path, identity) in entries {
        hash.write(path.as_bytes());
        hash.write(identity.as_bytes());
    }
    Ok((format!("{:x}", hash.finish()), paths))
}
impl Project {
    pub fn plan(&self, c: &V, external: Option<PathBuf>) -> R<Plan> {
        // Keep only the fingerprint in the service's preview cache.
        Ok(self.plan_branch(c, external)?.0)
    }

    fn plan_branch(&self, c: &V, external: Option<PathBuf>) -> R<(Plan, Option<copy::Branch>)> {
        let op = field(c, "op")?;
        let mut new_dir = None;
        let allow = if matches!(op, "create" | "import" | "copy" | "rename" | "move") {
            match field(c, "conflict")? {
                "fail" => false,
                "keepBoth" => true,
                _ => return Err(invalid()),
            }
        } else {
            false
        };
        let mut src = external;
        let mut paired = None;
        let mut count = None;
        let mut unindexed = Vec::new();
        let mut tag = String::new();
        let mut parent = String::new();
        let mut old_parent = None;
        let filename = match op {
            "create" => {
                let d = &c["draft"];
                let (ext, _) = draft_fields(d)?;
                let t = field(d, "title")?.trim();
                let t = if d["kind"] == "text" {
                    t.rsplit_once('.')
                        .filter(|(_, suffix)| suffix.eq_ignore_ascii_case(&ext[1..]))
                        .map_or(t, |(stem, _)| stem.trim_end())
                } else {
                    t
                };
                safe(t)?;
                if d["kind"] == "url" {
                    url(field(d, "url")?)?;
                }
                format!("{t}{ext}")
            }
            "import" => {
                let p = src.as_ref().ok_or_else(invalid)?;
                normal(p)?;
                if !matches!(field(c, "indexMode")?, "full" | "lazy" | "entryOnly") {
                    return Err(invalid());
                }
                reject_running(p)?;
                name(p)?
            }
            "rename" | "move" | "copy" | "attach" | "indexMode" | "trash" => {
                let node = field(c, "nodeId")?;
                let old = self.get(node)?;
                if node == self.rid {
                    return err("FORBIDDEN", "根目录不能执行此操作");
                }
                let old_id = field(&old, "parentId")?.to_string();
                if !matches!(op, "move" | "copy") {
                    parent = old_id.clone();
                }
                old_parent = Some(old_id);
                let p = self.path(node)?;
                if matches!(op, "move" | "copy" | "trash") {
                    self.check_branch_path(node)?;
                }
                let n = if op == "attach" {
                    if old["kind"] == "directory" || old["container"].is_string() {
                        return err("INVALID_ARGUMENT", "只能为尚无伴生目录的文件建立关联");
                    }
                    let directory = field(c, "directoryId")?;
                    let d = self.get(directory)?;
                    if d["kind"] != "directory" || d["parentId"] != old["parentId"] {
                        return err("INVALID_ARGUMENT", "只能选择同级的普通目录");
                    }
                    if d["titleMode"] == "custom" {
                        return err(
                            "REPAIR_REQUIRED",
                            "该目录保留了旧标题。请先复制需要的内容，再到节点详情里清除旧标题后关联",
                        );
                    }
                    if d["indexMode"] != "full" || d["scan"] != "complete" {
                        return err(
                            "REPAIR_REQUIRED",
                            "目录需要完成完整索引才能关联。若希望保留按需或仅登记模式，请保持目录独立",
                        );
                    }
                    let has_issues: bool = self.db.query_row(
                        "SELECT EXISTS(SELECT 1 FROM issues WHERE node_id=?)",
                        [directory],
                        |row| row.get(0),
                    )?;
                    if d["state"] != "ok" || has_issues {
                        return err(
                            "REPAIR_REQUIRED",
                            "该目录仍有异常，可能已忽略提醒。请先重新核对并解决问题，再建立关联",
                        );
                    }
                    let dir = self.path(directory)?;
                    tag.push_str(&format!("{}-{}", old["version"], d["version"]));
                    tag.push_str(&key(&p)?);
                    count = Some(self.db.query_row("WITH RECURSIVE tree(id) AS (SELECT ?1 UNION SELECT n.id FROM nodes n JOIN tree ON n.parent_id=tree.id) SELECT count(*)-1 FROM tree",[directory],|r|r.get::<_,i64>(0))?);
                    src = Some(dir);
                    name(src.as_ref().unwrap())?
                } else if op == "indexMode" {
                    if old["kind"] != "directory" {
                        return err("INVALID_ARGUMENT", "只有非根目录支持索引模式");
                    }
                    let mode = field(c, "mode")?;
                    if !matches!(mode, "full" | "lazy" | "entryOnly") {
                        return Err(invalid());
                    }
                    if mode == "entryOnly" && old["childCount"].as_i64().unwrap_or(0) != 0 {
                        return err("INVALID_ARGUMENT", "已有子节点的目录不能改为仅登记");
                    }
                    tag.push_str(&old["version"].to_string());
                    src = Some(p.clone());
                    name(src.as_ref().unwrap())?
                } else if op == "trash" {
                    if old["container"].is_string() {
                        let companion = self.container(node)?.ok_or_else(invalid)?;
                        paired = Some((companion.clone(), companion));
                    }
                    name(&p)?
                } else if op == "rename" {
                    let n = field(c, "newName")?;
                    if old["kind"] != "directory" && Path::new(n).extension() != p.extension() {
                        return err("INVALID_ARGUMENT", "请保留原扩展名");
                    }
                    // v1 clients may echo a legacy title. Renaming cannot
                    // replace it, including when the client sends "auto".
                    validate_legacy_title(&old, &c["title"])?;
                    n.to_string()
                } else if matches!(op, "move" | "copy") {
                    name(&p)?
                } else {
                    return Err(invalid());
                };
                if op != "attach" {
                    src = Some(p);
                }
                if matches!(op, "rename" | "move" | "trash") {
                    tag.push_str(&old["version"].to_string());
                    count = Some(self.db.query_row(
                        &format!("{PRESENT_BRANCH} SELECT count(*)-1 FROM tree"),
                        [node], |r| r.get::<_, i64>(0),
                    )?);
                }
                n
            }
            _ => return err("FORBIDDEN", "当前开发版本尚未开放此操作"),
        };
        safe(&filename)?;
        if office_owner_name(&filename)
            && match op {
                "create" => c["draft"]["kind"] != "directory",
                "rename" | "import" | "copy" => src.as_ref().is_some_and(|p| p.is_file()),
                _ => false,
            }
        {
            return err(
                "INVALID_ARGUMENT",
                "Office 临时锁文件不收录，请选择原文档或使用其他名称",
            );
        }
        if parent.is_empty() {
            parent = field(c, "parentId")?.into()
        }
        let pnode = self.get(&parent)?;
        if pnode["state"] != "ok" || pnode["indexMode"] == "entryOnly" {
            return err("REPAIR_REQUIRED", "请先核对该节点状态或索引模式");
        }
        if matches!(op, "move" | "copy") {
            if self.chain(&parent)?.iter().any(|x| x == &c["nodeId"]) {
                return err("CYCLE", "不能移动或复制到自身或后代");
            }
            self.check_branch_path(&parent)?;
            if op == "move" && !c["beforeId"].is_null() {
                let b = self.get(field(c, "beforeId")?)?;
                if b["parentId"] != parent || b["nodeId"] == c["nodeId"] {
                    return Err(invalid());
                }
            }
        }
        let base = if let Some(dir) = self.container(&parent)? {
            if matches!(op, "move" | "copy" | "trash") {
                self.check_branch_owner(&parent, &dir)?;
                tag.push_str(&key(&dir)?);
            }
            dir
        } else {
            let parent_file = self.path(&parent)?;
            let candidate = parent_file.with_file_name(format!("{}.files", name(&parent_file)?));
            let dir = if matches!(op, "move" | "copy") {
                self.branch_target(field(&pnode, "parentId")?, &candidate, true, None)?
            } else {
                unique(&candidate, true)?
            };
            new_dir = Some(dir.clone());
            dir
        };
        let candidate = base.join(filename);
        let same = src.as_ref() == Some(&candidate)
            && matches!(op, "move" | "attach" | "indexMode" | "trash");
        let to = if same {
            candidate
        } else if matches!(op, "copy" | "move") {
            self.branch_target(&parent, &candidate, allow, None)?
        } else {
            unique(&candidate, allow)?
        };
        if let Some(path) = &src {
            if op == "import" && (to.starts_with(path) || self.root.starts_with(path)) {
                return err("CYCLE", "无法将文件夹导入自身或后代");
            }
            tag.push_str(&stamp(path)?);
            if op == "copy" || (op == "move" && !same && old_parent.as_ref() != Some(&parent)) {
                let node = field(c, "nodeId")?;
                if self.get(node)?["container"].is_string() {
                    let from = self.container(node)?.ok_or_else(invalid)?;
                    self.check_branch_owner(node, &from)?;
                    let dest =
                        self.branch_target(&parent, &base.join(name(&from)?), allow, Some(&to))?;
                    tag.push_str(&stamp(&from)?);
                    paired = Some((from, dest));
                }
            }
        }
        let indexed_target = |owner: &str, path: &Path| -> R<Option<(String, String, String)>> {
            let target_key = name_key(&name(path)?);
            self.db
                .query_row(
                    "SELECT id,name_key,kind FROM nodes WHERE parent_id=?1 AND (name_key=?2 OR container_key=?2)",
                    params![owner, target_key],
                    |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?)),
                )
                .optional()
                .map_err(Into::into)
        };
        if matches!(op, "create" | "import" | "rename" | "move" | "attach") {
            let target_key = name_key(&name(&to)?);
            if let Some((existing, slot, kind)) = indexed_target(&parent, &to)? {
                let same_node = matches!(op, "rename" | "move")
                    && Some(existing.as_str()) == c["nodeId"].as_str()
                    && slot == target_key;
                let attached_directory = op == "attach"
                    && Some(existing.as_str()) == c["directoryId"].as_str()
                    && slot == target_key;
                let restored_import = op == "import"
                    && kind != "directory"
                    && slot == target_key
                    && src.as_ref().is_some_and(|source| {
                        source.is_file() && source.file_name() == to.file_name()
                    });
                if !same_node && !attached_directory && !restored_import {
                    return err(
                        "NAME_CONFLICT",
                        "目标名称已被索引中的其他节点占用，请先核对同名节点",
                    );
                }
            }
        }
        if let Some(dir) = &new_dir {
            if indexed_target(field(&pnode, "parentId")?, dir)?.is_some() {
                return err(
                    "NAME_CONFLICT",
                    "伴生目录名称已被索引中的其他节点占用，请先核对同名节点",
                );
            }
        }
        tag.push_str(&key(&self.path(&parent)?)?);
        let mut branch = None;
        if op == "copy" {
            let source = src.as_ref().ok_or_else(invalid)?;
            let tree = copy::Branch::inspect(
                self, field(c, "nodeId")?, source, paired.as_ref(), &mut tag,
            )?;
            count = Some(tree.descendants());
            branch = Some(tree);
        }
        let mut trash_snapshot = None;
        if op == "trash" {
            let mut starts = vec![src.as_ref().ok_or_else(invalid)?.clone()];
            if let Some((companion, _)) = &paired {
                self.check_branch_owner(field(c, "nodeId")?, companion)?;
                starts.push(companion.clone());
            }
            let (snapshot, actual) = actual_tree(&base, starts)?;
            tag.push_str(&snapshot);
            trash_snapshot = Some(snapshot);
            let ids = self
                .db
                .prepare(&format!("{PRESENT_BRANCH} SELECT id FROM tree"))?
                .query_map([field(c, "nodeId")?], |row| row.get::<_, String>(0))?
                .collect::<rusqlite::Result<Vec<_>>>()?;
            let mut indexed = HashSet::new();
            for uid in ids {
                indexed.insert(self.path(&uid)?);
                if self.get(&uid)?["kind"] != "directory" {
                    if let Some(companion) = self.container(&uid)? {
                        indexed.insert(companion);
                    }
                }
            }
            unindexed = actual
                .into_iter()
                .filter(|path| !indexed.contains(path))
                .map(|path| display(&self.root, &path))
                .collect();
            unindexed.sort();
        }
        let expires = Utc::now() + Duration::minutes(2);
        let mut output = json!({"planId":id(),"revision":self.rev()?,"op":op,"expiresAt":expires.to_rfc3339(),
 "from":src.as_ref().map(|p|display(&self.root,p)),"to":display(&self.root,&to),
 "companionFrom":paired.as_ref().map(|(p,_)|display(&self.root,p)),
 "companionTo":paired.as_ref().map(|(_,p)|display(&self.root,p)).or_else(||new_dir.as_ref().map(|p|display(&self.root,p))),
 "affectedDescendants":count,"unindexedCount":if op=="trash"{json!(unindexed.len())}else{V::Null},"warnings":[]});
        if op == "attach" {
            output["companionFrom"] = json!(src.as_ref().map(|p| display(&self.root, p)));
            output["companionTo"] = output["companionFrom"].clone();
        }
        let plan = Plan {
            input: c.clone(),
            source: src,
            to,
            new_dir,
            paired,
            stamp: tag,
            trash_snapshot,
            unindexed,
            output,
            expires,
        };
        Ok((plan, branch))
    }

    pub fn apply(
        &self,
        plan: &Plan,
        job: &str,
        mut progress: impl FnMut(u64, u64, bool) -> R<()>,
    ) -> R<String> {
        let c = &plan.input;
        let op = field(c, "op")?;
        if op == "trash" {
            return self.apply_trash(plan, job, &mut progress);
        }
        let external = if op == "import" {
            plan.source.clone()
        } else {
            None
        };
        let check = || -> R<Option<copy::Branch>> {
            let (current, branch) = self.plan_branch(c, external.clone())?;
            if current.stamp != plan.stamp
                || current.source != plan.source
                || current.to != plan.to
                || current.paired != plan.paired
                || current.new_dir != plan.new_dir
                || current.output["affectedDescendants"] != plan.output["affectedDescendants"]
            {
                return err("STALE_PLAN", "文件或目录已更改，请重新预览");
            }
            Ok(branch)
        };
        check()?;
        let dest = &plan.to;
        let creating = matches!(op, "create" | "import" | "copy");
        let mut nid = if creating {
            id()
        } else {
            field(c, "nodeId")?.to_string()
        };
        let parent = if matches!(op, "rename" | "attach" | "indexMode") {
            field(&self.get(&nid)?, "parentId")?.to_owned()
        } else {
            field(c, "parentId")?.into()
        };
        let mut staging = staging::Staging::new(&self.root)?;
        let temp = staging.path().join("item");
        let staged_companion = staging.path().join("companion");
        let pair = plan.paired.as_ref().map(|(source, target)| {
            (if op == "copy" { &staged_companion } else { source }, target)
        });
        let mut processed = 0;
        let mut copied = 0;
        let mut manifest = Vec::new();
        let mode = c["indexMode"].as_str().unwrap_or("full");
        if op == "create" {
            create(&temp, &c["draft"])?;
            staging.track(&temp)?;
        }
        if matches!(op, "copy" | "import") {
            let src = plan.source.as_ref().ok_or_else(invalid)?;
            let mut queue = VecDeque::from([(src.clone(), temp.clone())]);
            if op == "copy" {
                if let Some((source, _)) = &plan.paired {
                    queue.push_back((source.clone(), staged_companion.clone()));
                }
            }
            while let Some((s, d)) = queue.pop_front() {
                progress(processed, copied, false)?;
                let before = stamp(&s)?;
                if s.is_dir() {
                    if s.join(".filemind").try_exists()? {
                        return err("FORBIDDEN", "不能嵌套导入 FileMind 项目");
                    }
                    fs::create_dir(&d)?;
                    staging.track(&d)?;
                    for item in fs::read_dir(&s)? {
                        let item = item?;
                        let child = item.path();
                        let n = name(&child)?;
                        if office_owner_name(&n) && item.file_type()?.is_file() {
                            continue;
                        }
                        safe(&n)?;
                        normal(&child)?;
                        queue.push_back((child, d.join(n)));
                    }
                } else {
                    let mut f = crate::platform::open_read(&s)?;
                    if opened_key(&f)? != key(&s)? {
                        return err("SOURCE_CHANGED", "复制时来源已更换");
                    }
                    staging.write_file(&d, |out| {
                        let mut buf = vec![0u8; 262144];
                        loop {
                            let n = f.read(&mut buf)?;
                            if n == 0 {
                                break;
                            }
                            out.write_all(&buf[..n])?;
                            copied += n as u64;
                            progress(processed, copied, false)?;
                        }
                        out.sync_all()?;
                        Ok(())
                    })?;
                }
                processed += 1;
                manifest.push((s, before));
            }
            for (p, v) in manifest {
                if stamp(&p)? != v {
                    return err("SOURCE_CHANGED", "复制时来源发生变化");
                }
            }
        }
        let from = if creating {
            &temp
        } else {
            plan.source.as_ref().ok_or_else(invalid)?
        };
        let source_handle = identity_handle(from)?;
        let companion_handle = pair.map(|(p, _)| identity_handle(p)).transpose()?;
        progress(processed, copied, true)?;
        let branch = check()?;
        if branch.is_some() {
            staging.verify_copy(None)?;
        }
        let existing: Option<String> = if op == "import"
            && plan.source.as_ref().is_some_and(|source| {
                source.is_file() && source.file_name() == dest.file_name()
            })
        {
            self.db.query_row(
                "SELECT id FROM nodes WHERE parent_id=? AND name_key=? AND kind!='directory'",
                params![parent, name_key(&name(dest)?)],
                |row| row.get(0),
            ).optional()?
        } else {
            None
        };
        if let Some(uid) = &existing {
            nid = uid.clone();
        }
        let mut from_key = opened_key(&source_handle)?;
        let mut companion_key = companion_handle.as_ref().map(opened_key).transpose()?;
        let before_move = (from_key.clone(), companion_key.clone());
        let mut log = json!({
            "op":op, "nodeId":nid, "parentId":parent, "to":plan.output["to"],
            "from":if creating{V::Null}else{plan.output["from"].clone()},
            "fromKey":from_key.clone(), "companionKey":companion_key.clone(),
            "companionFrom":plan.output["companionFrom"], "companionTo":plan.output["companionTo"]
        });
        if creating {
            // The draft may still be here if the process exits before publication.
            log["staging"] = json!(name(staging.path())?);
        }
        self.db.execute("INSERT INTO operations(id,phase,steps_json,updated_at) VALUES(?,'prepared',?,datetime('now'))",params![job,log.to_string()])?;
        let mut made = None;
        let mut moved = false;
        let mut second = false;
        let result = (|| -> R<()> {
            if let Some(path) = &plan.new_dir {
                fs::create_dir(path)?;
                made = Some(key(path)?);
            }
            if from != dest {
                if key(from)? != from_key {
                    return err("SOURCE_CHANGED", "移动前对象已变化，请重新核对");
                }
                move_new(from, dest)?;
                moved = true;
                staging.published();
                // Windows can reuse a recently removed name's creation time.
                // Read the post-move key from the very same open object.
                from_key = opened_key(&source_handle)?;
                log["fromKey"] = json!(from_key);
                #[cfg(test)]
                safety_tests::after_publish(dest);
                if key(dest)? != from_key {
                    return err("SOURCE_CHANGED", "移动后对象身份已变化，请核对原位置和目标");
                }
            }
            if let Some((a, b)) = pair {
                if companion_key.as_ref() != Some(&key(a)?) {
                    return err("SOURCE_CHANGED", "移动前伴生目录身份已变化");
                }
                move_new(a, b)?;
                second = true;
                companion_key = companion_handle.as_ref().map(opened_key).transpose()?;
                log["companionKey"] = json!(companion_key);
                if companion_key.as_deref() != Some(key(b)?.as_str()) {
                    return err("SOURCE_CHANGED", "移动后伴生目录身份已变化，请核对原位置和目标");
                }
            }
            self.db.execute(
                "UPDATE operations SET phase='diskApplied',steps_json=? WHERE id=?",
                params![log.to_string(),job],
            )?;
            let t = self.db.unchecked_transaction()?;
            if op == "attach" {
                let directory = field(c, "directoryId")?;
                let (dir_name, dir_key): (String, String) = t.query_row(
                    "SELECT name,name_key FROM nodes WHERE id=?",
                    [directory],
                    |r| Ok((r.get(0)?, r.get(1)?)),
                )?;
                let temporary_key = format!(".filemind-attaching-{directory}");
                t.execute(
                    "UPDATE nodes SET name_key=? WHERE id=?",
                    params![temporary_key, directory],
                )?;
                t.execute(
                    "UPDATE nodes SET container=?1,container_key=?2,container_file_key=?3,version=version+1 WHERE id=?4",
                    params![dir_name, dir_key, key(dest)?, nid],
                )?;
                t.execute(
                    "UPDATE nodes SET parent_id=?1 WHERE parent_id=?2",
                    params![nid, directory],
                )?;
                if self.has_descriptions()? {
                    t.execute("UPDATE directory_descriptions SET node_id=? WHERE node_id=?", params![nid,directory])?;
                }
                t.execute("DELETE FROM nodes WHERE id=?", [directory])?;
            } else {
                if let Some(dir) = &plan.new_dir {
                    let n = name(dir)?;
                    t.execute(
                    "UPDATE nodes SET container=?,container_key=?,container_file_key=? WHERE id=?",
                    params![n, name_key(&n), key(dir)?, parent],
                )?;
                }
                if let Some(tree) = branch {
                    staging.verify_copy(Some(plan))?;
                    tree.insert(self, plan, &nid, &parent)?;
                } else if creating {
                    if let Some(uid) = existing {
                        Scan::reconcile_import(self, &uid, dest)?;
                    } else {
                        add(&t, &nid, &parent, dest, mode)?;
                    }
                    if dest.is_dir() && mode == "full" {
                        let mut q = VecDeque::from([(nid.clone(), dest.clone())]);
                        while let Some((node, path)) = q.pop_front() {
                            for item in fs::read_dir(path)? {
                                let item = item?;
                                let p = item.path();
                                if office_owner_name(&name(&p)?) && item.file_type()?.is_file() {
                                    continue;
                                }
                                normal(&p)?;
                                let child = id();
                                add(&t, &child, &node, &p, "full")?;
                                if p.is_dir() {
                                    q.push_back((child, p))
                                }
                            }
                            t.execute("UPDATE nodes SET scan='complete' WHERE id=?", [node])?;
                        }
                    }
                } else if op == "indexMode" {
                    let mode = field(c, "mode")?;
                    let scan = if mode == "entryOnly" {
                        "excluded"
                    } else {
                        "unscanned"
                    };
                    t.execute(
                        "UPDATE nodes SET index_mode=?,scan=?,version=version+1 WHERE id=?",
                        params![mode, scan, nid],
                    )?;
                } else {
                    let old = self.get(&nid)?;
                    let n = name(dest)?;
                    let pair = plan.paired.as_ref().map(|(_, b)| name(b)).transpose()?;
                    // A handle can report a different creation time after a
                    // move on Windows. Only carry over a description that
                    // matched this same open directory before the move.
                    let directory_keys = if old["kind"] == "directory" {
                        Some((&before_move.0, &from_key))
                    } else {
                        before_move.1.as_ref().zip(companion_key.as_ref())
                    };
                    if let Some((before, after)) = directory_keys.filter(|(a, b)| a != b) {
                        if self.has_descriptions()? {
                            t.execute(
                                "UPDATE directory_descriptions SET directory_key=? WHERE node_id=? AND directory_key=?",
                                params![after, nid, before],
                            )?;
                        }
                    }
                    let mut order: i64 =
                        t.query_row("SELECT sort_key FROM nodes WHERE id=?", [&nid], |r| {
                            r.get(0)
                        })?;
                    if op == "move" {
                        if let Some(b) = c["beforeId"].as_str() {
                            order =
                                t.query_row("SELECT sort_key FROM nodes WHERE id=?", [b], |r| {
                                    r.get(0)
                                })?;
                            t.execute("UPDATE nodes SET sort_key=sort_key+1024 WHERE parent_id=? AND sort_key>=?",params![parent,order])?;
                        } else {
                            order = t.query_row(
                            "SELECT coalesce(max(sort_key),0)+1024 FROM nodes WHERE parent_id=?",
                            [&parent],
                            |r| r.get(0),
                        )?;
                        }
                        if old["parentId"] != parent {
                            t.execute(
                                "UPDATE nodes SET version=version+1 WHERE id=?",
                                [field(&old, "parentId")?],
                            )?;
                        }
                    }
                    t.execute("UPDATE nodes SET name=?,name_key=?,parent_id=?,sort_key=?,container=coalesce(?,container),container_key=coalesce(?,container_key),file_key=?,container_file_key=coalesce(?,container_file_key),version=version+1 WHERE id=?",
 params![n,name_key(&n),parent,order,pair,pair.as_deref().map(name_key),from_key,companion_key,nid])?;
                }
            }
            bump(&t, &parent)?;
            self.finish_operation(job, "committed")?;
            t.commit()?;
            if let ("attach", Some(directory)) = (op, c["directoryId"].as_str()) {
                self.set_expanded(directory, false);
            }
            self.set_expanded(&parent, true);
            Ok(())
        })();
        if let Err(e) = result {
            if creating && moved {
                let _ = self.report_interruption(job, &log);
                return Err(Fault(
                    "REPAIR_REQUIRED",
                    format!(
                        "内容已写入项目内 {}，但操作未完成。请核对磁盘与索引，避免重复操作。原因是{}",
                        display(&self.root, dest),
                        e.1
                    ),
                ));
            }
            let mut ok = true;
            if second {
                if let Some((a, b)) = pair {
                    let unchanged = companion_key
                        .as_ref()
                        .is_some_and(|expected| key(b).ok().as_ref() == Some(expected));
                    ok = unchanged && move_new(b, a).is_ok()
                }
            }
            if moved {
                let unchanged = key(dest).ok().as_ref() == Some(&from_key);
                ok &= unchanged && move_new(dest, from).is_ok();
            }
            if let (Some(expected), Some(path)) = (made, &plan.new_dir) {
                ok &= key(path).ok() == Some(expected) && fs::remove_dir(path).is_ok();
            }
            if !ok {
                let _ = self.report_interruption(job, &log);
                return err("REPAIR_REQUIRED", "磁盘变更未完全撤回，请核对目录");
            }
            self.finish_revert(job)?;
            return Err(e);
        }
        if op == "indexMode" && field(c, "mode")? != "entryOnly" {
            let full = field(c, "mode")? == "full";
            let scanned = (|| -> R<()> {
                let mut scan = Scan::start(self, &nid)?;
                while !scan.done() {
                    scan.batch(self, !full, |_| Ok(()))?;
                    if !full {
                        break;
                    }
                }
                Ok(())
            })();
            if let Err(error) = scanned {
                // The mode transaction is already complete. The scan status
                // records the remaining work independently.
                return Err(Fault(
                    "REPAIR_REQUIRED",
                    format!(
                        "索引模式已更新，后续扫描未完成。请重新核对该目录。原因是{}",
                        error.1
                    ),
                ));
            }
        }
        Ok(nid)
    }

    pub fn recycle_dir(&self) -> R<PathBuf> {
        let dir = self.root.join(".filemind-recycle");
        if !normal(&dir)?.is_dir() || fs::canonicalize(&dir)? != dir {
            return err("TRASH_UNAVAILABLE", "项目回收站目录不可用");
        }
        Ok(dir)
    }

    fn local_recycle(&self, item: &Path, base: &Path, job: &str, grouped: bool) -> R<()> {
        // job is generated by the service, never a path supplied by the UI.
        uuid::Uuid::parse_str(job).map_err(|_| invalid())?;
        let bin = self.root.join(".filemind-recycle");
        match fs::create_dir(&bin) {
            Err(e) if e.kind() != std::io::ErrorKind::AlreadyExists => return Err(e.into()),
            _ => {}
        }
        let bucket = self.recycle_dir()?.join(job);
        fs::create_dir(&bucket)?;
        let relative = base.strip_prefix(&self.root).map_err(|_| invalid())?;
        let mut parent = bucket.clone();
        for part in relative.iter() {
            parent.push(part);
            fs::create_dir(&parent)?;
        }
        if fs::canonicalize(&parent)? != parent || self.recycle_dir()? != bin {
            return err("OUTSIDE_ROOT", "项目回收站路径发生变化");
        }
        // A paired document and companion are already together in a directory.
        // Preserve their original names, with no second copy of file contents.
        let dest = if grouped {
            parent.join("分支")
        } else {
            parent.join(name(item)?)
        };
        move_new(item, &dest)
    }

    fn apply_trash(
        &self,
        plan: &Plan,
        job: &str,
        progress: &mut dyn FnMut(u64, u64, bool) -> R<()>,
    ) -> R<String> {
        self.trash_with(plan, job, progress, recycle)
    }

    fn trash_with(
        &self,
        plan: &Plan,
        job: &str,
        progress: &mut dyn FnMut(u64, u64, bool) -> R<()>,
        send_to_bin: impl FnOnce(&Path) -> R<()>,
    ) -> R<String> {
        uuid::Uuid::parse_str(job).map_err(|_| invalid())?;
        let c = &plan.input;
        let uid = field(c, "nodeId")?.to_string();
        let old = self.get(&uid)?;
        let parent = field(&old, "parentId")?.to_string();
        let total = old["childCount"].as_u64().unwrap_or(0) + plan.unindexed.len() as u64 + 1;
        let base = self.container(&parent)?.ok_or_else(invalid)?;
        let original = plan.source.as_ref().ok_or_else(invalid)?;
        let grouped = plan.paired.is_some();
        let mut log = json!({
            "op":"trash", "nodeId":uid, "from":plan.output["from"],
            "companionFrom":plan.output["companionFrom"], "fromKey":key(original)?,
            "companionKey":plan.paired.as_ref().map(|(a,_)|key(a)).transpose()?,
            "baseKey":key(&base)?
        });
        progress(total, 0, true)?;
        let current = self.plan(c, None)?;
        if current.stamp != plan.stamp
            || current.unindexed != plan.unindexed
            || current.source != plan.source
            || current.paired != plan.paired
        {
            return err("STALE_PLAN", "待删除内容已改变，请重新核对完整清单");
        }
        self.db.execute(
            "INSERT INTO operations(id,phase,steps_json,updated_at) VALUES(?,'prepared',?,datetime('now'))",
            params![job, log.to_string()],
        )?;
        let stage = if grouped {
            base.join(format!(".filemind-trash-{job}"))
        } else {
            original.clone()
        };
        let recycled = (|| -> R<()> {
            let expected = if let Some((companion, _)) = &plan.paired {
                fs::create_dir(&stage)?;
                log["stageKey"] = json!(key(&stage)?);
                self.db.execute("UPDATE operations SET steps_json=? WHERE id=?", params![log.to_string(),job])?;
                let expected = field(&log, "stageKey")?;
                let sources = [(original, "fromKey"), (companion, "companionKey")];
                for (source, attr) in sources {
                    if key(&stage)? != expected || key(source)? != field(&log, attr)? {
                        return err("SOURCE_CHANGED", "回收前对象已改变");
                    }
                    move_new(source, &stage.join(name(source)?))?;
                }
                for (source, attr) in sources {
                    if key(&stage.join(name(source)?))? != field(&log, attr)? {
                        return err("SOURCE_CHANGED", "暂存对象已改变");
                    }
                }
                if fs::read_dir(&stage)?.count() != sources.len() {
                    return err("SOURCE_CHANGED", "暂存目录中出现其他内容");
                }
                expected
            } else {
                field(&log, "fromKey")?
            };
            if key(&stage)? != expected {
                return err("SOURCE_CHANGED", "回收前对象已改变");
            }
            send_to_bin(&stage).or_else(|error| {
                if error.0 != "TRASH_UNAVAILABLE"
                    || c["allowProjectBin"] != true
                    || key(&stage).ok().as_deref() != Some(expected)
                {
                    return Err(error);
                }
                // A failed shell call may have taken time. Re-check the
                // entire selection before moving it to the project bin.
                let (parent, members) = if grouped {
                    let entries = fs::read_dir(&stage)?
                        .map(|e| e.map(|v| v.path()))
                        .collect::<std::io::Result<Vec<_>>>()?;
                    (&stage, entries)
                } else {
                    (&base, vec![stage.clone()])
                };
                let (snapshot, _) = actual_tree(parent, members)?;
                if Some(snapshot) != plan.trash_snapshot {
                    return err("SOURCE_CHANGED", "回收期间内容已变化，已停止转入项目回收站");
                }
                self.local_recycle(&stage, &base, job, grouped)
            })
        })();
        if let Err(error) = recycled {
            if self.restore_trash(job, &log).is_ok() {
                self.finish_revert(job)?;
                return Err(error);
            }
            let _ = self.report_interruption(job, &log);
            return if self.original_in_place(&log).is_ok() {
                err("REPAIR_REQUIRED", "原件已在原位置，暂存目录仍需核对。请在「目录状态」中查看位置")
            } else {
                err("REPAIR_REQUIRED", "回收未能安全撤回，请在「目录状态」中查看原件和暂存位置")
            };
        }
        let result = (|| -> R<()> {
            self.db.execute("UPDATE operations SET phase='diskApplied' WHERE id=?", [job])?;
            let t = self.db.unchecked_transaction()?;
            let pending = t
                .prepare("WITH RECURSIVE tree(id,parent_id) AS (SELECT id,parent_id FROM nodes WHERE id=?1 UNION SELECT n.id,n.parent_id FROM nodes n JOIN tree ON n.parent_id=tree.id) SELECT id,parent_id FROM tree")?
                .query_map([&uid], |row| Ok((row.get::<_, String>(0)?, row.get::<_, Option<String>>(1)?)))?
                .collect::<rusqlite::Result<Vec<_>>>()?;
            let members = pending
                .iter()
                .map(|(id, _)| id.clone())
                .collect::<HashSet<_>>();
            let mut child_counts = HashMap::<String, usize>::new();
            for (_, parent) in &pending {
                if let Some(parent) = parent.as_ref().filter(|parent| members.contains(*parent)) {
                    *child_counts.entry(parent.clone()).or_default() += 1;
                }
            }
            let mut leaves = pending
                .iter()
                .filter(|(id, _)| !child_counts.contains_key(id))
                .map(|(id, _)| id.clone())
                .collect::<VecDeque<_>>();
            let parents = pending.iter().cloned().collect::<HashMap<_, _>>();
            let described = self.has_descriptions()?;
            let mut removed = 0;
            while let Some(id) = leaves.pop_front() {
                if described {
                    t.prepare_cached("DELETE FROM directory_descriptions WHERE node_id=?")?.execute([&id])?;
                }
                t.execute("DELETE FROM issues WHERE node_id=?", [&id])?;
                t.execute("DELETE FROM nodes WHERE id=?", [&id])?;
                removed += 1;
                if let Some(Some(parent)) = parents.get(&id) {
                    if let Some(count) = child_counts.get_mut(parent) {
                        *count -= 1;
                        if *count == 0 {
                            leaves.push_back(parent.clone());
                        }
                    }
                }
            }
            if removed != pending.len() {
                return err("CYCLE", "索引包含循环关系，已停止删除");
            }
            bump(&t, &parent)?;
            self.finish_operation(job, "committed")?;
            t.commit()?;
            for (id, _) in pending {
                self.set_expanded(&id, false);
            }
            Ok(())
        })();
        if let Err(error) = result {
            log["recycled"] = json!(true);
            let _ = self.report_interruption(job, &log);
            return Err(Fault(
                "REPAIR_REQUIRED",
                format!("目标已回收，但索引更新失败：{}", error.1),
            ));
        }
        Ok(parent)
    }
}
use crate::platform::move_new;

#[cfg(test)]
mod tests {
    use super::*;

    struct Fixture {
        _temp: tempfile::TempDir,
        root: PathBuf,
        project: Project,
    }
    fn fixture() -> Fixture {
        let base = std::env::current_dir()
            .unwrap()
            .join("target")
            .join("filemind-tests");
        fs::create_dir_all(&base).unwrap();
        let temp = tempfile::Builder::new()
            .prefix("case-")
            .tempdir_in(base)
            .unwrap();
        let root = temp.path().join("毕业设计");
        fs::create_dir(&root).unwrap();
        let project = Project::open(&root, true).unwrap();
        Fixture {
            _temp: temp,
            root,
            project,
        }
    }
    fn change(project: &Project, value: V) -> String {
        let plan = project.plan(&value, None).unwrap();
        project.apply(&plan, &id(), |_, _, _| Ok(())).unwrap()
    }
    fn create(project: &Project, parent: &str, draft: V) -> String {
        change(
            project,
            json!({"op":"create","parentId":parent,"draft":draft,"conflict":"fail"}),
        )
    }

    #[test]
    fn create_text_writes_body_newlines_and_empty_body() {
        let fixture = fixture();
        let p = &fixture.project;
        let body = "第一行：中文与 🦀\r\n第二行\n第三行，尾部保留\r\n";
        let input = json!({"op":"create","parentId":p.rid,"draft":{"kind":"text","title":"带正文","text":body},"conflict":"fail"});
        let plan = p.plan(&input, None).unwrap();
        assert!(!plan.to.try_exists().unwrap());
        let with_body = p.apply(&plan, &id(), |_, _, _| Ok(())).unwrap();
        let body_path = p.path(&with_body).unwrap();
        assert_eq!(body_path.file_name().unwrap().to_str().unwrap(), "带正文.txt");
        assert_eq!(fs::read(&body_path).unwrap(), body.as_bytes());
        assert_eq!(read(&body_path).unwrap().0["content"]["text"], body);

        let legacy = create(p, &p.rid, json!({"kind":"text","title":"旧调用"}));
        assert_eq!(fs::read(p.path(&legacy).unwrap()).unwrap(), b"");
        let empty = create(p, &p.rid, json!({"kind":"text","title":"空正文","text":""}));
        let empty_path = p.path(&empty).unwrap();
        assert_eq!(fs::read(&empty_path).unwrap(), b"");
        assert_eq!(read(&empty_path).unwrap().0["content"]["text"], "");

        let staging = tempfile::Builder::new()
            .prefix(".filemind-stage-test-")
            .tempdir_in(&fixture.root)
            .unwrap();
        let staged_item = staging.path().join("item");
        crate::disk::create(
            &staged_item,
            &json!({"kind":"text","title":"暂存","text":body}),
        )
        .unwrap();
        assert_eq!(fs::read(&staged_item).unwrap(), body.as_bytes());
        drop(staging);

        let leftover = fs::read_dir(&fixture.root)
            .unwrap()
            .map(|entry| entry.unwrap().file_name().to_string_lossy().into_owned())
            .filter(|name| name.starts_with(".filemind-stage-"))
            .collect::<Vec<_>>();
        assert!(leftover.is_empty(), "{leftover:?}");
    }

    #[test]
    fn create_text_validates_utf8_limit_and_rejects_text_on_other_kinds() {
        let fixture = fixture();
        let p = &fixture.project;

        let exact = format!("{}{}", "中".repeat(699_050), "ab");
        assert_eq!(exact.len(), 2097152);
        let exact_plan = p
            .plan(
                &json!({"op":"create","parentId":p.rid,"draft":{"kind":"text","title":"上限正文","text":exact},"conflict":"fail"}),
                None,
            )
            .unwrap();
        p.apply(&exact_plan, &id(), |_, _, _| Ok(())).unwrap();
        assert_eq!(fs::read(&exact_plan.to).unwrap(), exact.as_bytes());

        let over = format!("{exact}c");
        let over_input = json!({"op":"create","parentId":p.rid,"draft":{"kind":"text","title":"超限正文","text":over},"conflict":"fail"});
        assert!(matches!(
            p.plan(&over_input, None),
            Err(Fault("UNSUPPORTED_CONTENT", _))
        ));
        let over_direct = fixture.root.join("超限直写.txt");
        assert!(matches!(
            crate::disk::create(
                &over_direct,
                &json!({"kind":"text","title":"超限正文","text":over}),
            ),
            Err(Fault("UNSUPPORTED_CONTENT", _))
        ));
        assert!(!over_direct.exists());

        for draft in [
            json!({"kind":"text","title":"空值正文","text":null}),
            json!({"kind":"text","title":"数字正文","text":1}),
            json!({"kind":"directory","title":"目录带正文","text":"x"}),
            json!({"kind":"directory","title":"目录带空正文","text":null}),
            json!({"kind":"url","title":"网址带正文","url":"https://example.com","text":"x"}),
            json!({"kind":"docx","title":"文档带正文","text":"x"}),
            json!({"kind":"xlsx","title":"表格带正文","text":"x"}),
            json!({"kind":"pptx","title":"演示带正文","text":"x"}),
        ] {
            let input = json!({"op":"create","parentId":p.rid,"draft":draft.clone(),"conflict":"fail"});
            assert!(matches!(
                p.plan(&input, None),
                Err(Fault("INVALID_ARGUMENT", _))
            ));
            let target = fixture.root.join(format!("未落盘-{}", id()));
            assert!(matches!(
                crate::disk::create(&target, &draft),
                Err(Fault("INVALID_ARGUMENT", _))
            ));
            assert!(!target.exists());
        }
    }

    #[test]
    fn text_save_checks_external_changes_before_persisting() {
        let fixture = fixture();
        let p = &fixture.project;
        let note = create(p, &p.rid, json!({"kind":"text","title":"冲突保护","text":"初始正文"}));
        let path = p.path(&note).unwrap();
        let loaded = read(&path).unwrap().0;
        let local_draft = json!({"kind":"text","text":"本地未保存草稿"});

        fs::write(&path, "外部原地修改").unwrap();
        let in_place = p.write_content(
            &note,
            &json!({
                "expectedVersion": p.get(&note).unwrap()["version"],
                "contentVersion": loaded["contentVersion"],
                "content": local_draft.clone(),
            }),
        );
        assert!(matches!(in_place, Err(Fault("CONTENT_CHANGED", _))));
        assert_eq!(fs::read_to_string(&path).unwrap(), "外部原地修改");

        let external_version = read(&path).unwrap().0["contentVersion"].clone();
        let wrong_kind = crate::disk::save(
            &path,
            &json!({"contentVersion":external_version,"content":{"kind":"url","url":"https://example.com"}}),
        );
        assert!(matches!(wrong_kind, Err(Fault("INVALID_ARGUMENT", _))));

        let token_before_replace = read(&path).unwrap().0["contentVersion"].clone();
        let replacement = fixture.root.join("外部替换.tmp");
        fs::write(&replacement, "外部替换内容").unwrap();
        fs::rename(&replacement, &path).unwrap();
        let replaced = crate::disk::save(
            &path,
            &json!({"contentVersion":token_before_replace,"content":local_draft.clone()}),
        );
        assert!(matches!(replaced, Err(Fault("CONTENT_CHANGED", _))));
        assert_eq!(fs::read_to_string(&path).unwrap(), "外部替换内容");

        let node_version = p.get(&note).unwrap()["version"].clone();
        let via_project = p.write_content(
            &note,
            &json!({"expectedVersion":node_version,"contentVersion":token_before_replace,"content":local_draft}),
        );
        assert!(matches!(via_project, Err(Fault("SOURCE_CHANGED", _))));
        assert_eq!(fs::read_to_string(&path).unwrap(), "外部替换内容");
    }

    #[test]
    fn folder_import_skips_office_owner_files_without_touching_source() {
        let fixture = fixture();
        let p = &fixture.project;
        let src = fixture._temp.path().join("资料");
        fs::create_dir(&src).unwrap();
        fs::write(src.join("报告.docx"), b"report").unwrap();
        fs::write(src.join("~$报告.docx"), b"lock").unwrap();
        fs::create_dir(src.join("~$目录.xlsx")).unwrap();
        let change = json!({"op":"import","conflict":"fail","indexMode":"full","parentId":p.rid});
        assert!(matches!(
            p.plan(&change, Some(src.join("~$报告.docx"))),
            Err(Fault("INVALID_ARGUMENT", _))
        ));
        let plan = p.plan(&change, Some(src.clone())).unwrap();
        p.apply(&plan, &id(), |_, _, _| Ok(())).unwrap();
        let dest = fixture.root.join("资料");
        assert_eq!(fs::read(src.join("~$报告.docx")).unwrap(), b"lock");
        assert!(!dest.join("~$报告.docx").exists());
        assert_eq!(fs::read(dest.join("报告.docx")).unwrap(), b"report");
        assert!(dest.join("~$目录.xlsx").is_dir());
        let count: i64 =
            p.db.query_row("SELECT count(*) FROM nodes", [], |r| r.get(0))
                .unwrap();
        assert_eq!(count, 4);
    }

    #[test]
    fn file_children_use_a_persistent_companion() {
        let fixture = fixture();
        let p = &fixture.project;
        let folder = create(p, &p.rid, json!({"kind":"directory","title":"核心代码"}));
        let link = create(
            p,
            &folder,
            json!({"kind":"url","title":"参考资料","url":"https://example.com/docs"}),
        );
        let note = create(p, &link, json!({"kind":"text","title":"阅读笔记"}));
        let link_view = p.get(&link).unwrap();
        let companion = link_view["container"].as_str().unwrap();
        assert!(companion.ends_with(".files"));
        assert!(p
            .path(&note)
            .unwrap()
            .ends_with(format!("{companion}/阅读笔记.txt")));
        let old = read(&p.path(&note).unwrap()).unwrap().0;
        p.write_content(
            &note,
            &json!({"expectedVersion":p.get(&note).unwrap()["version"],"contentVersion":old["contentVersion"],"content":{"kind":"text","text":"离线路径验证"}}),
        )
        .unwrap();
        drop(fixture.project);
        let reopened = Project::open(&fixture.root, false).unwrap();
        assert_eq!(reopened.get(&link).unwrap()["container"], companion);
        assert_eq!(
            read(&reopened.path(&note).unwrap()).unwrap().0["content"]["text"],
            "离线路径验证"
        );
    }

    #[test]
    fn attach_preserves_disk_locations_and_child_identity() {
        let fixture = fixture();
        let p = &fixture.project;
        let link = create(
            p,
            &p.rid,
            json!({"kind":"url","title":"参考资料","url":"https://example.com"}),
        );
        let directory = create(p, &p.rid, json!({"kind":"directory","title":"摘录"}));
        let note = create(p, &directory, json!({"kind":"text","title":"阅读笔记"}));
        let before = p.path(&note).unwrap();
        change(
            p,
            json!({"op":"attach","nodeId":link,"directoryId":directory}),
        );
        assert_eq!(p.get(&link).unwrap()["container"], "摘录");
        assert_eq!(p.get(&note).unwrap()["parentId"], link);
        assert_eq!(p.path(&note).unwrap(), before);
        assert!(p.get(&directory).is_err());
        assert!(before.exists());
    }

    #[test]
    fn moving_a_file_also_moves_its_companion_and_rejects_cycles() {
        let fixture = fixture();
        let p = &fixture.project;
        let report = create(p, &p.rid, json!({"kind":"text","title":"需求分析"}));
        let note = create(p, &report, json!({"kind":"text","title":"注释"}));
        let target = create(p, &p.rid, json!({"kind":"directory","title":"归档"}));
        change(
            p,
            json!({"op":"move","nodeId":report,"parentId":target,"beforeId":null,"conflict":"fail"}),
        );
        assert!(p
            .path(&report)
            .unwrap()
            .starts_with(p.path(&target).unwrap()));
        assert!(p.path(&note).unwrap().exists());
        let cycle = p.plan(
            &json!({"op":"move","nodeId":target,"parentId":note,"beforeId":null,"conflict":"fail"}),
            None,
        );
        assert!(cycle.is_err());
    }

    #[test]
    fn external_rename_keeps_node_identity_and_custom_title() {
        let fixture = fixture();
        let p = &fixture.project;
        let text = create(p, &p.rid, json!({"kind":"text","title":"原始标题"}));
        p.db.execute(
            "UPDATE nodes SET custom_title='自定义标题' WHERE id=?",
            [&text],
        )
        .unwrap();
        fs::rename(
            p.path(&text).unwrap(),
            p.path(&p.rid).unwrap().join("外部名称.txt"),
        )
        .unwrap();
        Scan::start(p, &p.rid)
            .unwrap()
            .batch(p, true, |_| Ok(()))
            .unwrap();
        let changed = p.get(&text).unwrap();
        assert_eq!(changed["name"], "外部名称.txt");
        assert_eq!(changed["title"], "自定义标题");
    }

    #[test]
    fn copied_pdf_recovers_the_original_branch_and_legacy_replacement_warning() {
        let Fixture { _temp, root, project: p } = fixture();
        let pdf = root.join("高数.pdf");
        fs::write(&pdf, b"original").unwrap();
        Scan::start(&p, &p.rid).unwrap().batch(&p, false, |_| Ok(())).unwrap();
        let uid: String = p.db.query_row(
            "SELECT id FROM nodes WHERE name='高数.pdf'", [], |r| r.get(0),
        ).unwrap();
        let child = create(&p, &uid, json!({"kind":"text","title":"章节笔记"}));
        let note = p.path(&child).unwrap();
        let companion = p.container(&uid).unwrap().unwrap();
        p.db.execute("UPDATE nodes SET custom_title='数学教材' WHERE id=?", [&uid]).unwrap();
        let source = _temp.path().join("source.pdf");
        fs::write(&source, b"new copy").unwrap();
        let watch = || {
            let mut scan = Scan::changes(&p, &HashSet::from([p.root.clone()])).unwrap();
            while !scan.done() {
                scan.batch(&p, false, |_| Ok(())).unwrap();
            }
        };
        fs::remove_file(&pdf).unwrap();
        watch();
        assert_eq!(p.get(&uid).unwrap()["state"], "missing");
        fs::copy(&source, &pdf).unwrap();
        watch();
        let check = |p: &Project| {
            let node = p.get(&uid).unwrap();
            assert_eq!(node["state"], "ok");
            assert_eq!(node["title"], "数学教材");
            assert_eq!(node["childCount"], 1);
            assert_eq!(p.get(&child).unwrap()["parentId"], uid);
            assert_eq!(p.container(&uid).unwrap().unwrap(), companion);
            assert_eq!(p.path(&child).unwrap(), note);
            assert_eq!(fs::read(p.path(&uid).unwrap()).unwrap(), b"new copy");
            assert_eq!(p.db.query_row("SELECT count(*) FROM issues", [], |r| r.get::<_,i64>(0)).unwrap(), 0);
        };
        check(&p);
        let revision = p.rev().unwrap();
        watch();
        assert_eq!(p.rev().unwrap(), revision);

        // The in-app import must also reuse the branch, without overwriting
        // an existing file if the user imports a second time.
        fs::remove_file(&pdf).unwrap();
        watch();
        let input = json!({"op":"import","parentId":p.rid,"indexMode":"full","conflict":"fail"});
        let same_name = _temp.path().join("高数.pdf");
        fs::copy(&source, &same_name).unwrap();
        let plan = p.plan(&input, Some(same_name.clone())).unwrap();
        assert_eq!(p.apply(&plan, &id(), |_, _, _| Ok(())).unwrap(), uid);
        check(&p);
        assert!(matches!(p.plan(&input, Some(same_name)), Err(Fault("NAME_CONFLICT", _))));

        // Existing installations may already have stored the old, conflicting key.
        p.db.execute("UPDATE nodes SET file_key='old-file',state='conflict' WHERE id=?", [&uid]).unwrap();
        p.db.execute("INSERT INTO issues(id,node_id,part,reason,message,paths_json)
            VALUES('old-alert',?,'self','replaced','身份已变化','[]')", [&uid]).unwrap();
        drop(p);
        let (reopened, mut scan) = Project::open_with_scan(&root, false).unwrap();
        while !scan.done() {
            scan.batch(&reopened, false, |_| Ok(())).unwrap();
        }
        check(&reopened);
    }

    #[test]
    fn file_replacement_keeps_node_title_and_companion_on_refresh_and_immediate_open() {
        let fixture = fixture();
        let p = &fixture.project;
        for kind in ["docx", "xlsx", "pptx", "text"] {
            let uid = create(p, &p.rid, json!({"kind":kind,"title":"业务报表"}));
            let child = create(p, &uid, json!({"kind":"text","title":"注释"}));
            let note = p.path(&child).unwrap();
            p.db.execute(
                "UPDATE nodes SET custom_title='保留此标题' WHERE id=?",
                [&uid],
            )
            .unwrap();
            let path = p.path(&uid).unwrap();
            let old_trash = p.plan(&json!({"op":"trash","nodeId":uid}), None).unwrap();
            for method in ["open", "refresh", "watch"] {
                let replacement = fixture.root.join("saving.tmp");
                fs::write(&replacement, method).unwrap();
                fs::rename(&replacement, &path).unwrap();
                assert!(matches!(p.path(&uid), Err(Fault("SOURCE_CHANGED", _))));
                match method {
                    "open" => assert_eq!(p.open_path(&uid).unwrap(), path),
                    "refresh" => {
                        Scan::refresh(p, &uid)
                            .unwrap()
                            .batch(p, false, |_| Ok(()))
                            .unwrap();
                    }
                    _ => {
                        Scan::changes(p, &HashSet::from([p.root.clone()]))
                            .unwrap()
                            .batch(p, false, |_| Ok(()))
                            .unwrap();
                    }
                }
                assert_eq!(fs::read_to_string(p.path(&uid).unwrap()).unwrap(), method);
                assert_eq!(p.get(&uid).unwrap()["title"], "保留此标题");
                assert_eq!(p.get(&uid).unwrap()["state"], "ok");
                assert_eq!(p.path(&child).unwrap(), note);
            }
            assert!(matches!(
                p.apply(&old_trash, &id(), |_, _, _| Ok(())),
                Err(Fault("STALE_PLAN", _))
            ));
            assert!(path.exists());
        }
    }

    #[test]
    fn recycle_keeps_companions_and_removes_index_entries() {
        let fixture = fixture();
        let p = &fixture.project;
        let doc = create(p, &p.rid, json!({"kind":"docx","title":"回收测试"}));
        let note = create(p, &doc, json!({"kind":"text","title":"注释"}));
        let original = p.path(&doc).unwrap();
        let child = p.path(&note).unwrap();
        let plan = p
            .plan(
                &json!({"op":"trash","nodeId":doc,"allowProjectBin":true}),
                None,
            )
            .unwrap();
        let job = id();
        p.apply(&plan, &job, |_, _, _| Ok(())).unwrap();
        assert!(!original.exists() && !child.exists());
        assert!(p.get(&doc).is_err() && p.get(&note).is_err());
        if let Ok(bin) = p.recycle_dir() {
            let bundle = bin.join(job).join("分支");
            assert!(bundle.join("回收测试.docx").is_file());
            assert!(bundle.join("回收测试.docx.files/注释.txt").is_file());
        }
        Scan::start(p, &p.rid)
            .unwrap()
            .batch(p, true, |_| Ok(()))
            .unwrap();
        assert_eq!(p.get(&p.rid).unwrap()["childCount"], 0);
    }

    #[test]
    fn trash_preview_lists_unindexed_files_and_detects_late_changes() {
        let fixture = fixture();
        let p = &fixture.project;
        let folder = create(p, &p.rid, json!({"kind":"directory","title":"待删除"}));
        create(p, &folder, json!({"kind":"text","title":"已收录"}));
        let external = p.path(&folder).unwrap().join("尚未收录.txt");
        fs::write(&external, "保留核对").unwrap();
        let input = json!({"op":"trash","nodeId":folder});
        let plan = p.plan(&input, None).unwrap();
        assert_eq!(plan.unindexed.len(), 1);
        assert_eq!(plan.output["unindexedCount"], 1);
        fs::write(&external, "确认后又发生变化").unwrap();
        assert!(p.apply(&plan, &id(), |_, _, _| Ok(())).is_err());
        assert!(external.exists());
        assert!(p.get(&folder).is_ok());
    }
}
