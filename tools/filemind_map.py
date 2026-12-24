"""Query a FileMind index without opening a FileMind session."""

import argparse
import base64
import json
from pathlib import Path
import re
import sqlite3
import stat
import sys
from contextlib import closing
from functools import lru_cache


class QueryError(Exception):
    def __init__(self, code, message):
        self.code = code
        super().__init__(message)


def require(condition, message="索引结构或记录无效"):
    if not condition:
        raise QueryError("INDEX_INVALID", message)


def valid_name(name):
    return (isinstance(name, str) and name and not name.endswith((" ", "."))
            and not re.search(r'[\x00-\x1f\\/:*?"<>|]', name)
            and not re.fullmatch(r"CON|PRN|AUX|NUL|CONIN\$|CONOUT\$|(?:COM|LPT)[0-9¹²³]",
                                 name.split(".")[0].rstrip().upper()))


def components(path, *, hint=False):
    if path == ".":
        return []
    parts = path.replace("\\", "/").removeprefix("./").split("/")
    if any(not valid_name(p) or (not hint and p.lower().startswith(".filemind")) for p in parts):
        raise QueryError("INDEX_INVALID" if hint else "INVALID_PATH", "需要有效的项目内相对路径")
    return parts


def open_index(root):
    path = root / ".filemind"
    info = path.lstat()
    require(stat.S_ISREG(info.st_mode) and not (
        getattr(info, "st_file_attributes", 0) & stat.FILE_ATTRIBUTE_REPARSE_POINT
    ), "索引必须是普通文件")
    # SQLite can create shared memory even for a read-only WAL connection.
    with path.open("rb") as index:
        header = index.read(20)
        require(header[:16] == b"SQLite format 3\x00" and header[18:] == b"\x01\x01",
                "需要 SQLite 回滚日志格式")
    for suffix in ("-journal", "-wal", "-shm"):
        try:
            path.with_name(path.name + suffix).lstat()
        except FileNotFoundError:
            continue
        raise QueryError("INDEX_BUSY", "存在日志或共享内存，请稍后重试")
    return sqlite3.connect(path.as_uri() + "?mode=ro", uri=True, timeout=1, isolation_level=None)


def columns(db, tables, table):
    # Only ordinary, stored columns. Never query a view or a virtual table.
    if table not in tables:
        return set()
    require(tables[table] == "table")
    return {r[1] for r in db.execute(f"PRAGMA main.table_xinfo({table})") if r[6] == 0}


