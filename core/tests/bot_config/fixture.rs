use handoff::api::coordination::ParticipantChanged;
use records::Core;
use rusqlite::{Connection, OpenFlags};
use std::path::PathBuf;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::Arc;

#[derive(Clone, Default)]
pub struct Calls(Arc<AtomicUsize>);

impl Calls {
    fn record(&self) {
        self.0.fetch_add(1, Ordering::SeqCst);
    }
}

impl handoff::Pool for Calls {
    fn acquire(&mut self, _: handoff::Config) -> Option<handoff::Lease> {
        self.record();
        None
    }
    fn release(&mut self, _: &handoff::Lease) {
        self.record();
    }
    fn take_exit(&mut self) -> Option<handoff::Exit> {
        self.record();
        None
    }
}

impl handoff::Connection for Calls {
    fn send(&mut self, _: &handoff::Lease, _: &handoff::Request) -> Option<String> {
        self.record();
        None
    }
    fn lookup(&mut self, _: &handoff::Request) -> Option<String> {
        self.record();
        None
    }
}

pub struct Fixture {
    dir: PathBuf,
    calls: Calls,
}

impl Drop for Fixture {
    fn drop(&mut self) {
        std::fs::remove_dir_all(&self.dir).unwrap();
    }
}

impl Fixture {
    pub fn new(label: &str) -> Self {
        let dir = std::env::temp_dir().join(format!("work-b1-{label}-{}", std::process::id()));
        std::fs::create_dir(&dir).unwrap();
        Self {
            dir,
            calls: Calls::default(),
        }
    }

    pub fn open(&self) -> Core<Calls, Calls> {
        Core::open(&self.dir.join("bot.sqlite"))
            .unwrap()
            .with_ports(self.calls.clone(), self.calls.clone())
    }

    pub fn domain_connection(&self) -> Connection {
        Connection::open_with_flags(
            self.dir.join("bot.sqlite"),
            OpenFlags::SQLITE_OPEN_READ_WRITE,
        )
        .unwrap()
    }

    fn observer(&self) -> Connection {
        Connection::open_with_flags(
            self.dir.join("bot.sqlite"),
            OpenFlags::SQLITE_OPEN_READ_ONLY,
        )
        .unwrap()
    }

    pub fn check(&self, expected: &[(&str, i64)]) {
        let db = self.observer();
        let count: i64 = db
            .query_row("SELECT count(*) FROM coordination_request", [], |row| {
                row.get(0)
            })
            .unwrap();
        assert_eq!(count, expected.len() as i64);
        let mut st = db
            .prepare("SELECT kind, payload FROM coordination_event ORDER BY seq")
            .unwrap();
        let mut rows = st.query([]).unwrap();
        for &(id, revision) in expected {
            let row = rows.next().unwrap().unwrap();
            assert_eq!(row.get::<_, String>(0).unwrap(), "ParticipantChanged");
            let event: ParticipantChanged =
                serde_json::from_str(&row.get::<_, String>(1).unwrap()).unwrap();
            assert_eq!(event.kind, "bot");
            assert_eq!((event.target_ref.as_str(), event.revision), (id, revision));
        }
        assert!(rows.next().unwrap().is_none());
        assert_eq!(self.calls.0.load(Ordering::SeqCst), 0);
    }

    // Simulate existing facts owned by other domains while Core is closed.
    pub fn seed_private_state(&self, id: &str) {
        let db = Connection::open(self.dir.join("bot.sqlite")).unwrap();
        db.execute("INSERT INTO coordination_memory
            (id,bot_id,source_ref,scope_ref,content_ref,expires_at,expires_at_ms,revision,updated_at,updated_ms,updated_seq)
            VALUES ('memo',?1,'doc','scope','private-body','2030-01-01T00:00:00Z',1893456000000,1,?2,0,1)",
            (id,super::NOW)).unwrap();
        db.execute("INSERT INTO dispatch_grant
            (id,revision,scope_id,scope_revision,authority_id,permission,expires_at,expires_at_ms,revoked,spent_by)
            VALUES ('original-grant',1,'scope',1,?1,'execute','2030-01-01T00:00:00Z',1893456000000,0,'original-run')",
            [id]).unwrap();
        db.execute("INSERT INTO dispatch_run
            (id,request_id,revision,state,actor_id,scope_id,grant_id,target_version,origin_id,bot_id,
            native_run_id,source_id,account_id,profile_id,route_ref,generation,action,created_at,writer_held)
            VALUES ('original-run','send',1,'unknown',?1,'scope','original-grant','v1','origin',?1,
            'native-marker','vendor','original-account','original-profile','route',1,'send',?2,1)",
            (id,super::NOW)).unwrap();
    }

    pub fn check_private_state(&self, id: &str) {
        let db = self.observer();
        for query in [
            "SELECT count(*),bot_id,content_ref='private-body' FROM coordination_memory",
            "SELECT count(*),authority_id,spent_by='original-run' AND revoked=0 FROM dispatch_grant",
            "SELECT count(*),bot_id,state='unknown' AND writer_held=1 AND grant_id='original-grant'
              AND native_run_id='native-marker' AND account_id='original-account' FROM dispatch_run",
        ] {
            let (n, owner, intact): (i64, String, bool) =
                db.query_row(query,[],|row| Ok((row.get(0)?,row.get(1)?,row.get(2)?))).unwrap();
            assert_eq!((n,owner.as_str(),intact),(1,id,true));
        }
        let receipt: String = db
            .query_row(
                "SELECT params || result_json FROM coordination_request WHERE request_id='copy'",
                [],
                |row| row.get(0),
            )
            .unwrap();
        for marker in [
            "private-body",
            "original-grant",
            "original-run",
            "native-marker",
            "original-account",
            "original-profile",
            "credential-marker",
        ] {
            assert!(!receipt.contains(marker));
        }
    }
}
