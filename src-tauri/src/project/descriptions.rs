use super::*;

pub(super) fn format_version(db: &Connection) -> rusqlite::Result<i64> {
    db.query_row("PRAGMA user_version", [], |r| r.get(0))
}

impl Project {
    pub(crate) fn has_descriptions(&self) -> R<bool> {
        Ok(format_version(&self.db)? == 2)
    }

    // A directory owns its text even when a file supplies its logical node.
    // Never use an old label or a path alone as proof of ownership.
    fn directory_identity(&self, uid: &str) -> R<String> {
        let node = self.get(uid)?;
        if node["state"] != "ok" {
            return err("REPAIR_REQUIRED", "目录状态异常，请先核对所在目录");
        }
        let folder = self.container(uid)?.ok_or_else(invalid)?;
        let expected: Option<String> = self.db.query_row(
            "SELECT CASE WHEN kind='directory' THEN file_key ELSE container_file_key END FROM nodes WHERE id=?",
            [uid], |r| r.get(0),
        )?;
        let actual = key(&folder)?;
        if !normal(&folder)?.is_dir() || expected.as_ref() != Some(&actual) {
            return err("SOURCE_CHANGED", "目录身份已变化，请重新核对");
        }
        Ok(actual)
    }

    pub(crate) fn directory_info(&self, uid: &str) -> R<V> {
        let node = self.get(uid)?;
        if node["kind"] != "directory" && node["container"].is_null() {
            return Err(invalid());
        }
        let v2 = self.has_descriptions()?;
        let mut data = json!({"revision":self.rev()?, "version":node["version"],
            "description":"", "previousDescription":null, "needsUpgrade":!v2});
        if v2 {
            let row: Option<(String, String)> = self
                .db
                .query_row(
                    "SELECT directory_key,description FROM directory_descriptions WHERE node_id=?",
                    [uid],
                    |r| Ok((r.get(0)?, r.get(1)?)),
                )
                .optional()?;
            if let Some((expected, text)) = row {
                if self.directory_identity(uid).as_ref().ok() == Some(&expected) {
                    data["description"] = json!(text);
                } else {
                    data["previousDescription"] = json!(text);
                }
            }
        }
        Ok(data)
    }

    pub(crate) fn describe_directory(&self, uid: &str, d: &V) -> R<V> {
        let text = d["description"].as_str().ok_or_else(invalid)?;
        if text.contains('\0') || text.chars().count() > 4096 {
            return err("INVALID_ARGUMENT", "描述不能包含空字符或超过 4096 字");
        }
        let text = if text.trim().is_empty() { "" } else { text };
        let tx = self.db.unchecked_transaction()?;
        let info = self.directory_info(uid)?;
        if info["version"] != d["expectedVersion"] {
            return err("STALE_VERSION", "节点已变化，请先重新读取描述");
        }
        let identity = self.directory_identity(uid)?;
        let changed_owner = !info["previousDescription"].is_null();
        if changed_owner && d["confirmIdentity"] != true {
            return err("REPAIR_REQUIRED", "目录身份与旧描述不一致，请核对后确认");
        }
        if changed_owner || info["description"] != text {
            if info["needsUpgrade"] == true {
                if d["confirmUpgrade"] != true {
                    return err("FORBIDDEN", "请先确认将本项目升级到支持目录描述的索引格式");
                }
                tx.execute_batch(include_str!("../../../contracts/v2/descriptions.sql"))?;
            }
            if text.is_empty() {
                tx.execute("DELETE FROM directory_descriptions WHERE node_id=?", [uid])?;
            } else {
                tx.execute(
                    "INSERT INTO directory_descriptions(node_id,description,directory_key) VALUES(?1,?2,?3)
                     ON CONFLICT(node_id) DO UPDATE SET description=excluded.description,directory_key=excluded.directory_key",
                    params![uid,text,identity],
                )?;
            }
            if self.directory_identity(uid)? != identity {
                return err("SOURCE_CHANGED", "保存时目录已变化，请先核对");
            }
            bump(&tx, uid)?;
        }
        let result = json!({"revision":self.rev()?, "version":self.get(uid)?["version"]});
        tx.commit()?;
        Ok(result)
    }
}
