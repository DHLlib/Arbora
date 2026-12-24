"""Synthetic FileMind maps only. Run with python -B tests/test_filemind_map.py."""

import json
from pathlib import Path
import sqlite3
import subprocess
import sys
import tempfile
import unittest


REPO = Path(__file__).resolve().parents[1]
sys.path.insert(0, str(REPO / "tools"))
import filemind_map as cli


SCHEMA = (REPO / "contracts/v1/index.sql").read_text(encoding="utf-8")
UPGRADE = (REPO / "contracts/v2/descriptions.sql").read_text(encoding="utf-8")


class MapTest(unittest.TestCase):
    def setUp(self):
        tmp = tempfile.TemporaryDirectory()
        self.addCleanup(tmp.cleanup)
        self.root = Path(tmp.name) / "中文 项目 #100%"
        self.root.mkdir()
        self.index = self.root / ".filemind"
        self.db = sqlite3.connect(self.index)
        self.addCleanup(self.db.close)
        self.db.executescript(SCHEMA + """
            INSERT INTO nodes(id,parent_id,sort_key,kind,name,name_key,scan,file_key) VALUES
            ('r',NULL,0,'directory','.','.','complete','root-key'),
            ('d','r',1,'directory','目录','目录','complete','dir-key'),
            ('u','d',1,'url','参考资料.url','参考资料.URL','complete','file-key');
            INSERT INTO project VALUES(1,'project','r',8);
            UPDATE nodes SET container='摘录', container_key='摘录',
                container_file_key='folder-key',custom_title='旧标题' WHERE id='u';
            INSERT INTO nodes(id,parent_id,sort_key,kind,name,name_key,scan) VALUES
            ('t','u',1,'text','阅读笔记.txt','阅读笔记.TXT','complete');
        """)

    def query(self, *args):
        self.db.commit()
        return cli.run([str(self.root), *args])

    def command(self, *args, error=None):
        self.db.commit()
        run = subprocess.run([sys.executable, "-B", str(REPO / "tools/filemind_map.py"),
                              str(self.root), *args], capture_output=True, timeout=15)
        self.assertEqual(run.stderr, b"")
        self.assertEqual(run.returncode, int(error is not None), run.stdout)
        value = json.loads(run.stdout.decode("utf-8"))
        self.assertEqual(value["ok"], error is None)
        if error:
            self.assertEqual(value["code"], error)
        return value

    def failure(self, code, *args):
        with self.assertRaises(cli.QueryError) as exc:
            self.query(*args)
        self.assertEqual(exc.exception.code, code)

    def test_real_paths_and_names(self):
        root = self.command("root")
        self.assertEqual(root["rootName"], self.root.name)
        self.assertEqual(root["items"][0]["name"], self.root.name)
        self.assertEqual(root["items"][0]["relativePath"], ".")
        self.assertEqual(root["revision"], 8)
        self.assertFalse(root["partial"])
        self.assertEqual(self.query("children")["items"][0]["id"], "d")
        owner = self.query("get", "--path", "目录/摘录")
        self.assertEqual(owner["targetPart"], "container")
        self.assertEqual(owner["items"][0]["relativePath"], "目录/参考资料.url")
        child = self.command("get", "--path", r".\目录\摘录\阅读笔记.txt")["items"][0]
        self.assertEqual(child["relativePath"], "目录/摘录/阅读笔记.txt")
        self.assertEqual(child["parentId"], "u")
        self.assertEqual(child, self.query("get", "--id", "t")["items"][0])
        self.assertEqual([child], self.query("children", "--id", "u")["items"])
        self.assertEqual([child], self.query("children", "--path", "目录/摘录")["items"])
        self.assertEqual([child], self.query("search", "TXT")["items"])
        self.assertEqual(self.query("search", "摘录")["items"], owner["items"])
        self.assertEqual(self.query("search", "旧标题")["items"], [])
        self.assertEqual(self.query("search", "100%")["items"], root["items"])
        self.failure("NOT_FOUND", "get", "--path", "目录/参考资料.url/阅读笔记.txt")
        self.failure("NOT_FOUND", "get", "--id", "unknown")

    def test_legacy_without_ignored_is_unchanged(self):
        self.db.executescript("""
            ALTER TABLE issues DROP COLUMN ignored;
            INSERT INTO issues VALUES('m','t','self','missing','缺失','[]');
            INSERT INTO operations(id,phase,steps_json,updated_at) VALUES('o','prepared','{}','now');
        """)
        (self.root / "未收录.txt").write_text("不可搜索的正文", encoding="utf-8")
        before = self.snapshot()
        item = self.command("issues")["items"][0]
        self.assertFalse(item["ignored"])
        self.assertEqual(item["paths"], ["目录/摘录/阅读笔记.txt"])
        self.assertEqual(self.query("search", "不可搜索")["items"], [])
        page = self.query("map")
        self.assertEqual(page["schemaVersion"], 1)
        self.assertTrue(all(n["directoryDescription"] is None for n in page["items"]))
        self.assertEqual(before, self.snapshot())

    def snapshot(self):
        return {p.name: (p.stat().st_mtime_ns, p.read_bytes()) for p in self.root.iterdir()}

    def test_v2_description_identity_and_search(self):
        self.db.executescript("BEGIN;\n" + UPGRADE + """
            INSERT INTO directory_descriptions VALUES
            ('d','目录用途','dir-key'), ('u','摘录用途','folder-key'), ('r','总览','root-key');
            COMMIT;
        """)
        before = self.snapshot()
        results = self.command("search", "用途")
        self.assertEqual(results["schemaVersion"], 2)
        self.assertEqual({n["id"]: n["descriptionPart"] for n in results["items"]},
                         {"u": "container", "d": "self"})
        self.assertEqual(self.query("root")["items"][0]["directoryDescription"], "总览")
        self.assertEqual(before, self.snapshot())
        for key, expected, state in [("file-key", "folder-key", "ok"), ("", "folder-key", "ok"),
                                      (None, "folder-key", "ok"), ("folder-key", "folder-key", "conflict"),
                                      ("folder-key", "folder-key", "missing"),
                                      ("folder-key", "folder-key", "inaccessible")]:
            with self.subTest(key=key, state=state):
                self.db.execute("UPDATE nodes SET state=?,container_file_key=? WHERE id='u'", (state, key))
                self.db.execute("UPDATE directory_descriptions SET directory_key=? WHERE node_id='u'", (expected,))
                item = self.query("get", "--id", "u")["items"][0]
                self.assertTrue(item["descriptionPending"])
                self.assertIsNone(item["directoryDescription"])
                self.assertEqual(self.query("search", "摘录用途")["items"], [])
        self.db.execute("UPDATE nodes SET file_key='new-key' WHERE id='d'")
        self.assertEqual(self.query("search", "目录用途")["items"], [])
        self.assertTrue(self.query("get", "--id", "d")["items"][0]["descriptionPending"])
        self.db.executescript("""
            PRAGMA ignore_check_constraints=ON;
            UPDATE nodes SET file_key='' WHERE id='d';
            UPDATE directory_descriptions SET directory_key='' WHERE node_id='d';
        """)
        self.assertEqual(self.query("search", "目录用途")["items"], [])

    def test_unknown_schema_and_unkeyed_descriptions(self):
        self.db.execute("PRAGMA user_version=3")
        self.command("root", error="UNSUPPORTED_VERSION")
        self.db.execute("PRAGMA user_version=2")
        self.command("root", error="INDEX_INVALID")
        self.db.executescript("""
            CREATE TABLE directory_descriptions(node_id TEXT PRIMARY KEY,description TEXT NOT NULL);
            INSERT INTO directory_descriptions VALUES('d','不可展示');
        """)
        self.failure("INDEX_INVALID", "root")
        self.db.execute("PRAGMA user_version=1")
        self.assertTrue(self.query("get", "--id", "d")["items"][0]["descriptionPending"])
        self.assertEqual(self.query("search", "不可展示")["items"], [])
        self.db.execute("PRAGMA application_id=0")
        self.command("map", error="INDEX_INVALID")

    def test_coverage_conflicts_missing_and_ignored(self):
        self.db.executescript("""
            UPDATE nodes SET state='missing' WHERE id='u';
            INSERT INTO issues VALUES('a','u','container','missing','伴生目录缺失','[]',1),
                ('b',NULL,'project','interrupted','中断','["暂存/项目"]',0),
                ('c','d','self','ambiguous','冲突','[]',0);
        """)
        page = self.query("map")
        self.assertFalse(page["partial"])
        self.assertTrue(page["hasConflicts"])
        self.assertFalse(page["hasMore"])
        self.assertEqual((page["issueCount"], page["ignoredIssueCount"]), (3, 1))
        nodes = {n["id"]: n for n in page["items"]}
        self.assertTrue(nodes["u"]["issues"][0]["ignored"])
        self.assertFalse(nodes["u"]["hiddenByMissing"])
        self.assertTrue(nodes["t"]["hiddenByMissing"])
        self.assertEqual(nodes["t"]["ancestorProblemId"], "u")
        issues = self.pages("issues")
        self.assertEqual(issues[0]["paths"], ["目录/摘录"])
        self.assertEqual(issues[1]["paths"], ["暂存/项目"])
        self.assertTrue(issues[0]["ignored"])
        self.db.executescript("""
            DELETE FROM issues;
            UPDATE nodes SET state='ok';
            INSERT INTO nodes(id,parent_id,sort_key,kind,name,name_key,index_mode,scan) VALUES
            ('x','r',1,'directory','仅登记','X','entryOnly','excluded'),
            ('y','r',2,'directory','按需','Y','lazy','unscanned'),
            ('z','r',3,'directory','不完整','Z','full','incomplete');
        """)
        empty = self.query("children", "--id", "x")
        self.assertTrue(empty["partial"])
        self.assertEqual(empty["uncompletedDirectories"], 3)
        self.assertEqual(empty["parent"]["scan"], "excluded")
        self.assertEqual(empty["items"], [])
        self.assertFalse(empty["hasConflicts"])

    def pages(self, *args, limit=1):
        args = [*args, "--limit", str(limit)]
        cursor, items = [], []
        for _ in range(100):
            page = self.query(*args, *cursor)
            self.assertEqual(page["hasMore"], page["nextCursor"] is not None)
            items.extend(page["items"])
            if not page["hasMore"]:
                return items
            cursor = ["--cursor", page["nextCursor"]]
        self.fail("分页未结束")

    def test_keyset_paging_and_revision(self):
        self.db.executescript("""
            INSERT INTO nodes(id,parent_id,sort_key,kind,name,name_key,scan) VALUES
            ('a','r',1,'text','阅读笔记.txt','阅读笔记.TXT','complete'),
            ('b','r',0,'text','另一个.txt','另一个.TXT','complete');
        """)
        self.assertEqual([n["id"] for n in self.pages("children")], ["b", "a", "d"])
        self.assertEqual([n["id"] for n in self.pages("search", ".txt")], ["b", "a", "t"])
        token = self.query("search", ".txt", "--limit", "1")["nextCursor"]
        cursor = ["--limit", "1", "--cursor", token]
        self.failure("CURSOR_STALE", "map", *cursor)
        self.failure("CURSOR_STALE", "search", "txt", *cursor)
        self.failure("CURSOR_STALE", "search", ".txt", "--cursor", token)
        self.failure("CURSOR_STALE", "children", "--cursor", "???")
        self.db.execute("UPDATE project SET revision=9")
        self.failure("CURSOR_STALE", "search", ".txt", *cursor)

    def test_large_map_and_deep_tree(self):
        insert = """INSERT INTO nodes(id,parent_id,sort_key,kind,name,name_key,scan)
            VALUES(?, ?, 1, 'directory', ?, ?, 'complete')"""
        self.db.executemany(insert, ((str(i), "r", str(i), str(i)) for i in range(10000)))
        ids = [n["id"] for n in self.pages("map", limit=500)]
        self.assertEqual(len(ids), 10004)
        self.assertEqual(ids, sorted(set(ids)))
        self.db.executemany(insert, ((f"deep{i:04}", f"deep{i-1:04}" if i else "u", "深", "深")
                                     for i in range(4096)))
        node = self.query("get", "--id", "deep4095")["items"][0]
        self.assertEqual(node["relativePath"], "目录/摘录" + "/深" * 4096)
        self.db.execute("UPDATE nodes SET state='missing' WHERE id='d'")
        nodes = self.pages("map", limit=500)
        deep = [n for n in nodes if n["id"].startswith("deep")]
        self.assertEqual(len(deep), 4096)
        for i, entry in enumerate(deep, 1):
            self.assertEqual(entry["relativePath"], "目录/摘录" + "/深" * i)
            self.assertTrue(entry["hiddenByMissing"])
            self.assertEqual(entry["ancestorProblemId"], "d")

    def test_bad_paths_cycles_and_orphans(self):
        for path in ("", "..", "../x", "/绝对", "C:\\x", r"\\host\share", "a//b",
                     "目录/./摘录", "a:b", "nul.txt", "x.", ".filemind"):
            self.failure("INVALID_PATH", "get", "--path", path)
        self.db.executescript("""
            PRAGMA foreign_keys=OFF;
            DROP TRIGGER nodes_update_guard;
            UPDATE nodes SET parent_id='u' WHERE id='d';
        """)
        self.command("map", error="INDEX_INVALID")
        self.db.execute("UPDATE nodes SET parent_id='absent' WHERE id='d'")
        self.failure("INDEX_INVALID", "get", "--id", "t")
        self.db.execute("UPDATE nodes SET parent_id='r',name='NUL.txt' WHERE id='d'")
        self.failure("INDEX_INVALID", "search", "笔记")

    def test_no_creation_or_recovery(self):
        self.command("map", "--limit", "501", error="INVALID_ARGUMENT")
        self.db.close()
        self.index.unlink()
        with self.assertRaises(FileNotFoundError):
            cli.run([str(self.root), "root"])
        self.assertEqual(list(self.root.iterdir()), [])
        self.index.write_bytes(b"not sqlite")
        with self.assertRaises(cli.QueryError):
            cli.run([str(self.root), "map"])
        self.assertEqual(self.index.read_bytes(), b"not sqlite")

    def test_read_only_even_without_query_only_and_no_sidecar_recovery(self):
        db = cli.open_index(self.root)
        try:
            with self.assertRaises(sqlite3.OperationalError):
                db.execute("UPDATE project SET revision=0")
            cli.Map(db, self.root)
            self.assertEqual(db.execute("PRAGMA query_only").fetchone()[0], 1)
            self.assertEqual(db.execute("PRAGMA temp_store").fetchone()[0], 2)
        finally:
            db.close()
        journal = self.root / ".filemind-journal"
        journal.write_bytes(b"interrupted")
        before = self.snapshot()
        self.failure("INDEX_BUSY", "map")
        self.assertEqual(before, self.snapshot())
        journal.unlink()
        self.db.execute("PRAGMA journal_mode=WAL").fetchone()
        before = self.snapshot()
        self.failure("INDEX_INVALID", "root")
        self.assertEqual(before, self.snapshot())

    def test_invalid_issue_and_unsafe_schema(self):
        self.db.execute("""INSERT INTO issues VALUES
            ('bad',NULL,'project','interrupted','中断','["../外部"]',1)""")
        self.command("issues", error="INDEX_INVALID")
        self.db.executescript("""
            DROP TABLE issues;
            CREATE VIEW issues AS SELECT id,id AS node_id,'self' AS part,'missing' AS reason,
                name AS message,'[]' AS paths_json FROM nodes;
        """)
        self.command("root", error="INDEX_INVALID")


if __name__ == "__main__":
    unittest.main()
