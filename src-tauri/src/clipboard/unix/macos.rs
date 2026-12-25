use super::{local_files, too_large, MAX_BYTES, MAX_PATHS};
use crate::disk::{err, Fault, R};
use std::{path::PathBuf, process::Command};
use tauri::AppHandle;

// Use the system JavaScript bridge, like platform::recycle. Pass paths only as
// argv, never as AppleScript/JavaScript source. No Finder automation required.
const WRITE: &str = r#"
ObjC.import('AppKit')
function run(argv) {
    const text = argv.shift() === 'text'
    const objects = $.NSMutableArray.array
    if (text) objects.addObject($(argv.join('\n')))
    else argv.forEach(p => objects.addObject($.NSURL.fileURLWithPath(p)))
    const board = $.NSPasteboard.generalPasteboard
    const owner = board.clearContents
    if (!board.writeObjects(objects) || board.changeCount !== owner)
        throw Error('Pasteboard write failed')
    return String(owner)
}"#;

const READ: &str = r#"
ObjC.import('AppKit')
function run(argv) {
    const board = $.NSPasteboard.generalPasteboard
    const before = board.changeCount
    if (String(before) === argv[0]) return 'own'
    const items = board.pasteboardItems
    const urls = []
    let size = 0
    if (items && items.count > Number(argv[1])) return 'limit'
    for (let i = 0; items && i < items.count; i++) {
        const str = items.objectAtIndex(i).stringForType($.NSPasteboardTypeFileURL)
        if (!str || !str.length) continue
        size += str.length
        if (size > Number(argv[2])) return 'limit'
        urls.push(ObjC.unwrap(str))
    }
    if (board.changeCount !== before) throw Error('Pasteboard changed')
    return JSON.stringify(urls)
}"#;

fn unavailable() -> Fault {
    Fault("IO_ERROR", "无法确认系统剪贴板内容，请重新复制".into())
}

fn run(cmd: &mut Command) -> R<String> {
    let out = cmd.output().map_err(|_| unavailable())?;
    if !out.status.success() {
        return Err(unavailable());
    }
    if out.stdout.len() > MAX_BYTES {
        return Err(too_large());
    }
    String::from_utf8(out.stdout).map_err(|_| unavailable())
}

pub(super) fn write(_: &AppHandle, paths: &[PathBuf], text: bool) -> R<String> {
    let out = run(Command::new("/usr/bin/osascript")
        .args([
            "-l",
            "JavaScript",
            "-e",
            WRITE,
            if text { "text" } else { "files" },
        ])
        .args(paths))?;
    if out.trim().parse::<u64>().is_err() {
        return err("IO_ERROR", "无法确认系统剪贴板状态，请重新复制");
    }
    Ok(out.trim().into())
}

pub(super) fn read(_: &AppHandle, own: Option<&str>) -> R<(bool, Vec<PathBuf>)> {
    let out = run(Command::new("/usr/bin/osascript")
        .args(["-l", "JavaScript", "-e", READ, own.unwrap_or("")])
        .arg(MAX_PATHS.to_string())
        .arg(MAX_BYTES.to_string()))?;
    match out.trim() {
        "own" => Ok((true, Vec::new())),
        "limit" => Err(too_large()),
        json => {
            let urls: Vec<String> = serde_json::from_str(json).map_err(|_| unavailable())?;
            Ok((false, local_files(urls.iter().map(String::as_str))?))
        }
    }
}
