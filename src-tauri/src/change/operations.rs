//! Operations are recovery records. A terminal phase and its removal belong
//! to the same transaction as the index change or confirmed compensation.
use super::*;
use recovery::relative;

// Ignoring a warning does not resolve it. No v1 writer uses job_id, so leave
// records owned by a persistent job to the writer that understands them.
const REMOVE_FINISHED: &str = "
    DELETE FROM operations
    WHERE id=?1 AND phase IN ('committed','reverted') AND job_id IS NULL
      AND NOT EXISTS (SELECT 1 FROM issues WHERE id IN (?1,'operation:' || ?1))";

impl Project {
    pub(super) fn finish_operation(&self, job: &str, phase: &str) -> R<()> {
        debug_assert!(!self.db.is_autocommit());
        debug_assert!(matches!(phase, "committed" | "reverted"));
        // Keep the actual phase transition, including failures of that write.
        let changed = self.db.prepare_cached(
            "UPDATE operations SET phase=? WHERE id=? AND phase IN ('prepared','diskApplied','needsRepair')",
        )?.execute(params![phase, job])?;
        if changed != 1 {
            return err("INDEX_INVALID", "操作恢复记录缺失或阶段异常");
        }

        // A failed DELETE must not undo a successful publication or recycle.
        // If SQLite rolled back the entire transaction, ROLLBACK TO fails too
        // and the caller follows the normal commit failure / repair path.
        self.db.execute_batch("SAVEPOINT prune_operation")?;
        if self
            .db
            .prepare_cached(REMOVE_FINISHED)
            .and_then(|mut stmt| stmt.execute([job]))
            .is_err()
        {
            self.db.execute_batch("ROLLBACK TO prune_operation")?;
        }
        self.db.execute_batch("RELEASE prune_operation")?;
        Ok(())
    }

    pub(super) fn finish_revert(&self, job: &str) -> R<()> {
        let tx = self.db.unchecked_transaction()?;
        self.finish_operation(job, "reverted")?;
        tx.commit()?;
        Ok(())
    }

    pub(crate) fn prune_finished_operations(&self) -> R<()> {
        // Advance past *examined* rows, even if a whole batch is retained.
        // Do not keep a reader open across writes or materialize the history.
        let mut start = i64::MIN;
        loop {
            let tx = self.db.unchecked_transaction()?;
            let mut last = None;
            let mut ids = Vec::new();
            {
                let mut select = tx.prepare_cached(
                    "SELECT rowid,id,steps_json FROM operations
                     WHERE rowid>=? AND phase IN ('committed','reverted') AND job_id IS NULL
                     ORDER BY rowid LIMIT 256",
                )?;
                let mut rows = select.query([start])?;
                while let Some(row) = rows.next()? {
                    last = Some(row.get::<_, i64>(0)?);
                    if let (Ok(job), Ok(raw)) = (row.get_ref(1)?.as_str(), row.get_ref(2)?.as_str())
                    {
                        if !job.is_empty()
                            && serde_json::from_str::<V>(raw).is_ok_and(|log| known_steps(&log))
                        {
                            ids.push(job.to_owned());
                        }
                    }
                }
            }
            {
                let mut delete = tx.prepare_cached(REMOVE_FINISHED)?;
                for job in ids {
                    delete.execute([job])?;
                }
            }
            tx.commit()?;
            let Some(next) = last.and_then(|n| n.checked_add(1)) else {
                return Ok(());
            };
            start = next;
        }
    }
}

// Recognize the two original v1 payloads (four paths or a trash preview)
// and the subsequent identity-bearing recovery records. Never follow a path
// or remove a staging directory based on a historical record.
pub(super) fn known_steps(log: &V) -> bool {
    let Some(fields) = log.as_object() else {
        return false;
    };
    let path = |k: &str| log[k].as_str().is_some_and(relative);
    let optional_path = |k: &str| fields.contains_key(k) && (log[k].is_null() || path(k));
    let text = |k: &str| field(log, k).is_ok();
    let paths = path("to")
        && optional_path("from")
        && optional_path("companionFrom")
        && optional_path("companionTo");
    let identity = text("nodeId")
        && text("fromKey")
        && fields.contains_key("companionKey")
        && (log["companionKey"].is_null() || text("companionKey"));
    match fields.get("op") {
        None => paths && fields.len() == 4,
        Some(op) if op == "trash" && text("planId") => {
            fields.len() == 11
                && paths
                && path("from")
                && log["revision"].is_u64()
                && text("expiresAt")
                && log["affectedDescendants"].is_u64()
                && log["unindexedCount"].is_u64()
                && log["warnings"] == json!([])
        }
        Some(op) if op == "trash" => {
            identity
                && text("baseKey")
                && path("from")
                && optional_path("companionFrom")
                && (!fields.contains_key("stageKey") || text("stageKey"))
                && (!fields.contains_key("recycled") || log["recycled"].is_boolean())
                && fields.len()
                    == 7 + usize::from(fields.contains_key("stageKey"))
                        + usize::from(fields.contains_key("recycled"))
        }
        Some(op) => {
            let publication = matches!(op.as_str(), Some("create" | "import" | "copy"));
            paths
                && identity
                && text("parentId")
                && if publication {
                    fields.len() == 10 && log["from"].is_null() && text("staging")
                } else {
                    fields.len() == 9
                        && path("from")
                        && matches!(
                            op.as_str(),
                            Some("rename" | "move" | "attach" | "indexMode")
                        )
                }
        }
    }
}
