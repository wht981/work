use handoff::api::{delivery::*, project::*, ApiError};
use records::{compose::SessionPrincipal, delivery::*, Core};
use rusqlite::Connection;
use std::{cell::Cell, fs, path::PathBuf};

const NOW: &str = "2027-01-01T00:00:00Z";
const CHECK: &str = "离线回归";

pub struct Source(pub Cell<usize>);
impl EvidenceSource for Source {
    fn verify(&self, report: &Report, claim: &EvidenceClaim) -> Result<bool, ApiError> {
        self.0.set(self.0.get() + 1);
        Ok(report.id == format!("report-{}", claim.version)
            && claim.target_id == "artifact"
            && claim.criterion == CHECK
            && claim.method == "ci"
            && claim.finding == "pass")
    }
}
impl Clock for Source {
    fn now(&self) -> String {
        NOW.into()
    }
}

pub struct Case {
    dir: PathBuf,
    pub user: SessionPrincipal,
    pub source: Source,
}

impl Drop for Case {
    fn drop(&mut self) {
        fs::remove_dir_all(&self.dir).unwrap();
    }
}

impl Case {
    pub fn new(name: &str) -> Self {
        let dir = std::env::temp_dir().join(format!("work-b5-{name}-{}", std::process::id()));
        fs::create_dir(&dir).unwrap();
        let case = Self {
            dir,
            user: SessionPrincipal::for_user(
                "owner",
                "source",
                "account",
                "profile",
                "archive",
                "local",
                &["read", "write", "external_read"],
            ),
            source: Source(Cell::new(0)),
        };
        drop(case.open());
        case.observe("v1");
        case
    }

    pub fn open(&self) -> Core {
        Core::open(&self.dir.join("records.db")).unwrap()
    }

    // Only the trusted catalog API ingests synthetic observations. Close Core
    // before changing the catalog, then reopen it for the next user action.
    pub fn observe(&self, version: &str) {
        let mut db = Connection::open(self.dir.join("records.db")).unwrap();
        let api = DeliveryApi::new("owner");
        api.ingest_artifact(&mut db, "artifact").unwrap();
        api.ingest_artifact_version(
            &mut db,
            &format!("av-{version}"),
            "artifact",
            version,
            None,
            None,
        )
        .unwrap();
        api.confirm_current_version(&mut db, "artifact", version)
            .unwrap();
        api.ingest_report(
            &mut db,
            &Report {
                id: format!("report-{version}"),
                source_id: "source".into(),
                account_id: "account".into(),
                external_id: "result".into(),
                event_id: format!("event-{version}"),
                observed_at: NOW.into(),
                recorded_at: NOW.into(),
                text_ref: None,
                state: "available".into(),
                revision: 1,
            },
        )
        .unwrap();
    }

    pub fn review(&self, input: ReviewInput<'_>) -> ReviewChecklist {
        let db = Connection::open_with_flags(
            self.dir.join("records.db"),
            rusqlite::OpenFlags::SQLITE_OPEN_READ_ONLY,
        )
        .unwrap();
        DeliveryApi::new("owner")
            .review_checklist(&db, &self.user.delivery_access(), &[input])
            .unwrap()
    }

    pub fn task(&self, core: &Core, name: &str) -> Task {
        core.compose_create_task(
            &self.user,
            &CreateTask {
                request_id: format!("create-{name}"),
                title: name.into(),
                criteria: CHECK.into(),
                review_required: true,
                goal_ids: vec![],
                parent_id: None,
                parent_revision: None,
            },
        )
        .unwrap()
    }

    pub fn current(&self, core: &Core, task: &Task) -> Task {
        let mut rows = core
            .compose_read_task(
                &self.user,
                &ReadTask {
                    task_id: Some(task.id.clone()),
                    goal_id: None,
                    include_archived: false,
                },
            )
            .unwrap();
        assert_eq!(rows.len(), 1);
        rows.remove(0).task
    }

