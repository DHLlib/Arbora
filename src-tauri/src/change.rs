use crate::{disk::*, project::*};
use chrono::{DateTime, Duration, Utc};
use rusqlite::params;
use serde_json::{json, Value as V};
use std::{
    collections::{HashMap, HashSet, VecDeque},
    fs,
    io::{Read, Write},
    path::{Path, PathBuf},
};

#[derive(Clone)]
pub struct Plan {
    pub input: V,
    pub source: Option<PathBuf>,
    pub to: PathBuf,
    pub new_dir: Option<PathBuf>,
    pub paired: Option<(PathBuf, PathBuf)>,
    pub stamp: String,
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
                    return err("FORBIDDEN", "分支中包含另一个 FileMind 项目，已停止删除");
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
        let op = field(c, "op")?;
        let mut new_dir = None;
        let allow = if matches!(op, "create" | "import" | "rename" | "move") {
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
                let t = field(d, "title")?.trim();
                safe(t)?;
                let ext = match field(d, "kind")? {
                    "directory" => "",
                    "text" => ".txt",
                    "url" => {
                        url(field(d, "url")?)?;
                        ".url"
                    }
                    "docx" => ".docx",
                    "xlsx" => ".xlsx",
                    "pptx" => ".pptx",
                    _ => return Err(invalid()),
                };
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
            "rename" | "move" | "attach" | "indexMode" | "trash" => {
                let node = field(c, "nodeId")?;
                let old = self.get(node)?;
                if node == self.rid {
                    return err("FORBIDDEN", "根目录不能执行此操作");
                }
                let old_id = field(&old, "parentId")?.to_string();
                if op != "move" {
                    parent = old_id.clone();
                }
                old_parent = Some(old_id);
                let p = self.path(node)?;
                let n = if op == "attach" {
                    if old["kind"] == "directory" || old["container"].is_string() {
                        return err("INVALID_ARGUMENT", "只能为尚无伴生目录的文件建立关联");
                    }
                    let directory = field(c, "directoryId")?;
                    let d = self.get(directory)?;
                    if d["kind"] != "directory" || d["parentId"] != old["parentId"] {
                        return err("INVALID_ARGUMENT", "只能选择同级的普通目录");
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
                    match c["title"]["titleMode"].as_str() {
                        Some("auto") => {}
                        Some("custom") => {
                            field(&c["title"], "title")?;
                        }
                        _ => return Err(invalid()),
                    }
                    n.to_string()
                } else if op == "move" {
                    name(&p)?
                } else {
                    return Err(invalid());
                };
                if op != "attach" {
                    src = Some(p);
                }
                if matches!(op, "rename" | "move" | "trash") {
                    tag.push_str(&old["version"].to_string());
                    count=Some(self.db.query_row("WITH RECURSIVE tree(id) AS (SELECT ?1 UNION SELECT n.id FROM nodes n JOIN tree ON n.parent_id=tree.id) SELECT count(*)-1 FROM tree",[node],|r|r.get::<_,i64>(0))?);
                }
                n
            }
            _ => return err("FORBIDDEN", "当前开发版本尚未开放此操作"),
        };
        safe(&filename)?;
        if parent.is_empty() {
            parent = field(c, "parentId")?.into()
        }
        let pnode = self.get(&parent)?;
        if pnode["state"] != "ok" || pnode["indexMode"] == "entryOnly" {
            return err("REPAIR_REQUIRED", "请先核对该节点状态或索引模式");
        }
        if op == "move" {
            if self.chain(&parent)?.iter().any(|x| x == &c["nodeId"]) {
                return err("CYCLE", "不能移动到自身或后代");
            }
            if !c["beforeId"].is_null() {
                let b = self.get(field(c, "beforeId")?)?;
                if b["parentId"] != parent || b["nodeId"] == c["nodeId"] {
                    return Err(invalid());
                }
            }
        }
        let base = if let Some(dir) = self.container(&parent)? {
            dir
        } else {
            let parent_file = self.path(&parent)?;
            let dir = unique(
                &parent_file.with_file_name(format!("{}.files", name(&parent_file)?)),
                true,
            )?;
            new_dir = Some(dir.clone());
            dir
        };
        let candidate = base.join(filename);
        let same = src.as_ref() == Some(&candidate)
            && matches!(op, "move" | "attach" | "indexMode" | "trash");
        let to = if same {
            candidate
        } else {
            unique(&candidate, allow)?
        };
        if let Some(path) = &src {
            if op == "import" && (to.starts_with(path) || self.root.starts_with(path)) {
                return err("CYCLE", "无法将文件夹导入自身或后代");
            }
            tag.push_str(&stamp(path)?);
            if op == "move" && !same && old_parent.as_ref() != Some(&parent) {
                let node = field(c, "nodeId")?;
                if self.get(node)?["container"].is_string() {
                    let from = self.container(node)?.ok_or_else(invalid)?;
                    let dest = unique(&base.join(name(&from)?), true)?;
                    tag.push_str(&stamp(&from)?);
                    paired = Some((from, dest));
                }
            }
        }
        tag.push_str(&key(&self.path(&parent)?)?);
        if op == "trash" {
            let mut starts = vec![src.as_ref().ok_or_else(invalid)?.clone()];
            if let Some((companion, _)) = &paired {
                starts.push(companion.clone());
            }
            let (snapshot, actual) = actual_tree(&self.root, starts)?;
            tag.push_str(&snapshot);
            let ids = self
                .db
                .prepare("WITH RECURSIVE tree(id) AS (SELECT ?1 UNION SELECT n.id FROM nodes n JOIN tree ON n.parent_id=tree.id) SELECT id FROM tree")?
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
        Ok(Plan {
            input: c.clone(),
            source: src,
            to,
            new_dir,
            paired,
            stamp: tag,
            unindexed,
            output,
            expires,
        })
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
        let check = || -> R<()> {
            let current = self.plan(c, external.clone())?;
            if current.stamp != plan.stamp
                || current.to != plan.to
                || current.paired != plan.paired
                || current.new_dir != plan.new_dir
                || current.output["affectedDescendants"] != plan.output["affectedDescendants"]
            {
                return err("STALE_PLAN", "文件或目录已更改，请重新预览");
            }
            Ok(())
        };
        check()?;
        let dest = &plan.to;
        let creating = matches!(op, "create" | "import");
        let nid = if creating {
            id()
        } else {
            field(c, "nodeId")?.to_string()
        };
        let parent = if matches!(op, "rename" | "attach" | "indexMode") {
            field(&self.get(&nid)?, "parentId")?.to_owned()
        } else {
            field(c, "parentId")?.into()
        };
        let staging = tempfile::Builder::new()
            .prefix(".filemind-stage-")
            .tempdir_in(&self.root)?;
        let temp = staging.path().join("item");
        let mut processed = 0;
        let mut copied = 0;
        let mut manifest = Vec::new();
        let mode = c["indexMode"].as_str().unwrap_or("full");
        if op == "create" {
            create(&temp, &c["draft"])?;
        }
        if let Some(src) = &external {
            let mut queue = VecDeque::from([(src.clone(), temp.clone())]);
            while let Some((s, d)) = queue.pop_front() {
                progress(processed, copied, false)?;
                let before = stamp(&s)?;
                if s.is_dir() {
                    if s.join(".filemind").try_exists()? {
                        return err("FORBIDDEN", "不能嵌套导入 FileMind 项目");
                    }
                    fs::create_dir(&d)?;
                    for item in fs::read_dir(&s)? {
                        let child = item?.path();
                        let n = name(&child)?;
                        safe(&n)?;
                        normal(&child)?;
                        queue.push_back((child, d.join(n)));
                    }
                } else {
                    let mut f = fs::File::open(&s)?;
                    let mut out = fs::File::create_new(&d)?;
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
        check()?;
        progress(processed, copied, true)?;
        let log = json!({"to":plan.output["to"],"from":if creating{V::Null}else{plan.output["from"].clone()},"companionFrom":plan.output["companionFrom"],"companionTo":plan.output["companionTo"]});
        self.db.execute("INSERT INTO operations(id,phase,steps_json,updated_at) VALUES(?,'prepared',?,datetime('now'))",params![job,log.to_string()])?;
        let from = if creating {
            &temp
        } else {
            plan.source.as_ref().ok_or_else(invalid)?
        };
        let mut made = false;
        let mut moved = false;
        let mut second = false;
        let result = (|| -> R<()> {
            if let Some(path) = &plan.new_dir {
                fs::create_dir(path)?;
                made = true
            }
            if from != dest {
                move_new(from, dest)?;
                moved = true;
            }
            if let Some((a, b)) = &plan.paired {
                move_new(a, b)?;
                second = true;
            }
            self.db.execute(
                "UPDATE operations SET phase='diskApplied' WHERE id=?",
                [job],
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
                t.execute("DELETE FROM nodes WHERE id=?", [directory])?;
            } else {
                if let Some(dir) = &plan.new_dir {
                    let n = name(dir)?;
                    t.execute(
                    "UPDATE nodes SET container=?,container_key=?,container_file_key=? WHERE id=?",
                    params![n, n.to_uppercase(), key(dir)?, parent],
                )?;
                }
                if creating {
                    add(&t, &nid, &parent, dest, mode)?;
                    if dest.is_dir() && mode == "full" {
                        let mut q = VecDeque::from([(nid.clone(), dest.clone())]);
                        while let Some((node, path)) = q.pop_front() {
                            for item in fs::read_dir(path)? {
                                let p = item?.path();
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
                    } else {
                        t.execute(
                            "UPDATE nodes SET custom_title=? WHERE id=?",
                            params![c["title"]["title"].as_str(), nid],
                        )?;
                    }
                    t.execute("UPDATE nodes SET name=?,name_key=?,parent_id=?,sort_key=?,container=coalesce(?,container),container_key=coalesce(?,container_key),version=version+1 WHERE id=?",
 params![n,n.to_uppercase(),parent,order,pair,pair.as_ref().map(|v|v.to_uppercase()),nid])?;
                }
            }
            t.execute("UPDATE nodes SET collapsed=0 WHERE id=?", [&parent])?;
            bump(&t, &parent)?;
            t.execute("UPDATE operations SET phase='committed' WHERE id=?", [job])?;
            t.commit()?;
            Ok(())
        })();
        if let Err(e) = result {
            let mut ok = true;
            if second {
                if let Some((a, b)) = &plan.paired {
                    ok = move_new(b, a).is_ok()
                }
            }
            if moved {
                ok &= move_new(dest, from).is_ok();
            }
            if made {
                if let Some(path) = &plan.new_dir {
                    ok &= fs::remove_dir(path).is_ok();
                }
            }
            self.db.execute(
                "UPDATE operations SET phase=? WHERE id=?",
                params![if ok { "reverted" } else { "needsRepair" }, job],
            )?;
            if !ok {
                return err("REPAIR_REQUIRED", "磁盘变更未完全撤回，请核对目录");
            }
            return Err(e);
        }
        if op == "indexMode" && field(c, "mode")? != "entryOnly" {
            let full = field(c, "mode")? == "full";
            let mut queue = VecDeque::from([nid.clone()]);
            let mut seen = std::collections::HashSet::new();
            while let Some(uid) = queue.pop_front() {
                if !seen.insert(uid.clone()) {
                    return err("CYCLE", "节点存在循环");
                }
                let children = self.scan_one(&uid)?;
                if full {
                    queue.extend(children);
                }
            }
        }
        Ok(nid)
    }

    fn apply_trash(
        &self,
        plan: &Plan,
        job: &str,
        progress: &mut dyn FnMut(u64, u64, bool) -> R<()>,
    ) -> R<String> {
        let c = &plan.input;
        let current = self.plan(c, None)?;
        if current.stamp != plan.stamp || current.unindexed != plan.unindexed {
            return err("STALE_PLAN", "待删除内容已改变，请重新核对完整清单");
        }
        let uid = field(c, "nodeId")?.to_string();
        let old = self.get(&uid)?;
        let parent = field(&old, "parentId")?.to_string();
        let total = old["childCount"].as_u64().unwrap_or(0) + plan.unindexed.len() as u64 + 1;
        progress(total, 0, true)?;
        self.db.execute(
            "INSERT INTO operations(id,phase,steps_json,updated_at) VALUES(?,'prepared',?,datetime('now'))",
            params![job, plan.output.to_string()],
        )?;
        let base = self.container(&parent)?.ok_or_else(invalid)?;
        let stage = base.join(format!(".filemind-trash-{}", id()));
        fs::create_dir(&stage)?;
        let mut sources = vec![plan.source.as_ref().ok_or_else(invalid)?.clone()];
        if let Some((companion, _)) = &plan.paired {
            sources.push(companion.clone());
        }
        let mut moved: Vec<(PathBuf, PathBuf)> = Vec::new();
        let rollback = |moved: &mut Vec<(PathBuf, PathBuf)>| {
            let mut ok = true;
            for (from, to) in moved.drain(..).rev() {
                ok &= move_new(&from, &to).is_ok();
            }
            ok &= fs::remove_dir(&stage).is_ok();
            ok
        };
        for source in sources {
            let target = stage.join(name(&source)?);
            if let Err(error) = move_new(&source, &target) {
                let restored = rollback(&mut moved);
                self.db.execute(
                    "UPDATE operations SET phase=? WHERE id=?",
                    params![if restored { "reverted" } else { "needsRepair" }, job],
                )?;
                if restored {
                    return Err(error);
                }
                return err("REPAIR_REQUIRED", "部分对象已移动且未能撤回，请核对目录");
            }
            moved.push((target, source));
        }
        if let Err(error) = recycle(&stage) {
            let restored = rollback(&mut moved);
            self.db.execute(
                "UPDATE operations SET phase=? WHERE id=?",
                params![if restored { "reverted" } else { "needsRepair" }, job],
            )?;
            if restored {
                return Err(error);
            }
            return err("REPAIR_REQUIRED", "回收操作未完成，且部分对象未能撤回");
        }
        self.db.execute(
            "UPDATE operations SET phase='diskApplied' WHERE id=?",
            [job],
        )?;
        let result = (|| -> R<()> {
            let t = self.db.unchecked_transaction()?;
            let mut pending = t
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
            let mut removed = 0;
            while let Some(id) = leaves.pop_front() {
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
            pending.clear();
            bump(&t, &parent)?;
            t.execute("UPDATE operations SET phase='committed' WHERE id=?", [job])?;
            t.commit()?;
            Ok(())
        })();
        if let Err(error) = result {
            let _ = self.db.execute(
                "UPDATE operations SET phase='needsRepair' WHERE id=?",
                [job],
            );
            let _ = self.db.execute(
                "INSERT INTO issues VALUES(?,NULL,'project','interrupted',?, '[]')",
                params![
                    id(),
                    "目标已进入回收站，但索引更新失败。请核对索引并恢复对应节点关系"
                ],
            );
            let _ = self
                .db
                .execute("UPDATE project SET revision=revision+1", []);
            return Err(Fault(
                "REPAIR_REQUIRED",
                format!("目标已回收，但索引更新失败：{}", error.1),
            ));
        }
        Ok(parent)
    }
}
// Windows MoveFileW fails if destination already exists, including in a race after preview.
fn move_new(a: &Path, b: &Path) -> R<()> {
    use std::os::windows::ffi::OsStrExt;
    let wide = |p: &Path| {
        p.as_os_str()
            .encode_wide()
            .chain(Some(0))
            .collect::<Vec<_>>()
    };
    if unsafe {
        windows_sys::Win32::Storage::FileSystem::MoveFileW(wide(a).as_ptr(), wide(b).as_ptr())
    } == 0
    {
        return Err(std::io::Error::last_os_error().into());
    }
    Ok(())
}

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
        p.scan_one(&p.rid).unwrap();
        let changed = p.get(&text).unwrap();
        assert_eq!(changed["name"], "外部名称.txt");
        assert_eq!(changed["title"], "自定义标题");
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
