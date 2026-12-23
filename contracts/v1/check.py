"""Validate FileMind v1 docs, traces, SQLite constraints and optional TypeScript examples."""
import argparse
import json
import re
import shutil
import sqlite3
import subprocess
import tempfile
from pathlib import Path

HERE = Path(__file__).resolve().parent
ROOT = HERE.parents[1]


def read(path):
    return path.read_text(encoding="utf-8")


def check_docs():
    doc = read(ROOT / "FileMind-IPC-v1.md")
    source = read(HERE / "ipc.ts")
    for page in [doc, read(ROOT / "FileMind-Design.md")]:
        for link in re.findall(r"\]\(([^)]+)\)", page):
            if "://" not in link:
                assert (ROOT / link).is_file(), link
        assert page.count("\x60\x60\x60") % 2 == 0
    commands = set(re.findall(r"^  (\w+): Call<", source, re.M))
    events = set(re.findall(r"^  '(fm:[a-z-]+)':", source, re.M))
    faults = set(re.findall(r"'([A-Z_]+)'", source))
    documented = set(re.findall(r"^\| \x60([a-z]+_\w+|fm:[a-z-]+)\x60 \|", doc, re.M))
    assert commands | events == documented, (commands | events) ^ documented
    assert faults == set(re.findall(r"\x60([A-Z_]+)\x60", doc))
    inline = [json.loads(s) for s in re.findall(r"\x60{3}json\n(.*?)\n\x60{3}", doc, re.S)]
    assert len(inline) == 2
    print(f"Docs: {len(commands)} commands, {len(events)} events, {len(faults)} error codes")
    return {"command": "nodes_children", "args": inline[0], "reject": inline[1]}


def check_examples(rows):
    ids, jobs, plans, revisions = set(), {}, set(), {}
    for row in rows:
        if "command" in row:
            request = row["args"]["request"]
            assert ("resolve" in row) != ("reject" in row)
            result = row.get("resolve") or row["reject"]
            assert request["apiVersion"] == result["apiVersion"] == 1
            key = request["requestId"]
            assert key not in ids and key == result["requestId"]
            ids.add(key)
            if row["command"] == "change_preview" and "resolve" in row:
                assert result["data"]["op"] == request["data"]["change"]["op"]
                plans.add(result["data"]["planId"])
            if row["command"] == "change_commit":
                assert request["data"]["planId"] in plans
                if "resolve" in row:
                    jobs[result["data"]["jobId"]] = -1
        else:
            msg = row["payload"]
            assert msg["apiVersion"] == 1
            data = msg["data"]
            if row["event"] == "fm:job-changed":
                key = data["jobId"]
                assert data["seq"] > jobs[key]
                jobs[key] = data["seq"]
            if row["event"] == "fm:tree-changed":
                key = data["sessionId"]
                assert revisions.get(key, data["revision"] - 1) + 1 == data["revision"]
                revisions[key] = data["revision"]
    print(f"Trace: {len(ids)} matched requests/replies and {len(rows)-len(ids)} events")


