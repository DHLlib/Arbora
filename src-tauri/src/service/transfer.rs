//! Clipboard authority belongs to the current project session. External file
//! drops can only grant a temporary import source, never a move or a deletion.
use super::*;

pub(super) struct Selection {
    token: String,
    ids: Vec<String>,
    files: Vec<(PathBuf, String)>,
}

fn resolve(p: &Project, ids: &[String], text: bool) -> R<Selection> {
    let mut seen = HashSet::new();
    let chosen: HashSet<_> = ids.iter().collect();
    let mut top = Vec::new();
    let mut files = Vec::new();
    for uid in ids {
        if !seen.insert(uid) {
            continue;
        }
        if !text {
            if *uid == p.rid {
                return err("FORBIDDEN", "请选中项目内的文件或目录");
            }
            if p.chain(uid)?
                .iter()
                .any(|id| id != uid && chosen.contains(id))
            {
                continue;
            }
        }
        let node = p.get(uid)?;
        if node["state"] != "ok" {
            return err("SOURCE_CHANGED", "来源已变化，请先刷新目录");
        }
        let path = p.path(uid)?;
        files.push((path.clone(), key(&path)?));
        if !text && node["container"].is_string() {
            let folder = p.container(uid)?.ok_or_else(invalid)?;
            files.push((folder.clone(), key(&folder)?));
        }
        top.push(uid.clone());
    }
    if top.is_empty() {
        return Err(invalid());
    }
    Ok(Selection {
        token: String::new(),
        ids: top,
        files,
    })
}

impl Selection {
    fn current(&self, p: &Project) -> R<Vec<V>> {
        if resolve(p, &self.ids, false)?.files != self.files {
            return err("SOURCE_CHANGED", "剪贴板里的文件或位置已变化，请重新选择");
        }
        self.ids.iter().map(|id| p.get(id)).collect()
    }
}

pub(super) fn write(app: &AppHandle, st: &mut Inner, d: &V) -> R<V> {
    let p = get_session(st, d)?;
    let text = d["text"].as_bool().ok_or_else(invalid)?;
    let ids = serde_json::from_value::<Vec<String>>(d["nodeIds"].clone()).map_err(|_| invalid())?;
    let mut selection = resolve(p, &ids, text)?;
    let paths = selection
        .files
        .iter()
        .map(|(path, _)| PathBuf::from(display_path(&path.to_string_lossy())))
        .collect::<Vec<_>>();
    #[cfg(all(test, windows))]
    let test_window = app.try_state::<super::desktop_test::Fixture>().is_some();
    #[cfg(not(all(test, windows)))]
    let test_window = false;
    selection.token = if test_window {
        "test".into()
    } else {
        crate::clipboard::write(app, &paths, text)?
    };
    let reply = json!({"nodeIds":selection.ids, "system":selection.token != "local"});
    st.clipboard = (!text).then_some(selection);
    Ok(reply)
}

pub(super) fn read(app: &AppHandle, st: &mut Inner, d: &V) -> R<V> {
    let p = get_session(st, d)?;
    let token = st.clipboard.as_ref().map(|s| s.token.as_str());
    #[cfg(all(test, windows))]
    let test_window = app.try_state::<super::desktop_test::Fixture>().is_some();
    #[cfg(not(all(test, windows)))]
    let test_window = false;
    let (own, paths) = if test_window {
        (token.is_some(), vec![])
    } else {
        crate::clipboard::read(app, token)?
    };
    if own {
        let selection = st.clipboard.as_ref().ok_or_else(invalid)?;
        return Ok(json!({"nodes":selection.current(p)?, "sources":[]}));
    }
    st.clipboard = None;
    let mut entries = HashSet::new();
    let mut paths_in_order = Vec::new();
    for path in paths {
        if !path.is_absolute() || office_owner_file(&path) {
            continue;
        }
        normal(&path)?;
        let path = fs::canonicalize(path)?;
        if entries.insert(path.clone()) {
            paths_in_order.push(path);
        }
    }
    let sources = paths_in_order
        .into_iter()
        .filter(|path| {
            !path
                .ancestors()
                .skip(1)
                .any(|parent| entries.contains(parent))
        })
        .map(|path| st.issue(path))
        .collect::<R<Vec<_>>>()?;
    Ok(json!({"nodes":[], "sources":sources}))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn clipboard_selection_deduplicates_ancestors_and_rejects_changed_identity() {
        let tmp = tempfile::tempdir().unwrap();
        let root = tmp.path();
        fs::create_dir(root.join("abc")).unwrap();
        fs::write(root.join("abc/test.txt"), "first").unwrap();
        let (p, mut scan) = Project::open_with_scan(root, true).unwrap();
        while !scan.done() {
            scan.batch(&p, false, |_| Ok(())).unwrap();
        }
        let lookup = |name: &str| -> String {
            p.db.query_row("SELECT id FROM nodes WHERE name=?", [name], |row| {
                row.get(0)
            })
            .unwrap()
        };
        let folder = lookup("abc");
        let file = lookup("test.txt");
        let selected = resolve(&p, &[file.clone(), folder.clone(), folder.clone()], false).unwrap();
        assert_eq!(selected.ids, vec![folder.clone()]);
        assert_eq!(
            resolve(&p, &[file.clone(), folder], true)
                .unwrap()
                .files
                .len(),
            2
        );
        let cached = resolve(&p, &[file], false).unwrap();
        fs::rename(root.join("abc/test.txt"), root.join("abc/old.txt")).unwrap();
        fs::write(root.join("abc/test.txt"), "replacement").unwrap();
        assert!(cached.current(&p).is_err());
        assert!(resolve(&p, &[p.rid.clone()], false).is_err());
    }
}
