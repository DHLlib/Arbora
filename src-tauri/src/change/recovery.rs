//! Recovery runs before the first listing. Never replay a delete or trust an
//! absolute path from a project index. Only a verified, local trash bundle
//! may be moved back to its original directory.
use super::*;

fn absent(path: &Path) -> R<bool> {
    match fs::symlink_metadata(path) {
        Ok(_) => Ok(false),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(true),
        Err(e) => Err(e.into()),
    }
}

pub(super) fn relative(s: &str) -> bool {
    s.split('/').all(|part| safe(part).is_ok())
}

impl Project {
    pub(crate) fn recover_pending(&self) -> R<()> {
        let rows = self.db.prepare(
            "SELECT id,phase,steps_json FROM operations WHERE phase IN ('prepared','diskApplied','needsRepair')"
        )?.query_map([], |r| Ok((r.get::<_,String>(0)?,r.get::<_,String>(1)?,r.get::<_,String>(2)?)))?
            .collect::<rusqlite::Result<Vec<_>>>()?;
        for (job, phase, raw) in rows {
            let log: V = serde_json::from_str(&raw).map_err(|_| invalid())?;
            let resolved = match log["op"].as_str() {
                Some("trash") => self.restore_trash(&job, &log).is_ok(),
                // Both changes are index-only. Their transaction also records
                // committed, so a pending record means no change was committed.
                Some("attach" | "indexMode") => operations::known_steps(&log),
                Some("move" | "rename") => self.original_in_place(&log).is_ok(),
                _ => false,
            };
            if resolved {
                let t = self.db.unchecked_transaction()?;
                if self.resolve_operation(&job, "reverted")? {
                    t.execute("UPDATE project SET revision=revision+1", [])?;
                }
                t.commit()?;
            } else {
                let mut log = log;
                if phase == "diskApplied" && log["op"] == "trash" {
                    log["recycled"] = json!(true);
                }
                self.report_interruption(&job, &log)?;
            }
        }
        let t = self.db.unchecked_transaction()?;
        if self.resolve_published()? {
            t.execute("UPDATE project SET revision=revision+1", [])?;
        }
        t.commit()?;
        Ok(())
    }

    // Called inside an existing transaction. A scan can assign a new node ID
    // to a published file. Match its identity, intended parent AND exact path.
    pub(crate) fn resolve_published(&self) -> R<bool> {
        let mut stmt = self.db.prepare_cached(
            "SELECT o.id,n.id,json_extract(o.steps_json,'$.to')
             FROM operations o JOIN nodes n ON n.file_key=json_extract(o.steps_json,'$.fromKey')
             WHERE o.phase IN ('prepared','diskApplied','needsRepair') AND o.phase='needsRepair'
             AND (json_extract(o.steps_json,'$.op') IN ('create','import')
               OR (json_extract(o.steps_json,'$.op')='copy' AND n.kind!='directory'
                   AND json_type(o.steps_json,'$.companionKey')='null'
                   AND json_type(o.steps_json,'$.companionFrom')='null'))
             AND n.parent_id=json_extract(o.steps_json,'$.parentId')
             AND n.state='ok' AND n.scan='complete'",
        )?;
        let candidates = stmt
            .query_map([], |r| {
                Ok((
                    r.get::<_, String>(0)?,
                    r.get::<_, String>(1)?,
                    r.get::<_, Option<String>>(2)?,
                ))
            })?
            .collect::<rusqlite::Result<Vec<_>>>()?;
        let mut changed = false;
        for (job, node, target) in candidates {
            let Ok(path) = self.path(&node) else { continue };
            if Some(display(&self.root, &path)) == target {
                changed |= self.resolve_operation(&job, "committed")?;
            }
        }
        Ok(changed)
    }

    fn resolve_operation(&self, job: &str, phase: &str) -> R<bool> {
        let changed = self.db.execute(
            "DELETE FROM issues WHERE id=? AND part='project' AND reason='interrupted'",
            [format!("operation:{job}")],
        )?;
        self.finish_operation(job, phase)?;
        Ok(changed > 0)
    }