class Map:
    def __init__(self, db, root):
        self.db = db
        db.row_factory = sqlite3.Row
        db.execute("PRAGMA query_only=ON")
        db.execute("PRAGMA temp_store=MEMORY")
        db.execute("BEGIN")
        require(db.execute("PRAGMA application_id").fetchone()[0] == 0x464D4E44, "非 FileMind 索引")
        self.version = db.execute("PRAGMA user_version").fetchone()[0]
        if self.version not in (1, 2):
            raise QueryError("UNSUPPORTED_VERSION", "仅支持 FileMind 索引 v1 和 v2")
        # Older SQLite versions reject the v1 json_valid CHECK under trusted_schema=OFF.
        # Parse the schema first, then disable trust before any table query.
        tables = {r["name"]: r["type"] for r in db.execute("PRAGMA main.table_list")}
        db.execute("PRAGMA trusted_schema=OFF")
        require(columns(db, tables, "project") >= {"singleton", "project_id", "root_id", "revision"})
        require(columns(db, tables, "nodes") >= set(
            "id parent_id sort_key kind name container version state index_mode scan file_key container_file_key".split()))
        issues = columns(db, tables, "issues")
        require(issues >= {"id", "node_id", "part", "reason", "message", "paths_json"})
        self.ignored = "ignored" if "ignored" in issues else "0"
        desc = columns(db, tables, "directory_descriptions")
        require(self.version == 1 or {"node_id", "description", "directory_key"} <= desc,
                "v2 缺少目录描述表或身份字段")
        projects = db.execute("SELECT singleton,project_id,root_id,revision FROM project LIMIT 2").fetchall()
        require(len(projects) == 1 and projects[0]["singleton"] == 1)
        _, self.project, self.root, self.revision = projects[0]
        require(self.project and self.root and isinstance(self.revision, int) and self.revision >= 0)
        self.root_name = root.name or root.anchor
        roots = db.execute("SELECT id,name,kind FROM nodes WHERE parent_id IS NULL LIMIT 2").fetchall()
        require(len(roots) == 1 and tuple(roots[0]) == (self.root, ".", "directory"), "根节点无效")

        # Use the same gated value in searches and results. Never return the identity keys.
        join, value, present = "", "NULL", "0"
        if desc:
            require({"node_id", "description"} <= desc)
            join = "LEFT JOIN directory_descriptions d ON d.node_id=n.id"
            present = "d.node_id IS NOT NULL"
            if self.version == 2:
                value = """CASE WHEN n.state='ok' AND d.directory_key<>''
                    AND d.directory_key COLLATE BINARY=CASE WHEN n.kind='directory' THEN n.file_key
                        WHEN n.container IS NOT NULL THEN n.container_file_key END
                    THEN d.description END"""
        self.nodes = f"""SELECT n.id,n.parent_id,n.sort_key,n.kind,n.name,n.container,
            n.version,n.state,n.index_mode,n.scan,{value} AS description,{present} AS has_description
            FROM nodes n {join}"""
        self.issues = f"SELECT id,node_id,part,reason,message,paths_json,{self.ignored} AS ignored FROM issues"
        # Only keep expanded paths for the direct parents needed by this page.
        self.branches = {None: ("", False, None)}
        self.warnings = lru_cache(maxsize=None)(self._warnings)

    def summary(self):
        total, gaps, conflicts = self.db.execute("""SELECT count(*),
            count(*) FILTER (WHERE (kind='directory' OR container IS NOT NULL) AND scan!='complete'),
            count(*) FILTER (WHERE state='conflict') FROM nodes""").fetchone()
        count, ignored, conflict_issues = self.db.execute(f"""SELECT count(*),
            count(*) FILTER (WHERE {self.ignored}=1),
            count(*) FILTER (WHERE reason IN ('ambiguous','replaced')) FROM issues""").fetchone()
        return dict(schemaVersion=self.version, projectId=self.project, revision=self.revision,
                    rootId=self.root, rootName=self.root_name, nodeCount=total,
                    partial=bool(gaps), uncompletedDirectories=gaps,
                    hasConflicts=bool(conflicts or conflict_issues),
                    issueCount=count, ignoredIssueCount=ignored)

    def node(self, uid):
        row = self.db.execute(self.nodes + " WHERE n.id=?", (uid,)).fetchone()
        require(row is not None, "引用的节点不存在")
        return row

    def _warnings(self, uid):
        return [self.issue(r) for r in self.db.execute(
            self.issues + " WHERE node_id=? ORDER BY id", (uid,))]

    def issue(self, row):
        paths = json.loads(row["paths_json"])
        require(isinstance(paths, list) and all(isinstance(p, str) for p in paths))
        require(row["ignored"] in (0, 1))
        return dict(issueId=row["id"], nodeId=row["node_id"], part=row["part"],
                    reason=row["reason"], message=row["message"], ignored=bool(row["ignored"]),
                    paths=["/".join(components(p, hint=True)) or "." for p in paths])

    def target(self, args):
        if args.id is not None:
            if not self.db.execute("SELECT 1 FROM nodes WHERE id=?", (args.id,)).fetchone():
                raise QueryError("NOT_FOUND", "地图中没有该 ID")
            return self.node(args.id), "self"
        row, part = self.node(self.root), "self"
        for name in components(args.path):
            if row["kind"] != "directory" and part != "container":
                raise QueryError("NOT_FOUND", "文件名不能用作目录，请使用伴生目录名")
            matches = self.db.execute(self.nodes + """
                WHERE n.parent_id=? AND (n.name=? OR n.container=?) LIMIT 2""",
                (row["id"], name, name)).fetchall()
            if not matches:
                raise QueryError("NOT_FOUND", "地图中未收录此路径，磁盘状态未知")
            require(len(matches) == 1, "路径归属冲突")
            row = matches[0]
            part = "container" if row["container"] == name else "self"
        return row, part

    def check_node(self, row):
        uid, name, folder = row["id"], row["name"], row["container"]
        require(uid and (row["parent_id"] is None) == (uid == self.root), "节点或根 ID 无效")
        if uid != self.root:
            require(valid_name(name) and not name.lower().startswith(".filemind"), "非法节点名称")
        if folder is not None:
            require(row["kind"] != "directory" and valid_name(folder) and folder != name
                    and not folder.lower().startswith(".filemind"), "非法伴生目录")
        missing = {w["part"] for w in self.warnings(uid) if w["reason"] == "missing"}
        if row["state"] == "missing" and not missing:
            missing.add("self")
        return missing

    def branch(self, parent):
        # Walk upwards without recursion. A cached prefix has already reached the root.
        if parent in self.branches:
            return self.branches[parent]
        uid, parts, seen = parent, [], set()
        hidden, problem = False, None
        while uid not in self.branches:
            require(uid not in seen, "父链循环")
            seen.add(uid)
            node = self.node(uid)
            missing = self.check_node(node)
            folder = node["name"] if node["kind"] == "directory" else node["container"]
            require(folder and node["index_mode"] != "entryOnly", "上级不能容纳子项")
            hidden |= bool(missing & {"self", "container"})
            if problem is None and (node["state"] != "ok" or self.warnings(uid) or node["scan"] != "complete"):
                problem = uid
            if uid != self.root:
                parts.append(folder + "/")
            uid = node["parent_id"]
        prefix, blocked, ancestor = self.branches[uid]
        self.branches[parent] = (prefix + "".join(reversed(parts)), hidden or blocked, problem or ancestor)
        return self.branches[parent]

    def view(self, row):
        missing = self.check_node(row)
        prefix, hidden, problem = self.branch(row["parent_id"])
        root = row["id"] == self.root
        folder = row["container"]
        return dict(id=row["id"], parentId=row["parent_id"], sortKey=row["sort_key"],
                    name=self.root_name if root else row["name"], kind=row["kind"],
                    relativePath="." if root else prefix + row["name"],
                    container=folder, containerPath=prefix + folder if folder else None,
                    directoryDescription=row["description"],
                    descriptionPart=("container" if folder else "self") if row["has_description"] else None,
                    descriptionPending=bool(row["has_description"] and row["description"] is None),
                    version=row["version"], state=row["state"], indexMode=row["index_mode"],
                    scan=row["scan"], hiddenByMissing=hidden or "self" in missing, ancestorProblemId=problem,
                    issues=self.warnings(row["id"]))

    def issue_view(self, row):
        item = self.issue(row)
        if not item["paths"] and item["nodeId"] and item["part"] != "project":
            node = self.view(self.node(item["nodeId"]))
            path = node["containerPath" if item["part"] == "container" else "relativePath"]
            if path:
                item["paths"] = [path]
        return item

    def query(self, args):
        result = dict(ok=True, **self.summary(), hasMore=False, nextCursor=None)
        command = args.command
        if command == "root":
            result["items"] = [self.view(self.node(self.root))]
            return result
        if command in ("get", "children"):
            row, result["targetPart"] = self.target(args)
            if command == "get":
                result["items"] = [self.view(row)]
                return result
            result["parent"] = self.view(row)

        sql, params, key, view = self.nodes, {}, ["id"], self.view
        if command == "children":
            params["parent"] = row["id"]
            sql += " WHERE n.parent_id=:parent"
            key = ["sort_key", "id"]
        elif command == "search":
            if not args.query.strip():
                raise QueryError("INVALID_ARGUMENT", "搜索词不能为空")
            params.update(q=args.query, root=self.root_name)
            sql = f"""SELECT *,lower(CASE WHEN parent_id IS NULL THEN :root ELSE name END) AS search_name
                FROM ({sql}) WHERE instr(search_name,lower(:q)) OR instr(lower(container),lower(:q))
                OR instr(lower(description),lower(:q))"""
            key = ["search_name", "id"]
        elif command == "issues":
            sql, view = self.issues, self.issue_view

        scope = [self.version, self.project, self.root, self.root_name, self.revision,
                 command, params.copy(), args.limit]
        order = ",".join(key)
        sql = f"SELECT * FROM ({sql})"
        if args.cursor is not None:
            last = decode_cursor(args.cursor, scope, key)
            params.update(zip(key, last))
            sql += f" WHERE ({order}) > (:{',:'.join(key)})"
        params["limit"] = args.limit + 1
        rows = self.db.execute(sql + f" ORDER BY {order} LIMIT :limit", params).fetchall()
        if len(rows) > args.limit:
            rows.pop()
            result["hasMore"] = True
            token = json.dumps([scope, [rows[-1][k] for k in key]], ensure_ascii=False)
            result["nextCursor"] = base64.urlsafe_b64encode(token.encode()).decode()
        result["items"] = [view(r) for r in rows]
        return result


