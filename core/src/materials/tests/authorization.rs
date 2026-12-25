use super::fixtures::{SourceMock, TestScope};
use super::{inspect_plain, open_db, register_one, unique_snapshot, TestAccess};
use crate::materials::{DenyAllAccess, Failure, MaterialsDomain};
use handoff::api::files::{BrowseMaterials, InspectLocation, ReadMaterial, SelectReference};

#[test]
fn r6_auth_before_peek_fetch_and_existence_oracle() {
    let db = open_db();
    let access = TestAccess::allow_all();
    let domain = MaterialsDomain::with_access(&db, "local", &access);
    let reg = register_one(
        &db,
        "r6-reg",
        unique_snapshot("r6-sel", "r6-obj", "C", Some("甲😀乙"), "r6"),
    );
    let scope = TestScope::granted("host-1", "root-1", None);
    let location = inspect_plain(&db, &scope, &SourceMock::new(), &reg.source.id, 1, "r6-loc");
    let ref_view = domain
        .select_reference(&SelectReference {
            request_id: "r6-used".into(),
            material_id: reg.material.id.clone(),
            version_id: reg.version.id.clone(),
            expected_revision: 1,
            start: Some(1),
            end: Some(3),
        })
        .unwrap();
    let deny = DenyAllAccess;
    let unauthorized = MaterialsDomain::with_access(&db, "intruder", &deny);
    let source_read = SourceMock::new();
    let existing_req = ReadMaterial {
        location_id: location.id.clone(),
        location_revision: 1,
        reference_id: ref_view.reference.id.clone(),
        expected_revision: 1,
    };
    let missing_req = ReadMaterial {
        reference_id: "reference-does-not-exist".into(),
        ..existing_req.clone()
    };
    assert!(matches!(
        unauthorized.read_material(
            "r6-read-existing",
            &existing_req,
            &scope,
            Some(&source_read)
        ),
        Err(Failure::Denied)
    ));
    assert!(matches!(
        unauthorized.read_material("r6-read-missing", &missing_req, &scope, Some(&source_read)),
        Err(Failure::Denied)
    ));
    assert_eq!(source_read.read_calls(), 0);
    // 无权者不能凭同号/新号区分台账存在性：均 Denied 而非 Conflict。
    assert!(matches!(
        unauthorized.select_reference(&SelectReference {
            request_id: "r6-used".into(),
            material_id: reg.material.id.clone(),
            version_id: reg.version.id.clone(),
            expected_revision: 1,
            start: None,
            end: None,
        }),
        Err(Failure::Denied)
    ));
    assert!(matches!(
        unauthorized.select_reference(&SelectReference {
            request_id: "r6-fresh".into(),
            material_id: reg.material.id.clone(),
            version_id: reg.version.id.clone(),
            expected_revision: 1,
            start: None,
            end: None,
        }),
        Err(Failure::Denied)
    ));
    let inspect_req = InspectLocation {
        source_id: reg.source.id.clone(),
        source_revision: 1,
        candidate_id: "dir-1".into(),
        scope_id: "scope-1".into(),
        project_id: None,
        harness_id: None,
    };
    assert!(matches!(
        unauthorized.inspect_location(
            "r6-loc",
            &inspect_req,
            &scope,
            Some(&SourceMock::new()),
            None
        ),
        Err(Failure::Denied)
    ));
    assert!(matches!(
        unauthorized.inspect_location(
            "r6-loc-fresh",
            &inspect_req,
            &scope,
            Some(&SourceMock::new()),
            None
        ),
        Err(Failure::Denied)
    ));
    assert!(matches!(
        unauthorized.browse_materials(&BrowseMaterials {
            source_id: reg.source.id.clone(),
            material_id: None,
            version_ids: None,
        }),
        Err(Failure::Denied)
    ));
    assert!(matches!(
        unauthorized.browse_materials(&BrowseMaterials {
            source_id: "source-missing".into(),
            material_id: None,
            version_ids: None,
        }),
        Err(Failure::Denied)
    ));

    // 只撤回当前主体的外读许可。每次拒绝都停在首次授权，不再调用读取端口。
    access.deny_action("ReadMaterial");
    let before = access.calls();
    for input in [&existing_req, &missing_req] {
        assert!(matches!(
            domain.read_material("r6-denied", input, &scope, Some(&source_read)),
            Err(Failure::Denied)
        ));
    }
    assert_eq!(access.calls() - before, 2);
    assert_eq!(source_read.read_calls(), 0);
}
