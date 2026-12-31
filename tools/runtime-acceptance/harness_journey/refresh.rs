// Repeat the original page under a new request after a contradictory observation.
#[test]
fn h5_late_revision() {
    each(|core, db, s, c, path| {
        let allowed = [(c.source_id, path)];
        let pick = core
            .harness_preview_model(NOW, &request(s), &allowed, c)
            .unwrap();
        let mut req = RefreshHarnessCapabilities {
            request_id: "conflict".into(),
            scope_id: s.scope_id.clone(),
            selection: s.selection,
            harness_id: s.harness_id.clone(),
        };
        let mut conflict = Update {
            revision: 1,
            complete: true,
            reads: 0,
        };
        assert!(core
            .harness_refresh_capabilities(&mut conflict, NOW, &req)
            .is_err());
        req.request_id = "old-again".into();
        let mut original = Catalog::default();
        let late = core.harness_refresh_capabilities(&mut original, NOW, &req);
        let preview = core.harness_preview_model(NOW, &request(s), &allowed, c);
        assert_eq!((conflict.reads, original.reads.len()), (1, 1));
        assert!(core
            .harness_check_model(NOW, &pick, &allowed, c, None)
            .is_err());
        assert_eq!(
            (
                late.is_ok(),
                preview.is_ok(),
                db.count("SELECT count(*) FROM harness_route")
            ),
            (false, false, 1)
        );
    });
}
