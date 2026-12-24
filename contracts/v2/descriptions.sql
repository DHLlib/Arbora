-- Applied inside the first confirmed description write in a v1 project.
-- The identity snapshot prevents a replacement or copied map inheriting text.
CREATE TABLE directory_descriptions (
  node_id TEXT PRIMARY KEY NOT NULL REFERENCES nodes(id) ON DELETE RESTRICT,
  description TEXT NOT NULL CHECK(length(description) BETWEEN 1 AND 4096),
  directory_key TEXT NOT NULL CHECK(length(directory_key)>0)
) STRICT;
PRAGMA user_version = 2;