def decode_cursor(token, scope, key):
    try:
        saved, last = json.loads(base64.b64decode(token, altchars=b"-_", validate=True))
        if saved == scope and isinstance(last, list) and len(last) == len(key):
            if key[0] == "sort_key":
                if type(last[0]) is int and -2**63 <= last[0] < 2**63 and isinstance(last[1], str):
                    return last
            elif all(isinstance(v, str) for v in last):
                return last
    except (TypeError, ValueError, RecursionError):
        pass
    raise QueryError("CURSOR_STALE", "游标无效、查询条件或地图版本已变化，请重新查询")


class Parser(argparse.ArgumentParser):
    def error(self, message):
        raise QueryError("INVALID_ARGUMENT", message)


def parse(argv):
    parser = Parser(description="只读查询已有的 FileMind 地图，输出 UTF-8 JSON")
    parser.add_argument("project", help="包含 .filemind 的根目录")
    commands = parser.add_subparsers(dest="command", required=True)
    for name in ("root", "get", "children", "search", "map", "issues"):
        cmd = commands.add_parser(name)
        if name in ("get", "children"):
            group = cmd.add_mutually_exclusive_group(required=name == "get")
            group.add_argument("--id")
            group.add_argument("--path", default=".", help="项目内真实相对路径")
        if name == "search":
            cmd.add_argument("query")
        if name not in ("root", "get"):
            cmd.add_argument("--limit", type=int, default=100)
            cmd.add_argument("--cursor")
    args = parser.parse_args(argv)
    if not args.project or not 1 <= getattr(args, "limit", 1) <= 500:
        parser.error("请提供项目根目录，页大小为 1–500")
    return args


