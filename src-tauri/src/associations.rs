use std::{collections::HashMap, path::Path, sync::OnceLock};

#[derive(serde::Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct Policy {
    allow: HashMap<String, Vec<String>>,
    blocked_inner: Vec<String>,
}

fn policy() -> &'static Policy {
    static POLICY: OnceLock<Policy> = OnceLock::new();
    POLICY.get_or_init(|| {
        serde_json::from_str(include_str!("../../contracts/v1/open-types.json"))
            .expect("invalid embedded file association policy")
    })
}

/// Filename policy for checked, ordinary file nodes only. URL validation,
/// path identity and Unix executable permissions stay with their callers.
pub fn can_open(path: &Path) -> bool {
    let Some(name) = path.file_name().and_then(|n| n.to_str()) else {
        return false;
    };
    let Some((stem, ext)) = name.rsplit_once('.') else {
        return false;
    };
    // Reject alternate streams, control characters and direction overrides.
    if stem
        .trim_matches(|c: char| c == '.' || c.is_whitespace())
        .is_empty()
        || name.chars().any(|c| {
            c.is_control()
                || matches!(c, ':' | '/' | '\\' | '\u{061c}' | '\u{200b}'..='\u{200f}'
                    | '\u{2028}'..='\u{202e}' | '\u{2060}'..='\u{206f}' | '\u{feff}')
        })
    {
        return false;
    }

    let rules = policy();
    // Preserve dotted names and compound archives, but reject e.g. x.cmd.pdf.
    rules
        .allow
        .values()
        .flatten()
        .any(|e| e.eq_ignore_ascii_case(ext))
        && !stem.split('.').skip(1).any(|part| {
            rules
                .blocked_inner
                .iter()
                .any(|e| e.eq_ignore_ascii_case(part.trim()))
        })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn opens_known_types_by_basename_without_touching_disk() {
        for name in [
            "项目.exe/会议.v2.PdF",
            "照片.HEIC",
            "长片.MkV",
            "音乐.flac",
            "存档.tar.GZ",
            "报告.odt",
            "表格.CSV",
            "简报.PPT",
            "图书.epub",
        ] {
            assert!(can_open(Path::new(name)), "{name:?}");
        }
    }

    #[test]
    fn rejects_launchers_spoofs_and_ambiguous_names() {
        for name in [
            "目录.pdf/README",
            ".pdf",
            "..zip",
            "未识别.xyz",
            "链接.URL",
            "图.svg",
            "脚本.mts",
            "宏.xlsm",
            "程序.EXE",
            "图片.jpg.LnK",
            "通知.pdf.cmd",
            "报告.ps1.PDF",
            "视频.bAt .v2.MOV",
            "附件.vbs.zip",
            "伪装\u{202e}fdp.pdf",
            "图\u{200b}.png",
            "文件.pdf ",
            "文档.pdf.",
            "a\nb.pdf",
            "program.exe:stream.pdf",
        ] {
            assert!(!can_open(Path::new(name)), "{name:?}");
        }
    }

    #[test]
    fn blocked_extensions_never_enable_open_in_either_position() {
        for ext in &policy().blocked_inner {
            let ext = ext.to_ascii_uppercase();
            for name in [format!("a.pdf.{ext}"), format!("a.{ext}.pdf")] {
                assert!(!can_open(Path::new(&name)), "{name:?}");
            }
        }
    }
}