def check_types(compiler, rows):
    # Compile literals, not widened JSON imports, so wrong discriminants are rejected.
    negatives = """
// @ts-expect-error outer request envelope is mandatory
const flat: Args<'project_state'> = {sessionId:'s1'}
// @ts-expect-error an import must use a source grant
const path: Change = {op:'import', parentId:'p', path:'C:/raw', conflict:'fail', indexMode:'full'}
// @ts-expect-error a failed job cannot omit its fault
const incomplete: Job = {sessionId:'s',jobId:'j',op:'import',state:'failed',seq:1,processed:2,total:null,bytesCopied:'0'}
// @ts-expect-error write requires an optimistic content token
const overwrite: Args<'content_write'> = {request:{apiVersion:1,requestId:'q',data:{sessionId:'s',nodeId:'t',expectedVersion:1,content:{kind:'text',text:'...'}}}}
// @ts-expect-error only plans may be committed
const directDelete: Args<'change_commit'> = {request:{apiVersion:1,requestId:'q',data:{sessionId:'s',nodeId:'t'}}}
// @ts-expect-error cross-command reply
const wrong: Success<'change_commit'> = {apiVersion:1,requestId:'q',data:{closed:true}}
"""
    with tempfile.TemporaryDirectory(prefix="filemind-types-") as tmp:
        shutil.copyfile(HERE / "ipc.ts", Path(tmp) / "ipc.ts")
        test = ("import type {Exchange, Notification, Change, Args, Job, Success} from './ipc';\n"
                "const trace = " + json.dumps(rows, ensure_ascii=False, indent=2) +
                " satisfies (Exchange | Notification)[];\n" + negatives)
        Path(tmp, "validate.ts").write_text(test, encoding="utf-8")
        executable = shutil.which(compiler) or str(Path(compiler).resolve())
        cmd = ["node", executable] if executable.endswith(".js") else [executable]
        subprocess.run(cmd + ["--strict", "--exactOptionalPropertyTypes", "--noEmit",
                              "--target", "es2022", "--module", "commonjs", "validate.ts"],
                       cwd=tmp, check=True)
    print(f"TypeScript: {len(rows)} valid messages, 6 negative type checks")


