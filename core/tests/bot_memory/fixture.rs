use handoff::api::coordination::{Bot, ChangeBotMemory, SaveBot};
use records::compose::{CoordFactsAdapter, CoordHostInputs, SessionPrincipal};
use records::coordination::{BotConfigDraft, CoordinationDomain, MemoryDraft};
use records::Core;
use rusqlite::Connection;
use std::path::PathBuf;

pub const NOW: &str = "2026-12-25T10:00:00Z";
pub const END: &str = "2026-12-25T11:00:00Z";

pub fn owner() -> SessionPrincipal {
    SessionPrincipal::for_user(
        "u",
        "env",
        "acct",
        "profile",
        "archive",
        "scope",
        &["read", "write", "disclose"],
    )
}

pub struct Case {
    pub path: PathBuf,
    pub inputs: CoordHostInputs,
    pub bot: Bot,
    pub other: Bot,
    pub save: ChangeBotMemory,
}

impl Drop for Case {
    fn drop(&mut self) {
        std::fs::remove_dir_all(self.path.parent().unwrap()).unwrap();
    }
}

impl Case {
    pub fn new() -> Self {
        let dir = std::env::temp_dir().join(format!(
            "bot-memory-{}-{:?}",
            std::process::id(),
            std::thread::current().id()
        ));
        std::fs::create_dir(&dir).unwrap();
        let path = dir.join("case.db");
        let core = Core::open(&path).unwrap();
        let db = Connection::open(&path).unwrap();
        db.execute("INSERT INTO files_sources VALUES('src',7,'origin','external','root',NULL,'available',?1,'u','acct')",[NOW]).unwrap();
        let mut inputs = CoordHostInputs::default();
        for duty in ["review", "edit"] {
            inputs.config_drafts.insert(
                duty.into(),
                BotConfigDraft {
                    duty: duty.into(),
                    skill_refs: vec![],
                    tools: vec![],
                    harness_id: None,
                    model_ref: None,
                },
            );
        }
        let bot = config(&core, &db, &inputs, "first", None);
        let other = config(&core, &db, &inputs, "second", None);
        inputs.memory_drafts.insert(
            "draft".into(),
            MemoryDraft {
                bot_id: bot.id.clone(),
                scope_ref: "scope".into(),
                source_ref: "src".into(),
                content_ref: Some("selected-ref".into()),
                expires_at: END.into(),
            },
        );
        let save = ChangeBotMemory {
            request_id: "save".into(),
            bot_id: bot.id.clone(),
            operation: "save".into(),
            expected_revision: 0,
            memory_id: None,
            draft_ref: Some("draft".into()),
        };
        Self {
            path,
            inputs,
            bot,
            other,
            save,
        }
    }
    pub fn db(&self) -> Connection {
        Connection::open(&self.path).unwrap()
    }
    pub fn core(&self) -> Core {
        Core::open(&self.path).unwrap()
    }
}

pub fn config(
    core: &Core,
    db: &Connection,
    inputs: &CoordHostInputs,
    id: &str,
    prev: Option<&Bot>,
) -> Bot {
    let session = owner();
    let facts = CoordFactsAdapter::for_core(core, &session, inputs);
    CoordinationDomain::new(&facts)
        .save_bot(
            db,
            &session.actor_context(),
            NOW,
            &SaveBot {
                request_id: id.into(),
                bot_id: prev.map(|b| b.id.clone()),
                expected_revision: prev.map_or(0, |b| b.revision),
                name: "同名".into(),
                config_ref: if prev.is_some() { "edit" } else { "review" }.into(),
            },
        )
        .unwrap()
        .bot
}

// B3 owns selection. Supply only synthetic neighboring facts to the real
// composition entry points; re-selection advances the persisted sequence.
impl Case {
    pub fn select_chat(&self) {
        let db = self.db();
        db.execute_batch("
            INSERT INTO chat_chats(id,revision,title,state,target_revision,target_id,updated_at)
                VALUES('chat',2,'fixture','active',2,'first-target','now');
            INSERT INTO chat_selection VALUES('chat',1);
            INSERT INTO harness_env VALUES('h',1,'fixture','env','acct','profile','1','1',1);
            INSERT INTO harness_route VALUES('route','chat','h','new',1,'scope','caps',1,'model',NULL,NULL,NULL,'[]','[]');
        ").unwrap();
        for (id, bot) in [("first-target", &self.bot), ("other-target", &self.other)] {
            db.execute("INSERT INTO chat_targets(id,chat_id,route_id,bot_id,bot_config_version) VALUES(?1,'chat','route',?2,1)",[id,&bot.id]).unwrap();
        }
    }
    pub fn switch(&self, target: &str) {
        let db = self.db();
        db.execute(
            "UPDATE chat_chats SET target_id=?1,target_revision=revision+1,revision=revision+1",
            [target],
        )
        .unwrap();
        db.execute("UPDATE chat_selection SET selection=selection+1", [])
            .unwrap();
    }
    pub fn saved(&self, core: &Core) -> String {
        core.compose_change_bot_memory(&owner(), &self.inputs, NOW, &self.save, Some(7))
            .unwrap()
            .memory
            .id
    }
    pub fn revoke(&self, core: &Core) {
        // Simulate interruption after the materials commit, before Core propagates it.
        let actor = owner();
        let access = records::compose::MaterialsAccessAdapter::for_core(core, &actor, 1798192800);
        records::materials::MaterialsDomain::with_access(&self.db(), actor.actor_id(), &access)
            .revoke_source(&handoff::api::files::RevokeSource {
                request_id: "withdraw".into(),
                source_id: "src".into(),
                expected_revision: 7,
            })
            .unwrap();
    }
    pub fn assert_no_attempts(&self) {
        assert_eq!(self.db().query_row("SELECT (SELECT count(*) FROM dispatch_run)+(SELECT count(*) FROM chat_attempts)",[],|r|r.get::<_,i64>(0)).unwrap(),0);
    }
}
