CREATE TABLE materials (
    identity TEXT PRIMARY KEY,
    version TEXT NOT NULL,
    revision INTEGER NOT NULL,
    content TEXT NOT NULL
);
CREATE TABLE tombstones (
    source TEXT NOT NULL, account TEXT NOT NULL, event TEXT NOT NULL,
    target TEXT NOT NULL, version TEXT NOT NULL,
    payload TEXT NOT NULL, removed_revision INTEGER NOT NULL,
    PRIMARY KEY(source, account, event)
);
CREATE TABLE proposals (
    id INTEGER PRIMARY KEY,
    revision INTEGER NOT NULL,
    relation TEXT NOT NULL,
    events TEXT NOT NULL,
    note TEXT NOT NULL,
    accepted INTEGER NOT NULL
);
PRAGMA user_version=3;
