use super::{full_session, now_s, open_core};
use crate::compose::MaterialsAccessAdapter;
use crate::materials::{AccessPort, AccessRequest, AccessVerdict};
use handoff::api::project::CreateProject;

#[test]
fn read_only_actor_cannot_consume_a_create_request() {
    let core = open_core();
    let writer = full_session();
    let reader = writer.clone().without_permission("write");
    let request = CreateProject {
        request_id: "project-permission".into(),
        name: "项目权限验证".into(),
        source_id: None,
        source_revision: None,
    };
    let before = core.db.total_changes();
    assert!(matches!(
        core.compose_create_project(&reader, &request),
        Err(crate::project::Failure::Denied)
    ));
    assert_eq!(core.db.total_changes(), before);
    let project = core.compose_create_project(&writer, &request).unwrap();
    assert_eq!(project.name, request.name);
    let repeated = core.compose_create_project(&writer, &request).unwrap();
    assert_eq!(repeated.id, project.id);
}

#[test]
fn material_access_requires_the_session_actor_even_without_grant_rows() {
    let core = open_core();
    let session = full_session();
    let access = MaterialsAccessAdapter::for_core(&core, &session, now_s());
    let mut request = AccessRequest {
        actor: "other".into(),
        action: "inspect".into(),
        permission: "read".into(),
        source_id: None,
        scope_id: None,
        object_id: None,
        destination_id: None,
        purpose_id: None,
    };
    let before = core.db.total_changes();
    assert!(matches!(access.authorize(&request), AccessVerdict::Denied));
    request.actor = session.actor_id().into();
    assert!(matches!(
        access.authorize(&request),
        AccessVerdict::Granted { .. }
    ));
    assert_eq!(core.db.total_changes(), before);
}
