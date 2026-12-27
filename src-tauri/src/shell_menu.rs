use crate::disk::R;
use serde_json::{json, Value as V};

pub fn status() -> R<V> {
    run(None)
}

pub fn set(enabled: bool) -> R<V> {
    run(Some(enabled))
}

// A packaged Explorer integration belongs to the MSIX manifest. Never
// register a path into WindowsApps or remove a standalone installation's verb.
#[cfg(any(not(windows), feature = "store-msix"))]
fn run(_: Option<bool>) -> R<V> {
    Ok(json!({"supported": false, "enabled": false, "needsRepair": false}))
}

#[cfg(all(test, feature = "store-msix"))]
#[test]
fn store_build_disables_both_registry_actions() {
    let unsupported = json!({"supported": false, "enabled": false, "needsRepair": false});
    assert_eq!(status().unwrap(), unsupported);
    assert_eq!(set(true).unwrap(), unsupported);
    assert_eq!(set(false).unwrap(), unsupported);
}

#[cfg(all(windows, not(feature = "store-msix")))]
fn run(change: Option<bool>) -> R<V> {
    // Removing a stale registration must not depend on the new executable path.
    let exe = if change == Some(false) {
        None
    } else {
        Some(std::env::current_exe()?)
    };
    let path = exe.as_ref().and_then(|p| p.to_str());
    let (enabled, repair) =
        menu::apply(registry::Transaction::new(change.is_some()), path, change)?;
    Ok(json!({"supported": true, "enabled": enabled, "needsRepair": repair}))
}

#[cfg(any(all(windows, not(feature = "store-msix")), test))]
mod menu {
    use crate::disk::{err, R};

    pub const OWNER: &str = "com.filemind.desktop.open-folder";
    pub const LABEL: &str = "用 Arbora 打开";
    pub(super) const KEYS: [&str; 2] = [
        r"Software\Classes\Directory\shell\FileMind.OpenFolder",
        r"Software\Classes\Directory\Background\shell\FileMind.OpenFolder",
    ];

    #[derive(Debug, Default, PartialEq, Clone)]
    pub struct Entry {
        pub owner: Option<String>,
        pub label: Option<String>,
        pub icon: Option<String>,
        pub command: Option<String>,
        pub extra: bool,
    }

    impl Entry {
        fn ours(&self) -> bool {
            self.owner.as_deref() == Some(OWNER)
        }
    }

    // No persistent preference: both verbs are read and changed as one unit.
    pub trait Registry {
        fn read(&self, path: &str) -> R<Option<Entry>>;
        fn install(&mut self, path: &str, command: &str, icon: &str, new: bool) -> R<()>;
        fn remove(&mut self, path: &str) -> R<()>;
        fn commit(self) -> R<()>;
    }

