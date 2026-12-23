CREATE TABLE reading (
    id INTEGER PRIMARY KEY CHECK(id=1),
    revision INTEGER NOT NULL,
    scene TEXT NOT NULL
);
PRAGMA user_version=1;