    pub fn view(&self, core: &Core, id: &str) -> DeliveryView {
        let mut rows = core
            .compose_delivery_read(
                &self.user,
                &ReadDeliveries {
                    delivery_ids: Some(vec![id.into()]),
                    task_id: None,
                    after: None,
                    limit: 10,
                    include_history: true,
                },
            )
            .unwrap()
            .deliveries;
        assert_eq!(rows.len(), 1);
        rows.remove(0)
    }

    pub fn register(
        &self,
        core: &mut Core,
        key: &str,
        tasks: &[&Task],
        version: &str,
        old: Option<&Delivery>,
    ) -> DeliveryView {
        let request = RegisterDelivery {
            request_id: format!("register-{key}"),
            report_ids: vec![format!("report-{version}")],
            artifact_version_ids: vec![format!("av-{version}")],
            recipient_id: "owner".into(),
            criteria: CHECK.into(),
            task_ids: tasks.iter().map(|t| t.id.clone()).collect(),
            supersedes_id: old.map(|d| d.id.clone()),
            expected_revision: old.map(|d| d.revision),
        };
        let out = core
            .compose_delivery_register(&self.user, &self.source, &request)
            .unwrap();
        assert_eq!(out.delivery.task_ids, request.task_ids);
        assert_eq!(out.delivery.version, version);
        assert_eq!(out.points[0].target_id, "artifact");
        let p = &out.points[0];
        let link = LinkEvidence {
            request_id: format!("link-{key}"),
            delivery_id: out.delivery.id.clone(),
            expected_revision: out.delivery.revision,
            report_id: request.report_ids[0].clone(),
            target_id: p.target_id.clone(),
            version: p.version.clone(),
            criterion: p.criterion.clone(),
            method: "ci".into(),
            finding: "pass".into(),
            supersedes_id: None,
            reason: None,
        };
        let result = core
            .compose_delivery_link_evidence(&self.user, &self.source, &self.source, &link)
            .unwrap();
        assert_eq!(
            core.compose_delivery_link_evidence(&self.user, &self.source, &self.source, &link)
                .unwrap(),
            result
        );
        self.view(core, &out.delivery.id)
    }
}

pub fn change(task: &Task, intent: &str) -> ChangeTask {
    ChangeTask {
        request_id: format!("{intent}-{}-{}", task.id, task.revision),
        task_id: task.id.clone(),
        expected_revision: task.revision,
        intent: intent.into(),
        reason: None,
        basis_id: None,
        basis_revision: None,
        version: None,
    }
}

pub fn start(task: &Task) -> ChangeTask {
    ChangeTask {
        basis_id: Some(format!("take-{}", task.revision)),
        basis_revision: Some(1),
        ..change(task, "start")
    }
}

pub fn submit(task: &Task, d: &Delivery) -> ChangeTask {
    ChangeTask {
        basis_id: Some(d.id.clone()),
        basis_revision: Some(d.revision),
        version: Some(d.version.clone()),
        ..change(task, "submit")
    }
}

pub fn send_back(task: &Task, decision: &Decision) -> ChangeTask {
    ChangeTask {
        basis_id: Some(decision.id.clone()),
        basis_revision: Some(decision.revision),
        reason: Some(decision.reason.clone()),
        ..change(task, "return")
    }
}

pub fn decide(view: &DeliveryView, action: &str) -> RecordDecision {
    let p = &view.points[0].point;
    RecordDecision {
        request_id: format!("{action}-{}-{}", p.id, p.revision),
        point_ids: vec![p.id.clone()],
        expected_revisions: vec![p.revision],
        delivery_ids: vec![p.delivery_id.clone()],
        target_ids: vec![p.target_id.clone()],
        versions: vec![p.version.clone()],
        criterion: p.criterion.clone(),
        action: action.into(),
        evidence_ids: vec![view.evidence[0].id.clone()],
        reason: "核对离线回归结果".into(),
        supersedes_ids: None,
    }
}