def run(argv):
    args = parse(argv)
    root = Path(args.project).resolve(strict=True)
    with closing(open_index(root)) as db:
        return Map(db, root).query(args)


def main():
    try:
        result = run(sys.argv[1:])
        output = json.dumps(result, ensure_ascii=False).encode("utf-8")
    except QueryError as exc:
        result = dict(ok=False, code=exc.code, message=str(exc))
    except (OSError, RuntimeError):
        result = dict(ok=False, code="INDEX_UNAVAILABLE", message="无法访问根目录或已有 .filemind")
    except sqlite3.OperationalError as exc:
        if getattr(exc, "sqlite_errorcode", None) in (5, 6):
            result = dict(ok=False, code="INDEX_BUSY", message="索引正忙，请稍后重试")
        else:
            result = dict(ok=False, code="INDEX_INVALID", message="无法读取索引")
    except (sqlite3.Error, ValueError, TypeError, OverflowError):
        result = dict(ok=False, code="INDEX_INVALID", message="索引损坏或格式不兼容")
    else:
        sys.stdout.buffer.write(output + b"\n")
        return 0
    sys.stdout.buffer.write(json.dumps(result, ensure_ascii=False).encode("utf-8", "backslashreplace") + b"\n")
    return 1


if __name__ == "__main__":
    sys.exit(main())
