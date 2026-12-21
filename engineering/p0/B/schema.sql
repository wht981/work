-- 本地合成样例。不可变的事件引用和可单独删除的证据内容分开存放。
PRAGMA foreign_keys = ON;
CREATE TABLE IF NOT EXISTS events (
    seq INTEGER PRIMARY KEY,
    id TEXT NOT NULL UNIQUE,
    kind TEXT NOT NULL,
    project TEXT NOT NULL,
    digest TEXT NOT NULL,
    data TEXT NOT NULL CHECK (json_valid(data))
);
CREATE TABLE IF NOT EXISTS bodies (
    event TEXT PRIMARY KEY NOT NULL REFERENCES events(id),
    finding TEXT NOT NULL,
    basis TEXT NOT NULL
);

-- 只有核对过上一版的 version 事件推进当前版本。报告到达顺序不参与。
CREATE VIEW IF NOT EXISTS versions AS
SELECT id, project, data ->> 'artifact' AS artifact, data ->> 'revision' AS revision,
       data ->> 'source' AS source, data ->> 'run' AS run,
       seq = max(seq) OVER (PARTITION BY project, data ->> 'artifact') AS current
FROM events WHERE kind = 'version';

CREATE VIEW IF NOT EXISTS judgments AS
SELECT seq, id, data ->> 'question' AS question, data ->> 'version' AS version,
       data ->> 'verdict' AS verdict, data ->> 'reason' AS reason,
       data ->> 'prior' AS prior,
       seq = max(seq) OVER (PARTITION BY data ->> 'question') AS effective
FROM events WHERE kind = 'judge';

-- 以问题为单位等待。意见只在展开时读取，缺失依据不会吞掉问题。
CREATE VIEW IF NOT EXISTS needs_me AS
SELECT q.project, q.id, v.id AS version, q.data ->> 'reason' AS reason, j.id AS prior
FROM events q JOIN versions v ON v.id = q.data ->> 'version'
LEFT JOIN judgments j ON j.question = q.id AND j.effective
WHERE q.kind = 'ask' AND v.current AND (j.id IS NULL OR j.verdict = '重议');

CREATE VIEW IF NOT EXISTS unknown_runs AS
SELECT r.project, r.id, d.id AS delegation, d.data ->> 'who' AS who,
       d.data ->> 'scope' AS scope, r.data ->> 'external' AS external,
       r.data ->> 'at' AS accepted, l.data ->> 'at' AS last_seen,
       l.data ->> 'reason' AS reason
FROM events r JOIN events d ON d.id = r.data ->> 'delegation'
JOIN events l ON l.data ->> 'run' = r.id AND l.kind = 'lost'
WHERE r.kind = 'run' AND NOT EXISTS (
    SELECT 1 FROM events c WHERE c.kind = 'reconciled' AND c.data ->> 'run' = r.id
);

CREATE VIEW IF NOT EXISTS evidence AS
SELECT e.seq, e.id, e.kind, e.project, e.data ->> 'version' AS version,
       e.data ->> 'question' AS question, e.data ->> 'source' AS source,
       e.data ->> 'run' AS run, b.finding, b.basis, b.event IS NULL AS withdrawn
FROM events e LEFT JOIN bodies b ON b.event = e.id
WHERE e.kind IN ('report', 'test');
