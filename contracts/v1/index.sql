-- FileMind SQLite schema v1. 仅在空库执行，禁止直接覆盖同名文件。
-- 每条新连接重新启用 foreign_keys。项目写入由单个 Rust 写入器串行执行。
PRAGMA foreign_keys = ON;
PRAGMA journal_mode = DELETE;
PRAGMA synchronous = FULL;
BEGIN IMMEDIATE;
PRAGMA application_id = 0x464D4E44; -- FMND
PRAGMA user_version = 1;

CREATE TABLE nodes (
  id TEXT PRIMARY KEY NOT NULL,
  parent_id TEXT REFERENCES nodes(id) ON DELETE RESTRICT,
  sort_key INTEGER NOT NULL,
  kind TEXT NOT NULL CHECK (kind IN ('directory','text','docx','xlsx','pptx','image','url','file')),
  name TEXT NOT NULL CHECK (length(name)>0 AND instr(name,'/')=0 AND instr(name,char(92))=0
                             AND instr(name,':')=0 AND name<>'..'),
  name_key TEXT NOT NULL CHECK (length(name_key)>0),
  custom_title TEXT CHECK (custom_title IS NULL OR length(trim(custom_title))>0),
  container TEXT,
  container_key TEXT,
  file_key TEXT,
  container_file_key TEXT,
  collapsed INTEGER NOT NULL DEFAULT 1 CHECK (collapsed IN (0,1)),
  version INTEGER NOT NULL DEFAULT 1 CHECK (version BETWEEN 1 AND 9007199254740991),
  state TEXT NOT NULL DEFAULT 'ok' CHECK (state IN ('ok','missing','conflict','inaccessible')),
  index_mode TEXT NOT NULL DEFAULT 'full' CHECK (index_mode IN ('full','lazy','entryOnly')),
  scan TEXT NOT NULL DEFAULT 'unscanned'
       CHECK (scan IN ('unscanned','scanning','complete','excluded','incomplete')),
  CHECK ((parent_id IS NULL AND kind='directory' AND name='.' AND index_mode='full')
      OR (parent_id IS NOT NULL AND id<>parent_id AND name<>'.')),
  CHECK (kind='directory' OR index_mode='full'),
  CHECK ((index_mode='entryOnly')=(scan='excluded')),
  CHECK ((container IS NULL AND container_key IS NULL AND container_file_key IS NULL)
      OR (container IS NOT NULL AND container_key IS NOT NULL AND length(container_key)>0
        AND kind<>'directory' AND container_key<>name_key AND container NOT IN ('','.','..')
        AND instr(container,'/')=0 AND instr(container,char(92))=0 AND instr(container,':')=0))
) STRICT;

CREATE UNIQUE INDEX one_root ON nodes((1)) WHERE parent_id IS NULL;
CREATE UNIQUE INDEX sibling_names ON nodes(parent_id,name_key);
CREATE UNIQUE INDEX owner_per_container ON nodes(parent_id,container_key) WHERE container_key IS NOT NULL;
CREATE INDEX child_order ON nodes(parent_id,sort_key,id);
-- 旧版可能把 Office 锁文件写入索引。新版本打开项目时只需检查极少数候选项。
CREATE INDEX owner_file_candidates ON nodes(name_key) WHERE name_key GLOB '~$*';
-- 多个路径可以指向一个文件。身份索引不能加 UNIQUE。
CREATE INDEX file_identity ON nodes(file_key) WHERE file_key IS NOT NULL;
CREATE INDEX container_identity ON nodes(container_file_key) WHERE container_file_key IS NOT NULL;

CREATE TRIGGER nodes_insert_guard BEFORE INSERT ON nodes BEGIN
  SELECT RAISE(ABORT,'parent cannot contain children')
    WHERE NEW.parent_id IS NOT NULL AND NOT EXISTS (
      SELECT 1 FROM nodes p WHERE p.id=NEW.parent_id AND p.index_mode<>'entryOnly'
        AND (p.kind='directory' OR p.container IS NOT NULL));
  SELECT RAISE(ABORT,'entry and container collide') WHERE EXISTS (
    SELECT 1 FROM nodes n WHERE n.parent_id=NEW.parent_id AND n.name_key=NEW.container_key)
    OR EXISTS (SELECT 1 FROM nodes n WHERE n.parent_id=NEW.parent_id AND n.container_key=NEW.name_key);
END;

