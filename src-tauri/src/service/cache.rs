//! Short-lived IPC replay data. Keep small sessions entirely in memory.
//! For long sessions, SQLite's private temporary store bounds the page cache
//! without adding a history table to the project or dropping retry guarantees.
use super::*;
use rusqlite::{params, Connection, OptionalExtension};
use std::collections::VecDeque;

const MAX_ENTRIES: usize = 128;
const MAX_BYTES: usize = 512 * 1024;
const RECENT_WATCHES: usize = 32;

#[derive(Default)]
pub(super) struct ReplayCache {
    hot: HashMap<String, Vec<u8>>,
    bytes: usize,
    spill: Option<Connection>,
}

impl ReplayCache {
    pub(super) fn get(&self, key: &str) -> R<Option<Vec<u8>>> {
        if let Some(value) = self.hot.get(key) {
            return Ok(Some(value.clone()));
        }
        let Some(db) = &self.spill else {
            return Ok(None);
        };
        Ok(db
            .prepare_cached("SELECT value FROM cache WHERE id=?")?
            .query_row([key], |row| row.get(0))
            .optional()?)
    }

    // Call before accepting a new write. Never risk losing its receipt to
    // a failed spill after the file has already been modified.
    pub(super) fn prepare(&mut self) -> R<()> {
        if self.hot.len() < MAX_ENTRIES && self.bytes < MAX_BYTES {
            return Ok(());
        }
        if self.spill.is_none() {
            let db = Connection::open_in_memory()?;
            db.execute_batch(
                "PRAGMA temp_store=FILE;
                 PRAGMA temp.cache_size=-256;
                 CREATE TEMP TABLE cache(id TEXT PRIMARY KEY, value BLOB NOT NULL) WITHOUT ROWID;",
            )?;
            self.spill = Some(db);
        }
        let tx = self.spill.as_mut().unwrap().transaction()?;
        {
            let mut insert = tx.prepare("INSERT INTO cache VALUES(?,?)")?;
            for (key, value) in &self.hot {
                insert.execute(params![key, value])?;
            }
        }
        tx.commit()?;
        self.hot.clear();
        self.bytes = 0;
        Ok(())
    }

