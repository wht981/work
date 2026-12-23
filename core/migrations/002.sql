CREATE TABLE projects (id TEXT PRIMARY KEY, name TEXT NOT NULL);
CREATE TABLE tasks (
    id TEXT PRIMARY KEY, project TEXT NOT NULL REFERENCES projects,
    title TEXT NOT NULL, current_version TEXT NOT NULL, state TEXT NOT NULL
);
INSERT INTO projects VALUES ('work','Work'), ('atlas','Atlas');
INSERT INTO tasks VALUES
 ('WK-42','work','前端','C','review'),
 ('WK-43','work','输入法','C','review'),
 ('WK-44','work','断线调查','B','unknown'),
 ('AT-42','atlas','前端','A','unselected');
CREATE TABLE reports (
    source TEXT NOT NULL, account TEXT NOT NULL, event TEXT NOT NULL,
    target TEXT NOT NULL REFERENCES tasks, version TEXT NOT NULL,
    payload TEXT NOT NULL, PRIMARY KEY(source, account, event)
);
CREATE TABLE decisions (
    revision INTEGER PRIMARY KEY, actor TEXT NOT NULL, target TEXT NOT NULL REFERENCES tasks,
    version TEXT NOT NULL, event TEXT NOT NULL, payload TEXT NOT NULL
);
CREATE TABLE grants (
    id TEXT PRIMARY KEY, request TEXT NOT NULL, revision INTEGER NOT NULL,
    expires INTEGER NOT NULL, revoked INTEGER NOT NULL, spent INTEGER NOT NULL
);
CREATE TABLE attempts (
    id TEXT PRIMARY KEY REFERENCES grants, request TEXT NOT NULL,
    writer TEXT NOT NULL, grant_revision INTEGER NOT NULL, state TEXT NOT NULL,
    lease TEXT
);
CREATE UNIQUE INDEX one_writer ON attempts(writer) WHERE state IN ('unknown','accepted');
CREATE TABLE receipts (id TEXT PRIMARY KEY REFERENCES attempts, external_id TEXT NOT NULL);
CREATE TABLE selection (id INTEGER PRIMARY KEY CHECK(id=1), event TEXT NOT NULL);
INSERT INTO selection VALUES(1,'design-c');
PRAGMA user_version=2;