    fn commands(exe: &str) -> R<[String; 2]> {
        if exe.is_empty() || exe.contains(['"', '\0', '\r', '\n']) {
            return err("INVALID_ARGUMENT", "程序路径不能用于右键菜单");
        }
        // Explorer expands percent placeholders even in quoted REG_SZ commands.
        // Escape the literal part only. Never invoke cmd.exe or PowerShell.
        let exe = exe.replace('%', "%%");
        let commands = ["%1", "%V"].map(|arg| format!(r#""{exe}" --open-folder "{arg}""#));
        if commands[0].encode_utf16().count() >= 32767 {
            return err("INVALID_ARGUMENT", "程序路径过长，无法添加右键菜单");
        }
        Ok(commands)
    }

    pub fn apply(
        mut tx: impl Registry,
        exe: Option<&str>,
        change: Option<bool>,
    ) -> R<(bool, bool)> {
        let entries = [tx.read(KEYS[0])?, tx.read(KEYS[1])?];
        let owned = entries
            .each_ref()
            .map(|e| e.as_ref().is_some_and(Entry::ours));
        let expected = match change {
            Some(false) => None,
            // A path that cannot be registered must not prevent cleanup.
            None => exe.and_then(|path| commands(path).ok()),
            Some(true) => {
                let Some(path) = exe else {
                    return err("INVALID_ARGUMENT", "程序路径包含无法用于右键菜单的字符");
                };
                Some(commands(path)?)
            }
        };
        // Icon is a resource location, not a command. Keep literal percent signs.
        let icon = exe.map(|path| format!(r#""{path}",0"#));
        let current = [0, 1].map(|i| {
            owned[i]
                && entries[i].as_ref().is_some_and(|entry| {
                    !entry.extra
                        && entry.label.as_deref() == Some(LABEL)
                        && entry.icon == icon
                        && expected
                            .as_ref()
                            .is_some_and(|cmd| entry.command.as_ref() == Some(&cmd[i]))
                })
        });
        let enabled = current.iter().all(|&ok| ok);
        let present = owned.contains(&true);
        let Some(enable) = change else {
            return Ok((enabled, present && !enabled));
        };
        if (enable && enabled) || (!enable && !present) {
            return Ok((enabled, false));
        }
        // A matching caption or command never proves ownership. Protect even
        // unknown values/subkeys added underneath an otherwise owned verb.
        for entry in entries.iter().flatten() {
            if (enable && !entry.ours()) || (entry.ours() && entry.extra) {
                return err("NAME_CONFLICT", "同名右键菜单中有其他配置，已保留原设置。");
            }
        }
        for (i, key) in KEYS.iter().enumerate() {
            // Some Windows installations have no registry transaction manager.
            // Detect changes since preflight before touching either verb.
            if tx.read(key)? != entries[i] {
                return err("SOURCE_CHANGED", "右键菜单已变化，请重新检查");
            }
            if let (Some(cmd), Some(icon)) = (&expected, &icon) {
                if !current[i] {
                    tx.install(key, &cmd[i], icon, entries[i].is_none())?;
                }
            } else if owned[i] {
                tx.remove(key)?;
            }
        }
        tx.commit()?;
        Ok((enable, false))
    }

    #[cfg(test)]
    mod tests {
        use super::*;
        use std::collections::HashMap;

        const EXE: &str = r"D:\便携版 (新) & 资料\FileMind.exe";
        type Entries = HashMap<String, Entry>;

        struct Mock<'a> {
            original: &'a mut Entries,
            staged: Entries,
            fail_on: &'static str,
        }

        impl Registry for Mock<'_> {
            fn read(&self, path: &str) -> R<Option<Entry>> {
                Ok(self.staged.get(path).cloned())
            }
            fn install(&mut self, path: &str, command: &str, icon: &str, new: bool) -> R<()> {
                assert_eq!(new, !self.staged.contains_key(path));
                if path == self.fail_on {
                    return err("ACCESS_DENIED", "模拟写入失败");
                }
                self.staged.insert(
                    path.into(),
                    Entry {
                        owner: Some(OWNER.into()),
                        label: Some(LABEL.into()),
                        icon: Some(icon.into()),
                        command: Some(command.into()),
                        extra: false,
                    },
                );
                Ok(())
            }
            fn remove(&mut self, path: &str) -> R<()> {
                if path == self.fail_on {
                    return err("ACCESS_DENIED", "模拟删除失败");
                }
                assert!(self.staged.remove(path).unwrap().ours());
                Ok(())
            }
            fn commit(self) -> R<()> {
                if self.fail_on == "commit" {
                    return err("IO_ERROR", "模拟提交失败");
                }
                *self.original = self.staged;
                Ok(())
            }
        }

        fn mock(original: &mut Entries) -> Mock<'_> {
            Mock {
                staged: original.clone(),
                original,
                fail_on: "",
            }
        }

        #[test]
        fn quoted_paths_and_explorer_placeholders() {
            assert_eq!(
                commands(EXE).unwrap(),
                [
                    r#""D:\便携版 (新) & 资料\FileMind.exe" --open-folder "%1""#,
                    r#""D:\便携版 (新) & 资料\FileMind.exe" --open-folder "%V""#,
                ]
            );
            assert_eq!(
                commands(r"C:\%1 %V 100%\a.exe").unwrap()[1],
                r#""C:\%%1 %%V 100%%\a.exe" --open-folder "%V""#
            );
            for invalid in ["", "a\"b", "a\0b", "a\nb"] {
                assert!(commands(invalid).is_err());
            }
        }

        #[test]
        fn both_icons_use_the_literal_exe_path_and_are_repairable() {
            let mut db = Entries::new();
            let exe = r"D:\工具, 100% 新版\Arbora.exe";
            apply(mock(&mut db), Some(exe), Some(true)).unwrap();
            for key in KEYS {
                assert_eq!(
                    db[key].icon.as_deref(),
                    Some(r#""D:\工具, 100% 新版\Arbora.exe",0"#)
                );
                assert!(db[key].command.as_ref().unwrap().contains("100%%"));
            }
            let valid = db.clone();
            for key in KEYS {
                for damage in [None, Some(String::new()), Some(r#""C:\old.exe",0"#.into())] {
                    db.get_mut(key).unwrap().icon = damage;
                    assert_eq!(
                        apply(mock(&mut db), Some(exe), None).unwrap(),
                        (false, true)
                    );
                    apply(mock(&mut db), Some(exe), Some(true)).unwrap();
                    assert_eq!(db, valid);
                }
            }
        }

        #[test]
        fn off_by_default_repairs_moved_partial_and_damaged_registrations() {
            let mut db = Entries::new();
            assert_eq!(
                apply(mock(&mut db), Some(EXE), None).unwrap(),
                (false, false)
            );
            assert!(db.is_empty());
            apply(mock(&mut db), Some(r"C:\old\FileMind.exe"), Some(true)).unwrap();
            for damage in 0..4 {
                match damage {
                    0 => {} // moved
                    1 => {
                        db.remove(KEYS[1]);
                    }
                    2 => db.get_mut(KEYS[0]).unwrap().command = None,
                    _ => db.get_mut(KEYS[1]).unwrap().label = None,
                }
                let before = db.clone();
                assert_eq!(
                    apply(mock(&mut db), Some(EXE), None).unwrap(),
                    (false, true)
                );
                assert_eq!(db, before);
                apply(mock(&mut db), Some(EXE), Some(true)).unwrap();
                assert_eq!(
                    apply(mock(&mut db), Some(EXE), None).unwrap(),
                    (true, false)
                );
            }
            assert_eq!(
                apply(mock(&mut db), None, Some(false)).unwrap(),
                (false, false)
            );
            assert!(db.is_empty());
        }

        #[test]
        fn repeated_requests_do_not_commit_and_cleanup_needs_no_valid_path() {
            let mut db = Entries::new();
            apply(mock(&mut db), Some(EXE), Some(true)).unwrap();
            let mut tx = mock(&mut db);
            tx.fail_on = "commit";
            assert_eq!(apply(tx, Some(EXE), Some(true)).unwrap(), (true, false));
            assert_eq!(apply(mock(&mut db), None, None).unwrap(), (false, true));
            assert!(apply(mock(&mut db), None, Some(true)).is_err());
            apply(mock(&mut db), None, Some(false)).unwrap();
            let mut tx = mock(&mut db);
            tx.fail_on = "commit";
            assert_eq!(apply(tx, None, Some(false)).unwrap(), (false, false));
        }

        #[test]
        fn never_claim_unmarked_or_foreign_verbs_even_if_commands_match() {
            for marker in [None, Some("other".into())] {
                let mut db = Entries::new();
                apply(mock(&mut db), Some(EXE), Some(true)).unwrap();
                db.get_mut(KEYS[1]).unwrap().owner = marker;
                let before = db.clone();
                assert_eq!(
                    apply(mock(&mut db), Some(EXE), None).unwrap(),
                    (false, true)
                );
                assert_eq!(
                    apply(mock(&mut db), Some(EXE), Some(true)).unwrap_err().0,
                    "NAME_CONFLICT"
                );
                assert_eq!(db, before);
                apply(mock(&mut db), None, Some(false)).unwrap();
                assert_eq!(db.len(), 1);
                assert_eq!(db[KEYS[1]], before[KEYS[1]]);
                assert_eq!(
                    apply(mock(&mut db), Some(EXE), None).unwrap(),
                    (false, false)
                );
            }
        }

        #[test]
        fn unknown_children_or_values_block_both_operations() {
            let mut db = Entries::new();
            apply(mock(&mut db), Some(EXE), Some(true)).unwrap();
            db.get_mut(KEYS[1]).unwrap().extra = true;
            let before = db.clone();
            for enable in [false, true] {
                assert!(apply(mock(&mut db), Some(EXE), Some(enable)).is_err());
                assert_eq!(db, before);
            }
        }

        #[test]
        fn second_verb_or_commit_failure_leaves_both_unchanged() {
            for fail_on in [KEYS[1], "commit"] {
                let mut db = Entries::new();
                for enable in [true, false] {
                    let before = db.clone();
                    let mut tx = mock(&mut db);
                    tx.fail_on = fail_on;
                    assert!(apply(tx, Some(EXE), Some(enable)).is_err());
                    assert_eq!(db, before);
                    apply(mock(&mut db), Some(EXE), Some(enable)).unwrap();
                }
            }
        }
    }
}

#[cfg(all(windows, not(feature = "store-msix")))]
mod registry {
    use super::menu::{Entry, Registry, LABEL, OWNER};
    use crate::disk::{err, Fault, R};
    use std::{
        io,
        ptr::{null, null_mut},
    };
    use windows_sys::Win32::{
        Foundation::{
            CloseHandle, ERROR_FILE_NOT_FOUND, ERROR_MORE_DATA, ERROR_PATH_NOT_FOUND,
            ERROR_SUCCESS, HANDLE, INVALID_HANDLE_VALUE,
        },
        Storage::FileSystem::{CommitTransaction, CreateTransaction, RollbackTransaction},
        System::Registry::*,
        UI::Shell::{SHChangeNotify, SHCNE_ASSOCCHANGED, SHCNF_FLUSHNOWAIT, SHCNF_IDLIST},
    };

    const MARKER: &str = "FileMindOwner";

    fn wide(s: &str) -> Vec<u16> {
        s.encode_utf16().chain([0]).collect()
    }

    fn failure(e: io::Error) -> Fault {
        let Fault(code, message) = e.into();
        Fault(code, format!("无法访问当前用户的右键菜单设置。{message}"))
    }

    fn check(code: u32) -> R<()> {
        if code == ERROR_SUCCESS {
            Ok(())
        } else {
            Err(failure(io::Error::from_raw_os_error(code as i32)))
        }
    }

    struct Key(HKEY);

    impl Drop for Key {
        fn drop(&mut self) {
            unsafe {
                RegCloseKey(self.0);
            }
        }
    }

    impl Key {
        // Missing and malformed values are distinct when counting foreign data.
        // None of our valid values can be empty. Bound reads of untrusted data.
        fn value(&self, name: &str) -> R<Option<String>> {
            let mut data = vec![0u16; 32768];
            let mut bytes = (data.len() * 2) as u32;
            let mut kind = 0;
            let code = unsafe {
                RegQueryValueExW(
                    self.0,
                    wide(name).as_ptr(),
                    null(),
                    &mut kind,
                    data.as_mut_ptr().cast(),
                    &mut bytes,
                )
            };
            match code {
                ERROR_FILE_NOT_FOUND => return Ok(None),
                ERROR_MORE_DATA => return Ok(Some(String::new())),
                _ => check(code)?,
            }
            data.truncate(bytes as usize / 2);
            if kind != REG_SZ || bytes % 2 != 0 || data.pop() != Some(0) {
                return Ok(Some(String::new()));
            }
            Ok(Some(String::from_utf16(&data).unwrap_or_default()))
        }

        fn extra(&self, subkeys: u32, values: u32) -> R<bool> {
            let (mut children, mut count) = (0, 0);
            check(unsafe {
                RegQueryInfoKeyW(
                    self.0,
                    null_mut(),
                    null_mut(),
                    null(),
                    &mut children,
                    null_mut(),
                    null_mut(),
                    &mut count,
                    null_mut(),
                    null_mut(),
                    null_mut(),
                    null_mut(),
                )
            })?;
            Ok((children, count) != (subkeys, values))
        }

        fn put(&self, name: &str, value: &str) -> R<()> {
            let data = wide(value);
            check(unsafe {
                RegSetValueExW(
                    self.0,
                    wide(name).as_ptr(),
                    0,
                    REG_SZ,
                    data.as_ptr().cast(),
                    (data.len() * 2) as u32,
                )
            })
        }
    }

    pub struct Transaction {
        handle: HANDLE,
        committed: bool,
    }

    impl Drop for Transaction {
        fn drop(&mut self) {
            if self.handle.is_null() {
                return;
            }
            unsafe {
                if !self.committed {
                    RollbackTransaction(self.handle);
                }
                CloseHandle(self.handle);
            }
        }
    }

    impl Transaction {
        pub fn new(writing: bool) -> Self {
            // Status must work even with KTM disabled (ERROR_RM_NOT_ACTIVE).
            // Probe transaction availability before any write. Never retry
            // or switch modes after a mutation or a failed commit.
            let direct = Self {
                handle: null_mut(),
                committed: false,
            };
            if !writing {
                return direct;
            }
            let handle = unsafe { CreateTransaction(null_mut(), null_mut(), 0, 0, 0, 0, null()) };
            if handle == INVALID_HANDLE_VALUE {
                return direct;
            }
            let transaction = Self {
                handle,
                committed: false,
            };
            if super::menu::KEYS
                .iter()
                .all(|path| transaction.open(path).is_ok())
            {
                transaction
            } else {
                direct
            }
        }

        fn open(&self, path: &str) -> R<Option<Key>> {
            let mut key = null_mut();
            let code = unsafe {
                if self.handle.is_null() {
                    RegOpenKeyExW(
                        HKEY_CURRENT_USER,
                        wide(path).as_ptr(),
                        0,
                        KEY_READ,
                        &mut key,
                    )
                } else {
                    RegOpenKeyTransactedW(
                        HKEY_CURRENT_USER,
                        wide(path).as_ptr(),
                        0,
                        KEY_READ,
                        &mut key,
                        self.handle,
                        null(),
                    )
                }
            };
            if matches!(code, ERROR_FILE_NOT_FOUND | ERROR_PATH_NOT_FOUND) {
                return Ok(None);
            }
            check(code)?;
            Ok(Some(Key(key)))
        }

        fn create(&self, path: &str) -> R<(Key, bool)> {
            let mut key = null_mut();
            let mut disposition = 0;
            check(unsafe {
                if self.handle.is_null() {
                    RegCreateKeyExW(
                        HKEY_CURRENT_USER,
                        wide(path).as_ptr(),
                        0,
                        null(),
                        REG_OPTION_NON_VOLATILE,
                        KEY_QUERY_VALUE | KEY_SET_VALUE,
                        null(),
                        &mut key,
                        &mut disposition,
                    )
                } else {
                    RegCreateKeyTransactedW(
                        HKEY_CURRENT_USER,
                        wide(path).as_ptr(),
                        0,
                        null(),
                        REG_OPTION_NON_VOLATILE,
                        KEY_QUERY_VALUE | KEY_SET_VALUE,
                        null(),
                        &mut key,
                        &mut disposition,
                        self.handle,
                        null(),
                    )
                }
            })?;
            Ok((Key(key), disposition == REG_CREATED_NEW_KEY))
        }

        fn delete(&self, path: &str) -> R<()> {
            let code = unsafe {
                if self.handle.is_null() {
                    RegDeleteKeyW(HKEY_CURRENT_USER, wide(path).as_ptr())
                } else {
                    RegDeleteKeyTransactedW(
                        HKEY_CURRENT_USER,
                        wide(path).as_ptr(),
                        0,
                        0,
                        self.handle,
                        null(),
                    )
                }
            };
            match code {
                ERROR_FILE_NOT_FOUND | ERROR_PATH_NOT_FOUND => Ok(()),
                _ => check(code),
            }
        }
    }

    impl Registry for Transaction {
        fn read(&self, path: &str) -> R<Option<Entry>> {
            let Some(key) = self.open(path)? else {
                return Ok(None);
            };
            let owner = key.value(MARKER)?;
            if owner.as_deref() != Some(OWNER) {
                return Ok(Some(Entry {
                    owner,
                    ..Default::default()
                }));
            }
            let label = key.value("")?;
            let icon = key.value("Icon")?;
            let child = self.open(&format!(r"{path}\command"))?;
            let values = 1 + label.is_some() as u32 + icon.is_some() as u32;
            let mut extra = key.extra(child.is_some() as u32, values)?;
            let command = if let Some(child) = child {
                let command = child.value("")?;
                extra |= child.extra(0, command.is_some() as u32)?;
                command
            } else {
                None
            };
            Ok(Some(Entry {
                owner,
                label,
                icon,
                command,
                extra,
            }))
        }

        fn install(&mut self, path: &str, command: &str, icon: &str, new: bool) -> R<()> {
            let (key, created) = self.create(path)?;
            if created != new || (!created && key.value(MARKER)?.as_deref() != Some(OWNER)) {
                return err("SOURCE_CHANGED", "右键菜单已变化，请重新检查");
            }
            if created {
                key.put(MARKER, OWNER)?;
            }
            key.put("", LABEL)?;
            key.put("Icon", icon)?;
            self.create(&format!(r"{path}\command"))?.0.put("", command)
        }

        fn remove(&mut self, path: &str) -> R<()> {
            // Non-recursive deletes; never remove Directory, Background or shell.
            self.delete(&format!(r"{path}\command"))?;
            self.delete(path)
        }

        fn commit(mut self) -> R<()> {
            if !self.handle.is_null() && unsafe { CommitTransaction(self.handle) } == 0 {
                return Err(failure(io::Error::last_os_error()));
            }
            self.committed = true;
            unsafe {
                SHChangeNotify(
                    SHCNE_ASSOCCHANGED as i32,
                    SHCNF_IDLIST | SHCNF_FLUSHNOWAIT,
                    null(),
                    null(),
                );
            }
            Ok(())
        }
    }
}