def check_database():
    db = sqlite3.connect(":memory:", isolation_level=None)
    run = db.execute
    db.executescript(read(HERE / "index.sql"))
    assert run("PRAGMA application_id").fetchone() == (0x464D4E44,)
    assert run("PRAGMA user_version").fetchone() == (1,)
    assert run("PRAGMA foreign_keys").fetchone() == (1,)
    insert = """INSERT INTO nodes(id,parent_id,sort_key,kind,name,name_key,container,container_key)
                VALUES(?,?,?,?,?,?,?,?)"""

    def add(key, parent, name, kind="directory", container=None):
        run(insert, (key, parent, 0, kind, name, name.upper(), container,
                     container.upper() if container else None))

    def blocked(call):
        try:
            call()
        except sqlite3.IntegrityError:
            return
        raise AssertionError("expected constraint violation")

    add("r", None, ".")
    add("d", "r", "核心代码")
    blocked(lambda: run("INSERT INTO project VALUES(1,'p','d',0)"))
    run("INSERT INTO project VALUES(1,'p','r',0)")
    add("link", "d", "参考资料.url", "url", "摘录")
    add("note", "link", "阅读笔记.txt", "text")
    add("ordinary", "d", "参考资料.files")
    add("core", "d", "core")
    blocked(lambda: add("other", None, "."))
    blocked(lambda: add("dup", "d", "CORE"))
    blocked(lambda: add("orphan", "unknown", "x"))
    blocked(lambda: add("child", "note", "x"))
    blocked(lambda: add("bad", "d", "../bad"))
    blocked(lambda: add("occupied", "d", "摘录"))
    blocked(lambda: add("double", "d", "abc.txt", "text", "摘录"))
    blocked(lambda: add("collide", "d", "xyz.txt", "text", "CORE"))
    blocked(lambda: run("UPDATE nodes SET parent_id='d' WHERE id='r'"))
    blocked(lambda: run("UPDATE nodes SET parent_id='link' WHERE id='d'"))
    blocked(lambda: run("DELETE FROM nodes WHERE id='link'"))
    blocked(lambda: run("UPDATE nodes SET container=NULL,container_key=NULL WHERE id='link'"))
    blocked(lambda: run("UPDATE nodes SET index_mode='entryOnly',scan='excluded' WHERE id='d'"))
    blocked(lambda: run("UPDATE nodes SET container='core',container_key='CORE' WHERE id='link'"))
    run("UPDATE nodes SET name='论文.url',name_key='论文.URL' WHERE id='link'")
    assert run("SELECT parent_id,container FROM nodes WHERE id='link'").fetchone() == ("d","摘录")
    assert run("SELECT parent_id FROM nodes WHERE id='note'").fetchone() == ("link",)

    # Adopt an ordinary directory without dropping its descendants.
    add("doc", "d", "设计.docx", "docx")
    add("x", "ordinary", "样图.png", "image")
    run("BEGIN")
    run("UPDATE nodes SET name='temp',name_key='TEMP' WHERE id='ordinary'")
    run("UPDATE nodes SET container='参考资料.files',container_key='参考资料.FILES' WHERE id='doc'")
    run("UPDATE nodes SET parent_id='doc' WHERE parent_id='ordinary'")
    run("DELETE FROM nodes WHERE id='ordinary'")
    run("COMMIT")
    assert run("SELECT parent_id FROM nodes WHERE id='x'").fetchone() == ("doc",)

    # Staging and publishing cannot leak rows on a transaction rollback.
    run("INSERT INTO jobs VALUES('j','import','running',1,'{}','2026-12-21T00:00:00Z')")
    run("INSERT INTO staged_nodes VALUES('j',0,?)", (json.dumps({"id": "pending"}),))
    run("BEGIN")
    add("pending", "d", "待发布")
    run("DELETE FROM staged_nodes")
    run("UPDATE project SET revision=revision+1")
    run("ROLLBACK")
    assert run("SELECT count(*) FROM staged_nodes").fetchone() == (1,)
    assert run("SELECT revision FROM project").fetchone() == (0,)
    assert not run("SELECT 1 FROM nodes WHERE id='pending'").fetchone()

    run("INSERT INTO issues(id,part,reason,message,paths_json) VALUES('issue-1','project','interrupted','中断操作','[]')")
    assert run("SELECT ignored FROM issues WHERE id='issue-1'").fetchone() == (0,)
    blocked(lambda: run("UPDATE issues SET ignored=2 WHERE id='issue-1'"))
    run("UPDATE issues SET ignored=1 WHERE id='issue-1'")
    assert run("SELECT count(*) FROM issues WHERE ignored=0").fetchone() == (0,)

    run("BEGIN")
    db.executemany(insert, ((f"z{i}", "r" if i == 0 else f"z{i-1}", i,
                              "directory", "层", "层", None, None) for i in range(4096)))
    blocked(lambda: run("UPDATE nodes SET parent_id='z4095' WHERE id='z0'"))
    db.executemany(insert, ((f"f{i}", "core", i, "file", f"f{i}", f"F{i}", None, None)
                             for i in range(100000)))
    run("COMMIT")
    query = """SELECT sort_key,id FROM nodes WHERE parent_id=? AND (sort_key,id)>(?,?)
               ORDER BY sort_key,id LIMIT 100"""
    first = run(query, ("core",-1,"")).fetchall()
    second = run(query, ("core",*first[-1])).fetchall()
    assert [n for n,_ in first + second] == list(range(200))
    assert any("child_order" in row[-1] for row in run("EXPLAIN QUERY PLAN "+query, ("core",0,"")))
    assert run("PRAGMA foreign_key_check").fetchall() == []
    assert run("PRAGMA integrity_check").fetchone() == ("ok",)
    print(f"SQLite {sqlite3.sqlite_version}: constraints, attach, rollback, 4096 levels, 100000 siblings, indexed pages OK")
    db.close()


if __name__ == "__main__":
    if not __debug__:
        raise SystemExit("Run without -O to enable contract assertions")
    parser = argparse.ArgumentParser()
    parser.add_argument("--tsc", help="optional tsc command or absolute path to tsc.js")
    options = parser.parse_args()
    example = check_docs()
    records = json.loads(read(HERE / "examples.json"))
    check_examples(records)
    check_database()
    if options.tsc:
        check_types(options.tsc, [*records, example])
    else:
        print("TypeScript skipped. Pass --tsc tsc to compile the messages.")