    pub(super) fn original_in_place(&self, log: &V) -> R<()> {
        let uid = field(log, "nodeId")?;
        let original = self.path(uid)?;
        if display(&self.root, &original) != field(log, "from")?
            || key(&original)? != field(log, "fromKey")?
        {
            return Err(invalid());
        }
        if let Some(path) = log["companionFrom"].as_str() {
            let companion = self.container(uid)?.ok_or_else(invalid)?;
            if display(&self.root, &companion) != path
                || key(&companion)? != field(log, "companionKey")?
            {
                return Err(invalid());
            }
        }
        Ok(())
    }

    pub(super) fn restore_trash(&self, job: &str, log: &V) -> R<()> {
        if uuid::Uuid::parse_str(job)
            .map_err(|_| invalid())?
            .to_string()
            != job
        {
            return Err(invalid());
        }
        let uid = field(log, "nodeId")?;
        let node = self.get(uid)?;
        let base = self
            .container(field(&node, "parentId")?)?
            .ok_or_else(invalid)?;
        let base_key = field(log, "baseKey")?;
        if key(&base)? != base_key || fs::canonicalize(&base)? != base {
            return Err(invalid());
        }
        if node["container"].is_null() || node["kind"] == "directory" {
            if !log["companionFrom"].is_null() {
                return Err(invalid());
            }
            return self.original_in_place(log);
        }
        let stage = base.join(format!(".filemind-trash-{job}"));
        if absent(&stage)? || log["stageKey"].is_null() {
            // No move can start before the staging identity was persisted.
            // Never remove a directory for which we have no identity.
            return self.original_in_place(log);
        }
        // The directory may be unrelated, a junction or a different bundle
        // occupying the same name. Check all slots before moving either one.
        let stage_key = field(log, "stageKey")?;
        if key(&stage)? != stage_key
            || !normal(&stage)?.is_dir()
            || fs::canonicalize(&stage)? != stage
        {
            return Err(invalid());
        }
        let (file_key, folder_key): (Option<String>, Option<String>) = self.db.query_row(
            "SELECT file_key,container_file_key FROM nodes WHERE id=?",
            [uid],
            |r| Ok((r.get(0)?, r.get(1)?)),
        )?;
        let mut pending = Vec::new();
        for (attr, path_field, key_field, indexed) in [
            ("name", "from", "fromKey", file_key),
            ("container", "companionFrom", "companionKey", folder_key),
        ] {
            let name = field(&node, attr)?;
            safe(name)?;
            let dest = base.join(name);
            let source = stage.join(name);
            let expected = field(log, key_field)?;
            if indexed.as_deref() != Some(expected)
                || display(&self.root, &dest) != field(log, path_field)?
            {
                return Err(invalid());
            }
            if absent(&source)? {
                if key(&dest)? != expected {
                    return Err(invalid());
                }
            } else {
                if !absent(&dest)?
                    || key(&source)? != expected
                    || normal(&source)?.is_dir() != (attr == "container")
                {
                    return Err(invalid());
                }
                pending.push((source, dest, expected));
            }
        }
        for (source, dest, expected) in pending.into_iter().rev() {
            if key(&base)? != base_key || key(&stage)? != stage_key || key(&source)? != expected {
                return Err(invalid());
            }
            move_new(&source, &dest)?;
        }
        self.original_in_place(log)?;
        if key(&stage)? != stage_key {
            return Err(invalid());
        }
        // Never recursively discard unexpected files left in the staging area.
        fs::remove_dir(&stage)?;
        Ok(())
    }

