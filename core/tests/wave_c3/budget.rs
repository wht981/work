use super::{
    fixture::{Case, NOW},
    page, query, rebuild, register_empty, seed,
};
use std::{collections::HashSet, time::Instant};

const LIMIT: usize = 32;

fn scan(f: &Case, anchor: &str, entry: &str, kind: &str, expected: &[String]) -> usize {
    let q = query(f, anchor, entry, LIMIT as i64);
    register_empty(f, &q);
    let t = Instant::now();
    let mut result = rebuild(f, &q).unwrap();
    let mut elapsed = t.elapsed();
    let as_of = result.page.as_of.clone();
    let mut peak = 0;
    let mut seen = HashSet::new();
    let mut pages = 0;
    let mut stamp = None;
    for chunk in expected.chunks(LIMIT) {
        pages += 1;
        let p = &result.page;
        assert_eq!(p.query_id, q.id);
        assert_eq!(p.as_of, as_of);
        assert_eq!(p.row_ids.len(), chunk.len());
        assert_eq!(result.rows.len(), chunk.len());
        for ((row, id), source) in result.rows.iter().zip(&p.row_ids).zip(chunk) {
            assert_eq!(&row.id, id);
            assert_eq!(&row.source_id, source);
            assert!(seen.insert(source));
            assert_eq!(row.source_kind, kind);
            assert!(!row.updated_at.is_empty());
            assert_eq!(stamp.get_or_insert(row.updated_at.clone()), &row.updated_at);
            assert!(row.gaps.is_empty());
        }
        let bytes = serde_json::to_vec(&(p, &result.rows)).unwrap().len();
        peak = peak.max(bytes);
        assert!(bytes <= 1024 * (chunk.len() + 1));
        let more = seen.len() < expected.len();
        assert_eq!(p.change_cursor_id.is_some(), !more);
        assert_eq!(p.page_cursor_id.is_some(), more);
        if more {
            let t = Instant::now();
            result = page(f, &q, result.page.page_cursor_id).unwrap();
            elapsed += t.elapsed();
        }
    }
    let n = expected.len();
    assert_eq!(seen.len(), n);
    assert_eq!(pages, n.div_ceil(LIMIT));
    let (issued, stored): (i64, i64) = f
        .observer()
        .query_row(
            "SELECT count(*),coalesce(sum(octet_length(snapshot_json)),0)
         FROM events_cursors WHERE query_id=?",
            [&q.id],
            |r| Ok((r.get(0)?, r.get(1)?)),
        )
        .unwrap();
    assert_eq!(issued, (pages + 1) as i64); // Includes initial empty registration.
    assert!(stored <= (1024 * n * pages) as i64);
    println!(
        "C3 {kind} rows={n} pages={pages} cursors={issued} peak_result_bytes={peak} \
         cursor_bytes={stored} query_us={}",
        elapsed.as_micros()
    );
    peak
}

fn db_bytes(f: &Case) -> i64 {
    f.count("SELECT page_count * page_size FROM pragma_page_count(), pragma_page_size()")
}

pub fn run() {
    let mut sizes = vec![33, 129];
    if std::env::var("WORK_C3_LONG").as_deref() == Ok("1") && std::env::var_os("CI").is_none() {
        sizes.push(1025);
    }
    let mut first_peaks = None;
    for n in sizes {
        let f = Case::new();
        let initial = db_bytes(&f);
        let (chat, messages) = seed::history(&f, n);
        let (project, tasks) = seed::tasks(&f, n);
        let picks = seed::Picks::default();
        let (browse, expected) = seed::materials(&f, &picks, n);
        let seeded = db_bytes(&f);
        let history_peak = scan(&f, &chat, "Chat", "Message", &messages);
        let task_peak = scan(&f, &project.id, "Task", "Task", &tasks);
        let (base_history, base_tasks) = *first_peaks.get_or_insert((history_peak, task_peak));
        assert!(history_peak <= base_history * 2 && task_peak <= base_tasks * 2);
        let t = Instant::now();
        let view = f
            .core
            .compose_materials_browse_materials(&f.user, NOW, &browse)
            .unwrap();
        let elapsed = t.elapsed();
        assert_eq!(view.source.id, browse.source_id);
        assert_eq!(view.materials.len(), n);
        assert_eq!(picks.0.get(), n);
        assert_eq!(
            expected
                .iter()
                .map(|(id, _)| id)
                .collect::<HashSet<_>>()
                .len(),
            n
        );
        for (item, (id, version)) in view.materials.iter().zip(expected) {
            assert_eq!(item.material.id, id);
            assert!(item.retained);
            assert_eq!(item.versions.len(), 1);
            assert_eq!(item.versions[0].id, version);
        }
        let bytes = serde_json::to_vec(&view).unwrap().len();
        assert!(bytes <= 1024 * (n + 1));
        let queried = db_bytes(&f);
        println!(
            "C3 db rows_per_type={n} seed_growth_bytes={} query_growth_bytes={}",
            seeded - initial,
            queried - seeded
        );
        println!(
            "C3 Material rows={n} calls=1 picks={n} result_bytes={bytes} query_us={}",
            elapsed.as_micros()
        );
    }
}
