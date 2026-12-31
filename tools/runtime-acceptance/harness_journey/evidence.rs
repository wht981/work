#[test]
fn h5_catalog_evidence() {
    each(|core, db, s, c, path| {
        let allowed = [(c.source_id, path)];
        let evidence = |client: &ClientObservation<'_>, model, now| {
            core.harness_catalog_evidence(now, s, model, &allowed, client)
        };
        let current = evidence(c, "A", NOW).unwrap();
        assert_eq!(current.scope, *s);
        assert_eq!(current.capability_revision, Some(1));
        assert_eq!(current.model_id.as_deref(), Some("A"));
        assert!(current.readable && !current.executable);
        assert!(evidence(c, "B", NOW).is_err());
        assert!(evidence(c, "A", EXP).is_err());
        for (account, generation, revision, online) in [
            (Some("other"), s.generation, 1, true),
            (c.account_id, s.generation + 1, 1, true),
            (c.account_id, s.generation, 2, true),
            (c.account_id, s.generation, 1, false),
        ] {
            let other = ClientObservation {
                account_id: account,
                generation,
                online,
                model: c
                    .model
                    .as_ref()
                    .map(|m| ModelObservation { revision, ..*m }),
                ..*c
            };
            assert!(evidence(&other, "A", NOW).is_err());
        }
        assert_eq!(db.count("SELECT count(*) FROM harness_route"), 0);
        assert_eq!(db.count("SELECT count(*) FROM harness_caps"), 1);
    });
}
