// No vendor protocol or external program names are accepted by this experiment.
use rusqlite::{params, Connection, OptionalExtension};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use std::{
    env, fs,
    io::{BufRead, BufReader, Write},
    os::unix::net::{UnixListener, UnixStream},
    process::{self, Child, ChildStdin, Command, Stdio},
    sync::mpsc::{self, Sender},
    thread,
    time::{Duration, Instant},
};

pub fn check_profile() {
    assert_eq!(env::var("WORK_QUIET").as_deref(), Ok("1"));
    assert!(fs::read_to_string("a3.fixture").is_ok_and(|text| text == "synthetic-only"));
}

#[derive(Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct Task {
    pub(crate) id: u32,
    session: u32,
    pub(crate) scope: u8,
    pub(crate) delay: u64,
    #[serde(default)]
    pub(crate) lose_ack: bool,
}

struct Slot {
    child: Child,
    input: Option<ChildStdin>,
}

impl Drop for Slot {
    fn drop(&mut self) {
        drop(self.input.take());
        let deadline = Instant::now() + Duration::from_millis(400);
        while self.child.try_wait().ok().flatten().is_none() {
            if Instant::now() >= deadline {
                let _ = self.child.kill();
                let _ = self.child.wait();
                break;
            }
            thread::sleep(Duration::from_millis(2));
        }
    }
}

enum Event {
    Reply(usize, u32, String),
    Lost(usize, u32),
    Client(UnixStream, Value),
}

fn spawn(slot: usize, tx: Sender<Event>) -> Slot {
    let exe = env::current_exe().unwrap().with_file_name("a3-host");
    let mut child = Command::new(exe)
        .args(["worker", &(slot % 2).to_string()])
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .spawn()
        .unwrap();
    let input = child.stdin.take();
    let pid = child.id();
    let out = child.stdout.take().unwrap();
    thread::spawn(move || {
        for line in BufReader::new(out).lines().map_while(Result::ok) {
            if tx.send(Event::Reply(slot, pid, line)).is_err() {
                return;
            }
        }
        let _ = tx.send(Event::Lost(slot, pid));
    });
    Slot { child, input }
}

struct Core {
    db: Connection,
    slots: Vec<Option<Slot>>,
    limit: i64,
    tx: Sender<Event>,
}

fn active_count(db: &Connection, slot: usize) -> i64 {
    db.query_row(
        "SELECT count(*) FROM runs WHERE slot=? AND status IN ('sent','accepted')",
        [slot as i64],
        |r| r.get(0),
    )
    .unwrap()
}

impl Core {
    // Explicit pressure signal for the experiment. No production TTL implied.
    fn trim(&mut self) -> Value {
        let mut released = 0;
        for (i, slot) in self.slots.iter_mut().enumerate() {
            if slot.is_some() && active_count(&self.db, i) == 0 {
                *slot = None;
                released += 1;
            }
        }
        json!({"released": released})
    }

    fn new(shared: bool, tx: Sender<Event>) -> Self {
        let db = Connection::open("runs.sqlite").unwrap();
        db.execute_batch(
            "BEGIN IMMEDIATE;
          CREATE TABLE IF NOT EXISTS runs(
            id INTEGER PRIMARY KEY, session INTEGER, scope INTEGER, payload TEXT,
            status TEXT, slot INTEGER, sent INTEGER DEFAULT 0);
          CREATE UNIQUE INDEX IF NOT EXISTS one_writer ON runs(scope,session)
            WHERE status NOT IN ('done');
          UPDATE runs SET status='unknown' WHERE status IN ('sent','accepted');
          UPDATE runs SET status='held' WHERE status='queued';
          COMMIT;",
        )
        .unwrap();
        let n = if shared { 2 } else { 8 };
        Self {
            db,
            slots: (0..n).map(|_| None).collect(),
            limit: 8 / n,
            tx,
        }
    }

    fn submit(&mut self, input: &Value) -> Value {
        let Ok(tasks) = serde_json::from_value::<Vec<Task>>(input.clone()) else {
            return json!({"error":"invalid"});
        };
        let tx = self.db.transaction().unwrap();
        let mut new = 0;
        for task in tasks {
            if task.scope > 1 || task.delay > 30000 {
                return json!({"error":"invalid"});
            }
            let payload = serde_json::to_string(&task).unwrap();
            if let Some(old) = tx
                .query_row("SELECT payload FROM runs WHERE id=?", [task.id], |r| {
                    r.get::<_, String>(0)
                })
                .optional()
                .unwrap()
            {
                if old != payload {
                    return json!({"error":"conflict"});
                }
                continue;
            }
            let busy = tx.query_row(
                "SELECT EXISTS(SELECT 1 FROM runs WHERE scope=? AND session=? AND status!='done')",
                params![task.scope, task.session], |r| r.get::<_,bool>(0),
            ).unwrap();
            if busy {
                return json!({"error":"busy"});
            }
            tx.execute(
                "INSERT INTO runs(id,session,scope,payload,status) VALUES(?,?,?,?,'queued')",
                params![task.id, task.session, task.scope, payload],
            )
            .unwrap();
            new += 1;
        }
        if tx
            .query_row(
                "SELECT count(*) FROM runs WHERE status IN ('queued','sent','accepted')",
                [],
                |r| r.get::<_, i64>(0),
            )
            .unwrap()
            > 128
        {
            return json!({"error":"capacity"});
        }
        tx.commit().unwrap();
        json!({"new":new})
    }