CREATE TRIGGER nodes_update_guard BEFORE UPDATE OF
  id,parent_id,kind,name_key,container,container_key,index_mode ON nodes BEGIN
  SELECT RAISE(ABORT,'immutable identity or root') WHERE NEW.id<>OLD.id
    OR (NEW.parent_id IS NULL)<>(OLD.parent_id IS NULL);
  SELECT RAISE(ABORT,'parent cannot contain children')
    WHERE NEW.parent_id IS NOT NULL AND NOT EXISTS (
      SELECT 1 FROM nodes p WHERE p.id=NEW.parent_id AND p.index_mode<>'entryOnly'
        AND (p.kind='directory' OR p.container IS NOT NULL));
  SELECT RAISE(ABORT,'would orphan children') WHERE
    (NEW.index_mode='entryOnly' OR (NEW.kind<>'directory' AND NEW.container IS NULL))
    AND EXISTS (SELECT 1 FROM nodes WHERE parent_id=NEW.id);
  SELECT RAISE(ABORT,'entry and container collide') WHERE EXISTS (
    SELECT 1 FROM nodes n WHERE n.id<>NEW.id AND n.parent_id=NEW.parent_id AND n.name_key=NEW.container_key)
    OR EXISTS (SELECT 1 FROM nodes n WHERE n.id<>NEW.id AND n.parent_id=NEW.parent_id AND n.container_key=NEW.name_key);
  SELECT RAISE(ABORT,'cycle') WHERE NEW.parent_id IS NOT OLD.parent_id AND EXISTS (
    WITH RECURSIVE ancestors(id) AS (
      SELECT NEW.parent_id UNION SELECT n.parent_id FROM nodes n JOIN ancestors a ON n.id=a.id
    ) SELECT 1 FROM ancestors WHERE id=NEW.id);
END;

CREATE TABLE project (
  singleton INTEGER PRIMARY KEY CHECK (singleton=1),
  project_id TEXT NOT NULL,
  root_id TEXT NOT NULL REFERENCES nodes(id) ON DELETE RESTRICT,
  revision INTEGER NOT NULL CHECK(revision BETWEEN 0 AND 9007199254740991)
) STRICT;
CREATE TRIGGER project_insert_guard BEFORE INSERT ON project BEGIN
  SELECT RAISE(ABORT,'invalid root') WHERE NOT EXISTS (
    SELECT 1 FROM nodes WHERE id=NEW.root_id AND parent_id IS NULL);
END;
CREATE TRIGGER project_update_guard BEFORE UPDATE OF root_id,project_id ON project BEGIN
  SELECT RAISE(ABORT,'immutable project');
END;

-- 未提交的导入清单与正式 nodes 隔离，恢复时只能核对经验证的项目内相对路径。
CREATE TABLE jobs (
  id TEXT PRIMARY KEY NOT NULL,
  op TEXT NOT NULL CHECK (op IN ('create','import','rename','move','trash','attach','relink','indexMode','scan')),
  state TEXT NOT NULL CHECK (state IN ('queued','running','cancelling','committing',
                                       'succeeded','failed','needsRepair','cancelled')),
  seq INTEGER NOT NULL CHECK(seq>=0),
  snapshot_json TEXT NOT NULL CHECK(json_valid(snapshot_json)),
  updated_at TEXT NOT NULL
) STRICT;
CREATE TABLE staged_nodes (
  job_id TEXT NOT NULL REFERENCES jobs(id),
  ordinal INTEGER NOT NULL,
  node_json TEXT NOT NULL CHECK(json_valid(node_json)),
  PRIMARY KEY(job_id,ordinal)
) STRICT;
CREATE TABLE operations (
  id TEXT PRIMARY KEY NOT NULL,
  job_id TEXT REFERENCES jobs(id),
  phase TEXT NOT NULL CHECK(phase IN ('prepared','diskApplied','committed','reverted','needsRepair')),
  steps_json TEXT NOT NULL CHECK(json_valid(steps_json)),
  updated_at TEXT NOT NULL
) STRICT;
CREATE INDEX unfinished ON operations(phase) WHERE phase IN ('prepared','diskApplied','needsRepair');
CREATE TABLE issues (
  id TEXT PRIMARY KEY NOT NULL,
  node_id TEXT REFERENCES nodes(id) ON DELETE SET NULL,
  part TEXT NOT NULL CHECK(part IN ('self','container','project')),
  reason TEXT NOT NULL CHECK(reason IN ('missing','ambiguous','replaced','inaccessible','interrupted','invalidIndex')),
  message TEXT NOT NULL,
  paths_json TEXT NOT NULL CHECK(json_valid(paths_json) AND json_type(paths_json)='array'),
  ignored INTEGER NOT NULL DEFAULT 0 CHECK (ignored IN (0,1))
) STRICT;
CREATE INDEX issue_nodes ON issues(node_id);
COMMIT;