    pub(super) fn report_interruption(&self, job: &str, log: &V) -> R<()> {
        let mut paths = Vec::new();
        for attr in ["from", "to", "companionFrom", "companionTo"] {
            if let Some(s) = log[attr].as_str().filter(|s| relative(s)) {
                if !paths.iter().any(|p| p == s) {
                    paths.push(s.to_owned());
                }
            }
        }
        let published = matches!(log["op"].as_str(), Some("create" | "import" | "copy"));
        let message = if log["op"] == "trash" {
            if uuid::Uuid::parse_str(job).is_ok() {
                if let (Some(from), Some(_)) = (
                    log["from"].as_str().filter(|s| relative(s)),
                    log["companionFrom"].as_str(),
                ) {
                    let prefix = from
                        .rsplit_once('/')
                        .map(|(p, _)| format!("{p}/"))
                        .unwrap_or_default();
                    paths.push(format!("{prefix}.filemind-trash-{job}"));
                }
                if self.recycle_dir().is_ok_and(|p| p.join(job).is_dir()) {
                    paths.push(format!(".filemind-recycle/{job}"));
                }
            }
            if self.original_in_place(log).is_ok() {
                "原件已在原位置。暂存目录仍需核对，请移出需要保留的额外内容，再重新打开项目"
            } else if log["recycled"] == true {
                "目标已回收，索引未完成更新。请检查回收站和原位置。若已手动移回原件，请重新打开项目"
            } else {
                "回收中断，请检查原位置、暂存目录与回收站。不要覆盖同名文件。若已手动移回原件，请重新打开项目"
            }
        } else if log["op"] == "copy" {
            // A scan can rediscover a file but cannot prove that a directory's
            // nested associations, index modes and descriptions survived.
            for (item, identity) in [("item", "fromKey"), ("companion", "companionKey")] {
                if let Some(draft) = self.staged_draft(log, item, identity) {
                    paths.push(draft);
                }
            }
            "复制中断，原件未移动。请核对目标和暂存位置，检查伴生目录关联、索引模式与描述，避免重复复制"
        } else if let Some(draft) = self.staged_draft(log, "item", "fromKey").filter(|_| published) {
            paths.push(draft);
            "发布前操作中断。请核对暂存目录中的 item 与目标位置，避免覆盖已有内容"
        } else if published {
            "创建或导入中断，请核对目标位置并重新扫描所在分支，避免重复操作"
        } else {
            "文件操作中断，请核对磁盘上的原件与目标，避免重复执行"
        };
        let t = self.db.unchecked_transaction()?;
        let raw = log.to_string();
        t.execute("UPDATE operations SET phase='needsRepair',steps_json=?1 WHERE id=?2 AND (phase!='needsRepair' OR steps_json!=?1)", params![raw,job])?;
        let issue = format!("operation:{job}");
        let changed = t.execute(
            "INSERT INTO issues(id,node_id,part,reason,message,paths_json)
             VALUES(?1,(SELECT id FROM nodes WHERE id=?2),'project','interrupted',?3,?4)
             ON CONFLICT(id) DO UPDATE SET message=excluded.message,paths_json=excluded.paths_json
             WHERE message!=excluded.message OR paths_json!=excluded.paths_json",
            params![
                issue,
                if published {
                    None
                } else {
                    log["nodeId"].as_str()
                },
                message,
                json!(paths).to_string()
            ],
        )?;
        if changed > 0 {
            t.execute("UPDATE project SET revision=revision+1", [])?;
        }
        t.commit()?;
        Ok(())
    }

    fn staged_draft(&self, log: &V, item: &str, identity: &str) -> Option<String> {
        let folder = log["staging"].as_str()?;
        let suffix = folder.strip_prefix(".filemind-stage-")?;
        if suffix.is_empty() || !suffix.bytes().all(|b| b.is_ascii_alphanumeric()) {
            return None;
        }
        let path = self.root.join(folder);
        if !normal(&path).ok()?.is_dir() || fs::canonicalize(&path).ok()? != path {
            return None;
        }
        (key(&path.join(item)).ok()? == log[identity].as_str()?)
            .then(|| format!("{folder}/{item}"))
    }
}