    fn dispatch(&mut self) {
        for (i, slot) in self.slots.iter_mut().enumerate() {
            let active = active_count(&self.db, i);
            for _ in active..self.limit {
                let task = self.db.query_row(
                    "SELECT id,payload FROM runs WHERE status='queued' AND scope=? ORDER BY id LIMIT 1",
                    [(i%2) as i64], |r| Ok((r.get::<_,u32>(0)?, r.get::<_,String>(1)?)),
                ).optional().unwrap();
                let Some((id, payload)) = task else { break };
                let worker = slot.get_or_insert_with(|| spawn(i, self.tx.clone()));
                // Commit the uncertain boundary BEFORE the write. Never retry on EOF.
                self.db
                    .execute(
                        "UPDATE runs SET status='sent',slot=?,sent=sent+1 WHERE id=?",
                        params![i as i64, id],
                    )
                    .unwrap();
                if writeln!(worker.input.as_mut().unwrap(), "{payload}").is_err() {
                    let _ = worker.child.kill();
                    break;
                }
            }
        }
    }

    fn status(&self) -> Value {
        let mut out = json!({
            "host":process::id(), "queued":0, "active":0, "accepted":0, "done":0,
            "unknown":0, "held":0, "sent":0
        });
        let mut stmt = self
            .db
            .prepare("SELECT status,count(*) FROM runs GROUP BY status")
            .unwrap();
        let mut active = 0;
        for row in stmt
            .query_map([], |r| Ok((r.get::<_, String>(0)?, r.get::<_, i64>(1)?)))
            .unwrap()
        {
            let (status, n) = row.unwrap();
            if status == "sent" || status == "accepted" {
                active += n;
            }
            out[status] = json!(n);
        }
        out["active"] = json!(active);
        out["sent"] = json!(self
            .db
            .query_row("SELECT coalesce(sum(sent),0) FROM runs", [], |r| r
                .get::<_, i64>(0))
            .unwrap());
        out["workers"] = Value::Array(
            self.slots
                .iter()
                .enumerate()
                .filter_map(|(i, s)| {
                    s.as_ref()
                        .map(|w| json!({"slot":i,"scope":i%2,"pid":w.child.id()}))
                })
                .collect(),
        );
        out
    }

    fn owns(&self, i: usize, pid: u32) -> bool {
        self.slots[i].as_ref().is_some_and(|s| s.child.id() == pid)
    }

    fn handle(&mut self, event: Event) -> bool {
        match event {
            Event::Client(mut stream, v) => {
                let op = v["op"].as_str().unwrap_or_default();
                let result = match op {
                    "status" => self.status(),
                    "trim" => self.trim(),
                    "submit" => self.submit(&v["tasks"]),
                    "fail" => {
                        let slot = v["slot"]
                            .as_u64()
                            .and_then(|n| self.slots.get_mut(n as usize))
                            .and_then(Option::as_mut);
                        if let Some(s) = slot {
                            s.child.kill().unwrap();
                            json!({"injected":true})
                        } else {
                            json!({"error":"missing"})
                        }
                    }
                    "quit" => json!({"closing":true}),
                    _ => json!({"error":"invalid"}),
                };
                let _ = writeln!(stream, "{result}");
                if op == "quit" {
                    return false;
                }
                if op != "submit" {
                    return true;
                }
            }
            Event::Lost(i, pid) if self.owns(i, pid) => {
                self.slots[i] = None;
                self.db.execute(
                    "UPDATE runs SET status='unknown' WHERE slot=? AND status IN ('sent','accepted')",
                    [i as i64],
                ).unwrap();
            }
            Event::Reply(i, pid, line) if self.owns(i, pid) => {
                let Some((kind, id)) = line.split_once(' ') else {
                    return true;
                };
                let Ok(id) = id.parse::<u32>() else {
                    return true;
                };
                let prior = match kind {
                    "accepted" => "sent",
                    "done" => "accepted",
                    _ => return true,
                };
                self.db
                    .execute(
                        "UPDATE runs SET status=? WHERE id=? AND slot=? AND status=?",
                        params![kind, id, i as i64, prior],
                    )
                    .unwrap();
                if kind == "accepted" {
                    return true;
                }
            }
            _ => return true,
        }
        self.dispatch();
        true
    }
}

pub fn listen(name: &str) -> UnixListener {
    use std::os::unix::fs::FileTypeExt;
    if let Ok(meta) = fs::symlink_metadata(name) {
        assert!(meta.file_type().is_socket());
        fs::remove_file(name).unwrap();
    }
    UnixListener::bind(name).unwrap()
}

pub fn read_request(stream: &UnixStream) -> Value {
    use std::io::Read;
    stream
        .set_read_timeout(Some(Duration::from_secs(1)))
        .unwrap();
    let mut line = String::new();
    if BufReader::new(stream.take(65536))
        .read_line(&mut line)
        .is_err()
        || !line.ends_with('\n')
    {
        return Value::Null;
    }
    serde_json::from_str(&line).unwrap_or(Value::Null)
}

pub fn serve(shared: bool) {
    let lock = fs::File::create("core.lock").unwrap();
    if lock.try_lock().is_err() {
        process::exit(23);
    }
    let listener = listen("core.sock");
    let (tx, rx) = mpsc::channel();
    let mut core = Core::new(shared, tx.clone());
    thread::spawn(move || {
        for stream in listener.incoming().map_while(Result::ok) {
            let req = read_request(&stream);
            if tx.send(Event::Client(stream, req)).is_err() {
                break;
            }
        }
    });
    for event in rx {
        if !core.handle(event) {
            break;
        }
    }
    drop(core);
    let _ = fs::remove_file("core.sock");
}
