"""Create a disposable directory, or inspect its closed Arbora map read-only."""
import argparse
import sqlite3
from contextlib import closing
from pathlib import Path

ORIGINAL = {
    "项目记录.md": "准备中",
    "设计 甲/说明.txt": "只属于甲",
    "设计 乙/说明.txt": "只属于乙",
}


def create(root):
    root.mkdir(exist_ok=False)
    for relative, content in ORIGINAL.items():
        path = root / relative
        path.parent.mkdir(exist_ok=True)
        with path.open("x", encoding="utf-8") as handle:
            handle.write(content)


def require(ok, message):
    if not ok:
        raise SystemExit(message)


def check(root):
    expected = {**ORIGINAL, "项目记录.md": "已确认"}
    for relative, content in expected.items():
        path = root / relative
        require(path.is_file() and not path.is_symlink(), f"缺失或类型不符 {relative}")
        require(path.read_text(encoding="utf-8-sig").rstrip("\n") == content, f"正文不符 {relative}")
        if path.parent != root:
            require(not (path.parent / ".filemind").exists(), "子目录中出现了额外的索引")
    index = root / ".filemind"
    require(index.is_file() and not index.is_symlink(), "项目根目录没有可检查的 .filemind")
    for suffix in ("-journal", "-wal", "-shm"):
        require(not (root / (index.name + suffix)).exists(), "请正常关闭项目后再检查，不要删除日志")
    with closing(sqlite3.connect(index.as_uri() + "?mode=ro&immutable=1", uri=True)) as db:
        db.execute("PRAGMA trusted_schema=OFF")
        require(db.execute("PRAGMA application_id").fetchone() == (0x464D4E44,), "索引标识不符")
        require(db.execute("PRAGMA user_version").fetchone() == (2,), "尚未完成目录描述升级")
        require(db.execute("PRAGMA quick_check").fetchall() == [("ok",)], "SQLite 结构异常")
        require(not db.execute("PRAGMA foreign_key_check").fetchall(), "索引关联异常")
        row = db.execute(
            "SELECT d.description FROM project p JOIN directory_descriptions d ON d.node_id=p.root_id"
        ).fetchall()
        require(row == [("验收目录",)], "根目录描述不符")
        for relative in expected:
            node, = db.execute("SELECT root_id FROM project").fetchone()
            for segment in Path(relative).parts:
                rows = db.execute(
                    "SELECT id FROM nodes WHERE parent_id=? AND name=? AND state='ok'", (node, segment)
                ).fetchall()
                require(len(rows) == 1, f"无法按原目录找到节点 {relative}")
                node = rows[0][0]


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("action", choices=("create", "check"))
    parser.add_argument("folder", type=Path)
    args = parser.parse_args()
    folder = args.folder.absolute()
    if args.action == "create":
        create(folder)
        print("已创建验收样本", folder)
    else:
        check(folder)
        print("通过磁盘正文、同名文件归属、根描述和 SQLite 检查")
