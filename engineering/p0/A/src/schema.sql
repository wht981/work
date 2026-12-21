CREATE TABLE delivery (
  id INTEGER PRIMARY KEY CHECK(id = 1), title TEXT NOT NULL, version TEXT NOT NULL,
  draft TEXT NOT NULL, revision INTEGER NOT NULL CHECK(revision >= 0)
) STRICT;
INSERT INTO delivery VALUES (1, '输入框的回车行为', 'C', '', 0);
PRAGMA user_version = 1;
