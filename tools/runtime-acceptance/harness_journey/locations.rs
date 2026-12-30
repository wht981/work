#[test]
fn h4_locations() {
    each(|core, db, s, c, path| {
        let allowed = [(c.source_id, path)];
        let first = c.at_location(path, "install-1", "manifest");
        let alias_path = path.with_file_name("alias");
        let alias = c.at_location(&alias_path, "install-1", "manifest");
        let candidates = ClientObservation::installation_candidates(&allowed, &[first, alias]);
        assert_eq!(candidates[0].installation_id(), Some("install-1"));
        assert_eq!(candidates[1].duplicate_of(), Some(0));
        assert!(core
            .harness_pin_installation(NOW, s, &candidates[0])
            .is_err());
        let facts = ScopeFacts {
            online: true,
            compatible: true,
            bounded: true,
            host_id: "host".into(),
            root_id: "root".into(),
            directory_id: "dir".into(),
            ..Default::default()
        };
        let fresh = core
            .harness_select_scope(&s.chat_id, &s.harness_id, None, facts)
            .unwrap();
        for (identity, version) in [("install-2", "manifest"), ("install-1", "other")] {
            let mut pin = core
                .harness_pin_installation(NOW, &fresh, &candidates[0])
                .unwrap();
            let view = core
                .harness_discover_installation(NOW, &mut pin, &candidates[0], None)
                .unwrap();
            assert!(view.authenticated && !view.executable && view.actions.is_empty());
            let replacement = c.at_location(path, identity, version);
            let changed = ClientObservation::installation_candidates(&allowed, &[replacement]);
            assert!(core
                .harness_discover_installation(NOW, &mut pin, &changed[0], None)
                .is_err());
            assert!(core
                .harness_discover_installation(NOW, &mut pin, &candidates[0], None)
                .is_err());
        }
        let missing = ClientObservation {
            executable: None,
            model: None,
            ..*c
        };
        let lost = missing.at_location(path, "install-1", "manifest");
        let unavailable = ClientObservation::installation_candidates(&allowed, &[lost]);
        assert!(unavailable[0].missing());
        assert!(core
            .harness_pin_installation(NOW, &fresh, &unavailable[0])
            .is_err());
        assert_eq!(db.count("SELECT count(*) FROM harness_route"), 0);
    });
}