    pub(super) fn insert(&mut self, key: String, value: Vec<u8>) {
        self.bytes += key.len() + value.len();
        self.hot.insert(key, value);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn long_session_replays_old_writes_and_releases_only_session_data() {
        let mut state = Inner::default();
        let input = json!({"sessionId":"s","collapsed":false});
        let result = Ok(json!({"data":{"version":2}}));
        let bytes = receipt::encode("node_collapse", &input, &result);
        state.window_replies.insert("window".into(), vec![1]);
        for i in 0..10_000 {
            state.session_replies.prepare().unwrap();
            state
                .session_replies
                .insert(format!("request:{i}"), bytes.clone());
        }
        assert!(state.session_replies.hot.len() <= MAX_ENTRIES);
        assert!(state.session_replies.spill.is_some());
        for key in ["request:0", "request:9999"] {
            assert_eq!(
                state.replay(key, "node_collapse", &input).unwrap(),
                Some(result.clone())
            );
            assert_eq!(
                state.replay(key, "node_collapse", &V::Null).unwrap_err().0,
                "REQUEST_REUSED"
            );
        }
        state.clear_session();
        assert!(state.session_replies.spill.is_none());
        assert!(state
            .replay("request:0", "node_collapse", &input)
            .unwrap()
            .is_none());
        assert_eq!(state.window_replies.get("window").unwrap(), Some(vec![1]));
    }

    #[test]
    fn failed_spill_keeps_both_batches_available() {
        let mut cache = ReplayCache::default();
        cache.insert("old".into(), vec![1; MAX_BYTES]);
        cache.prepare().unwrap();
        cache
            .spill
            .as_ref()
            .unwrap()
            .execute_batch("PRAGMA query_only=ON")
            .unwrap();
        cache.insert("new".into(), vec![2; MAX_BYTES]);
        assert!(cache.prepare().is_err());
        assert_eq!(cache.get("old").unwrap().unwrap()[0], 1);
        assert_eq!(cache.get("new").unwrap().unwrap()[0], 2);
    }

    #[test]
    fn watcher_churn_does_not_evict_client_jobs_or_change_cancellation() {
        let service = Service::default();
        let mut jobs = service.jobs.lock().unwrap();
        let reference = |id: &str| json!({"sessionId":"s","jobId":id});
        let mut job = reference("active");
        job["state"] = json!("running");
        job["seq"] = json!(4);
        jobs.active.insert("active".into(), job);
        for i in 0..=MAX_ENTRIES {
            jobs.finished.prepare().unwrap();
            let id = format!("user{i}");
            jobs.finish(id.clone(), &reference(&id), false);
        }
        for i in 0..10_000 {
            let id = i.to_string();
            let job = reference(&id);
            jobs.active.insert(id.clone(), job.clone());
            jobs.finish(id, &job, true);
        }
        assert_eq!(jobs.active.len(), 1);
        assert_eq!(jobs.watches.len(), RECENT_WATCHES);
        assert!(jobs.terminal("0").unwrap().is_none());
        assert!(jobs.terminal("9999").unwrap().is_some());
        drop(jobs);
        let first = reference("user0");
        assert_eq!(service.job_request("job_get", &first).unwrap(), first);
        assert_eq!(
            service
                .job_request("job_get", &json!({"sessionId":"other","jobId":"user0"}))
                .unwrap_err()
                .0,
            "NOT_FOUND"
        );
        for _ in 0..2 {
            assert_eq!(
                service
                    .job_request("job_cancel", &reference("active"))
                    .unwrap()["seq"],
                5
            );
        }
    }

    #[test]
    fn new_session_only_exposes_known_repair_jobs() {
        let root = tempfile::tempdir().unwrap();
        let p = Project::open(root.path(), true).unwrap();
        p.db.execute_batch(
            r#"INSERT INTO operations VALUES
            ('repair',NULL,'needsRepair','{"op":"rename"}','now'),
            ('unknown',NULL,'needsRepair','{}','now'),
            ('done',NULL,'committed','{"op":"rename"}','now')"#,
        )
        .unwrap();
        let sid = p.session.clone();
        let service = Service::default();
        service.inner.lock().unwrap().project = Some(p);
        let get = |id: &str| service.job_request("job_get", &json!({"sessionId":sid,"jobId":id}));
        assert_eq!(get("repair").unwrap()["state"], "needsRepair");
        for id in ["unknown", "done", "absent"] {
            assert_eq!(get(id).unwrap_err().0, "NOT_FOUND");
        }
    }
}

#[derive(Default)]
pub(super) struct Jobs {
    pub active: HashMap<String, V>,
    // UI-initiated jobs (including the initial scan) remain queryable for
    // the full session. Watcher jobs have no client write to deduplicate.
    pub finished: ReplayCache,
    watches: VecDeque<V>,
}

impl Jobs {
    pub(super) fn finish(&mut self, id: String, job: &V, watcher: bool) {
        self.active.remove(&id);
        if watcher {
            if self.watches.len() == RECENT_WATCHES {
                self.watches.pop_front();
            }
            self.watches.push_back(job.clone());
        } else {
            self.finished.insert(id, job.to_string().into_bytes());
        }
    }

    pub(super) fn terminal(&self, id: &str) -> R<Option<V>> {
        if let Some(job) = self.watches.iter().find(|j| j["jobId"] == id) {
            return Ok(Some(job.clone()));
        }
        self.finished
            .get(id)?
            .map(|bytes| {
                serde_json::from_slice(&bytes)
                    .map_err(|_| Fault("INTERNAL", "无法读取本次会话的任务结果".into()))
            })
            .transpose()
    }
}
