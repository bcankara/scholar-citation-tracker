//! Regression tests of the 2.3.0 data-correctness fixes. Temporary databases, invented data and
//! a local stand-in for OpenAlex only.

use std::collections::HashSet;
use std::io::{Read, Write};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};

use chrono::{DateTime, Duration, Utc};
use rusqlite::Connection;

use crate::{backfill, citers, db, export, milestones, scheduler, scholar, secrets, upkeep};

// ------------------------------------------------------------------ helpers

fn tmp(name: &str) -> PathBuf {
    let d = std::env::temp_dir().join(format!("sct-regress-{name}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&d);
    std::fs::create_dir_all(&d).unwrap();
    d
}

fn at(s: &str) -> DateTime<Utc> {
    db::parse_ts(s).unwrap()
}

fn art(key: &str, title: &str, cites: i64, ids: &str) -> scholar::Article {
    scholar::Article {
        key: key.into(),
        title: title.into(),
        authors: "A Example".into(),
        venue: String::new(),
        year: Some(2020),
        citations: cites,
        url: String::new(),
        cites_ids: ids.into(),
    }
}

fn profile(articles: Vec<scholar::Article>) -> scholar::ProfileData {
    scholar::ProfileData {
        name: "Ada Example".into(),
        stats: scholar::Stats { cit_all: articles.iter().map(|a| a.citations).sum(), since_year: 2021, ..Default::default() },
        articles,
        yearly: vec![],
    }
}

fn snap(c: &mut Connection, when: &str, articles: Vec<scholar::Article>) -> i64 {
    db::insert_snapshot(c, "P", at(when), &profile(articles)).unwrap()
}

fn rec(id: &str) -> db::CitingRecord {
    db::CitingRecord {
        citing_id: id.into(),
        citing_title: format!("An invented study number {id}"),
        citing_date: "2024-01-01".into(),
        date_precision: "day".into(),
        authors: "Bob Other".into(),
        work_type: "article".into(),
        ..Default::default()
    }
}

fn recs(from: u32, n: u32) -> Vec<db::CitingRecord> {
    (from..from + n).map(|i| rec(&format!("W{i}"))).collect()
}

fn matched(key: &str, work: &str) -> db::MatchRecord {
    db::MatchRecord {
        article_key: key.into(),
        source: Some("openalex".into()),
        external_id: Some(work.into()),
        openalex_id: Some(work.into()),
        ..Default::default()
    }
}

fn store(c: &mut Connection, key: &str, citing: &[db::CitingRecord]) -> Vec<db::CitingRecord> {
    db::store_backfill_article(c, &matched(key, &format!("W{key}")), Utc::now(), citing).unwrap()
}

fn count(c: &Connection, sql: &str) -> i64 {
    c.query_row(sql, [], |r| r.get(0)).unwrap()
}

// ------------------------------------------------------------------ a stand-in for OpenAlex

type Handler = dyn Fn(&str) -> (u16, String) + Send + Sync;

struct Stub {
    base: String,
    handler: Arc<Mutex<Arc<Handler>>>,
}

impl Stub {
    fn new(h: impl Fn(&str) -> (u16, String) + Send + Sync + 'static) -> Stub {
        let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let base = format!("http://{}", listener.local_addr().unwrap());
        let handler: Arc<Mutex<Arc<Handler>>> = Arc::new(Mutex::new(Arc::new(h)));
        let shared = handler.clone();
        std::thread::spawn(move || {
            for stream in listener.incoming() {
                let Ok(mut s) = stream else { break };
                let mut b = [0u8; 8192];
                let n = s.read(&mut b).unwrap_or(0);
                let request = String::from_utf8_lossy(&b[..n]).to_string();
                let path = request.split_whitespace().nth(1).unwrap_or("").to_string();
                let h = shared.lock().unwrap().clone();
                let (code, body) = h(&path);
                let _ = write!(
                    s,
                    "HTTP/1.1 {code} X\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
                    body.len()
                );
            }
        });
        Stub { base, handler }
    }

    fn set(&self, h: impl Fn(&str) -> (u16, String) + Send + Sync + 'static) {
        *self.handler.lock().unwrap() = Arc::new(h);
    }

    fn run(&self, path: &Path, mode: backfill::Mode) -> backfill::RunSummary {
        let http = backfill::Http::new(secrets::Keys::default()).unwrap().with_base(&self.base);
        let rt = tokio::runtime::Builder::new_current_thread().enable_all().build().unwrap();
        rt.block_on(backfill::run_articles(path, mode, &http, "en", "0000-0002-1825-0097", &|_| {}))
            .unwrap()
            .unwrap()
    }
}

fn page(items: &[String]) -> String {
    format!(r#"{{"results":[{}],"meta":{{"next_cursor":null}}}}"#, items.join(","))
}

fn work(id: &str, title: &str) -> String {
    format!(r#"{{"id":"https://openalex.org/{id}","title":"{title}","publication_year":2020,"publication_date":"2020-05-01"}}"#)
}

const TITLE: &str = "alpha beta gamma delta epsilon zeta eta theta iota kappa";

/// `n` citing works for any article; the only work anywhere is `W1` titled `title`.
fn openalex(title: &'static str, n: u32, authors_ok: bool) -> impl Fn(&str) -> (u16, String) + Send + Sync + 'static {
    move |p: &str| {
        if p.starts_with("/authors") {
            return if authors_ok { (200, r#"{"id":"https://openalex.org/A1"}"#.into()) } else { (500, "{}".into()) };
        }
        if p.contains("cites") {
            return (200, page(&(0..n).map(|i| work(&format!("W{}", 100 + i), &format!("citing {i}"))).collect::<Vec<_>>()));
        }
        (200, page(&[work("W1", title)]))
    }
}

// ------------------------------------------------------------------ 1: new Scholar ids

#[test]
fn a_new_scholar_id_keeps_history_and_announces_nothing() {
    let dir = tmp("rekey");
    let mut c = db::open(&db::db_path_in(&dir)).unwrap();
    snap(&mut c, "2026-01-01T00:00:00Z", vec![art("old", "One", 3, "11"), art("k2", "Two", 1, "")]);
    store(&mut c, "old", &recs(1, 3));
    db::set_override_doi(&c, "old", Some("10.1234/x"), Utc::now()).unwrap();
    let data = serde_json::json!({"total": 1, "items": [{"k": "old", "t": "x"}, {"k": "k2"}]});
    db::record_event(&c, Utc::now(), "citing", "", &data).unwrap();

    // merged in Scholar: the title was edited too, the cited-by ids still share one
    let id = snap(&mut c, "2026-01-02T00:00:00Z", vec![art("new", "One, revised", 4, "11,12"), art("k2", "Two", 1, "")]);
    let change = db::change_since_previous(&c, id).unwrap().unwrap();
    assert!(change.new_articles.is_empty(), "{change:?}");
    assert_eq!(change.increases, vec![("One, revised".to_string(), 1)]);
    assert_eq!(db::article_history(&c, "new").unwrap().len(), 2);
    assert_eq!(count(&c, "SELECT COUNT(*) FROM articles WHERE article_key='old'"), 0);
    assert_eq!(count(&c, "SELECT COUNT(*) FROM articles WHERE article_key='new' AND first_seen='2026-01-01T00:00:00Z'"), 1);
    assert_eq!(count(&c, "SELECT COUNT(*) FROM live_citations"), 3);
    assert_eq!(count(&c, "SELECT COUNT(*) FROM article_overrides WHERE article_key='new'"), 1);
    assert!(db::refresh_citing(&mut c, "new", "openalex", &recs(1, 3)).unwrap().is_empty(), "nothing re-announced");
    let event: String = c.query_row("SELECT data FROM app_events", [], |r| r.get(0)).unwrap();
    assert!(event.contains(r#""k":"new""#) && !event.contains("old") && event.contains(r#""k":"k2""#), "{event}");
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn an_ambiguous_new_id_is_left_alone() {
    let dir = tmp("ambiguous");
    let mut c = db::open(&db::db_path_in(&dir)).unwrap();
    snap(&mut c, "2026-01-01T00:00:00Z", vec![art("a", "Same", 1, ""), art("b", "Same", 2, "")]);
    snap(&mut c, "2026-01-02T00:00:00Z", vec![art("c", "Same", 3, "")]);
    assert_eq!(count(&c, "SELECT COUNT(*) FROM articles"), 3);
    let _ = std::fs::remove_dir_all(&dir);
}

/// A database as 2.2.0 left it after an id change: both keys in `articles`, each with rows.
fn split_database(dir: &Path) -> PathBuf {
    let path = db::db_path_in(dir);
    let mut c = db::open(&path).unwrap();
    snap(&mut c, "2026-01-01T00:00:00Z", vec![art("old", "One", 3, "11"), art("k2", "Two", 1, "")]);
    snap(&mut c, "2026-01-02T00:00:00Z", vec![art("old", "One", 3, "11"), art("k2", "Two", 1, "")]);
    store(&mut c, "old", &recs(1, 3));
    // written behind the app's back, as the old version did
    c.execute_batch(
        "INSERT INTO snapshots(id,fetched_at,profile_id,name,cit_all,cit_since,h_all,h_since,i10_all,i10_since,since_year)
           VALUES (9,'2026-01-03T00:00:00Z','P','Ada Example',5,5,1,1,0,0,2021);
         INSERT INTO articles(article_key,title,year,first_seen,last_seen,cites_ids)
           VALUES ('new','One',2020,'2026-01-03T00:00:00Z','2026-01-03T00:00:00Z','11');
         INSERT INTO article_citations VALUES (9,'new',4), (9,'k2',1);",
    )
    .unwrap();
    store(&mut c, "new", &recs(1, 4));
    c.execute("DELETE FROM app_state", []).unwrap();
    path
}

#[test]
fn a_split_database_is_repaired_once_with_a_backup() {
    let dir = tmp("repair");
    let path = split_database(&dir);
    let c = db::open(&path).unwrap();
    assert_eq!(count(&c, "SELECT COUNT(*) FROM articles"), 2);
    assert_eq!(count(&c, "SELECT COUNT(*) FROM backfill_citations"), 4);
    assert_eq!(db::article_history(&c, "new").unwrap().len(), 3);
    assert_eq!(count(&c, "SELECT COUNT(*) FROM articles WHERE article_key='new' AND first_seen='2026-01-01T00:00:00Z'"), 1);
    let copy = Connection::open(dir.join(upkeep::BACKUP_FILE)).unwrap();
    assert_eq!(count(&copy, "SELECT COUNT(*) FROM articles"), 3, "the copy was taken before");
    drop(c);
    let c = db::open(&path).unwrap();
    assert_eq!(count(&c, "SELECT total_changes()"), 0, "a second start writes nothing");
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn without_a_backup_nothing_is_repaired() {
    let dir = tmp("nobackup");
    let path = split_database(&dir);
    // the copy cannot be written: its temporary name is taken by a folder
    let blocker = dir.join(upkeep::BACKUP_FILE).with_extension("db.part");
    std::fs::create_dir_all(&blocker).unwrap();
    let c = db::open(&path).unwrap();
    assert_eq!(count(&c, "SELECT COUNT(*) FROM articles"), 3);
    drop(c);
    std::fs::remove_dir_all(&blocker).unwrap();
    let c = db::open(&path).unwrap();
    assert_eq!(count(&c, "SELECT COUNT(*) FROM articles"), 2, "tried again");
    let _ = std::fs::remove_dir_all(&dir);
}

// ------------------------------------------------------------------ 2: the view

#[test]
fn removed_articles_stop_counting_and_keep_their_rows() {
    let dir = tmp("removed");
    let mut c = db::open(&db::db_path_in(&dir)).unwrap();
    snap(&mut c, "2026-01-01T00:00:00Z", vec![art("a", "One", 3, "1"), art("b", "Another", 2, "2")]);
    store(&mut c, "a", &recs(1, 3));
    store(&mut c, "b", &recs(10, 2));
    snap(&mut c, "2026-01-02T00:00:00Z", vec![art("a", "One", 3, "1")]);
    assert_eq!(db::history_series(&c, "year").unwrap().total, 3);
    assert_eq!(db::citing_works(&c).unwrap().len(), 3);
    assert_eq!(citers::load_raws(&c).unwrap().len(), 3);
    assert_eq!(count(&c, "SELECT COUNT(*) FROM backfill_citations"), 5);
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn a_preprint_and_its_published_version_are_one_work() {
    let dir = tmp("dups");
    let mut c = db::open(&db::db_path_in(&dir)).unwrap();
    snap(&mut c, "2026-01-01T00:00:00Z", vec![art("a", "One", 3, ""), art("b", "Two", 1, "")]);
    let version = |id: &str, ty: &str, doi: &str, title: &str, year: &str| db::CitingRecord {
        citing_title: title.into(),
        citing_date: format!("{year}-03-01"),
        work_type: ty.into(),
        doi: doi.into(),
        ..rec(id)
    };
    let long = "An invented paper with a long enough title";
    store(&mut c, "a", &[
        version("W1", "preprint", "10.48550/arxiv.1", long, "2023"),
        version("W2", "article", "10.1000/x", long, "2025"),
        // two published works of the same title stay two, the preprint joins only one
        version("W3", "article", "", long, "2024"),
        version("W4", "article", "10.1000/same", "Short", "2024"),
        version("W5", "article", "10.1000/same", "Other", "2024"),
        version("W6", "preprint", "", "Too short", "2024"),
        version("W7", "article", "", "Too short", "2024"),
    ]);
    store(&mut c, "b", &[version("W1", "preprint", "10.48550/arxiv.1", long, "2023")]);
    let ids: HashSet<String> = db::citing_works(&c).unwrap().into_iter().filter(|r| r.article_key == "a").map(|r| r.citing_id).collect();
    assert_eq!(ids.len(), 5, "{ids:?}"); // W1/W2|W3, the other published one, W4, W6, W7
    assert!(!ids.contains("W1") && !ids.contains("W5"), "{ids:?}");
    // the article that only has the preprint record shows it as the published work
    let b: Vec<db::CitingRow> = db::citing_works(&c).unwrap().into_iter().filter(|r| r.article_key == "b").collect();
    assert_eq!(b.len(), 1);
    assert_eq!(b[0].citing_id, "W3");
    assert_eq!(b[0].date, "2024-03-01");
    assert_eq!(count(&c, "SELECT COUNT(*) FROM backfill_citations"), 8);
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn twenty_five_thousand_citing_works_load_quickly() {
    let dir = tmp("scale");
    let mut c = db::open(&db::db_path_in(&dir)).unwrap();
    snap(&mut c, "2026-01-01T00:00:00Z", vec![art("a", "One", 3, ""), art("b", "Two", 1, "")]);
    let mut many = recs(1000, 25_000);
    for (i, r) in many.iter_mut().enumerate() {
        r.authorships = r#"[{"n":"Bob Other","o":"","a":"A5","i":["I1"]},{"n":"Cem Third","o":"","a":"A6","i":["I1"]}]"#.into();
        r.institutions = r#"[{"i":"I1","n":"Some University","c":"TR"}]"#.into();
        if i % 20 == 0 {
            r.doi = format!("10.1000/{}", i / 40); // pairs that share a DOI
        }
    }
    let t = std::time::Instant::now();
    store(&mut c, "a", &many);
    println!("store + mark 25k: {:?}", t.elapsed());
    let t = std::time::Instant::now();
    store(&mut c, "b", &many[..2000]);
    println!("store 2k + mark over 27k rows: {:?}", t.elapsed());
    let t = std::time::Instant::now();
    let rows = db::citing_works(&c).unwrap().len();
    let works = t.elapsed();
    let t = std::time::Instant::now();
    let raws = citers::load_raws(&c).unwrap().len();
    let raw = t.elapsed();
    println!("citing_works {rows} rows {works:?}; load_raws {raws} rows {raw:?}");
    assert!(rows < 27_000);
    if !cfg!(debug_assertions) {
        assert!(works.as_secs_f64() < 0.5 && raw.as_secs_f64() < 0.5);
    }
    let _ = std::fs::remove_dir_all(&dir);
}

// ------------------------------------------------------------------ 3: stars of the older rules

#[test]
fn stars_the_new_rules_do_not_give_are_taken_back_once() {
    let dir = tmp("stars");
    let mut c = db::open(&db::db_path_in(&dir)).unwrap();
    snap(&mut c, "2026-01-01T00:00:00Z", vec![art("a", "One", 30, "")]);
    let add = |c: &Connection, key: &str, tier: i64| {
        c.execute(
            "INSERT OR IGNORE INTO milestones(profile_id,key,tier,seen) VALUES ('P',?1,?2,1)",
            rusqlite::params![key, tier],
        )
        .unwrap();
    };
    add(&c, "cited_articles", 5);
    add(&c, "languages", 3);
    add(&c, "citations", 100);
    let has = |c: &Connection, key: &str| count(c, &format!("SELECT COUNT(*) FROM milestones WHERE key='{key}'"));
    milestones::evaluate_quietly(&c, "P", "");
    assert_eq!(has(&c, "cited_articles"), 0, "one article has 25 citations, five are needed");
    assert_eq!(has(&c, "languages"), 1, "waits for the OpenAlex data");
    assert_eq!(has(&c, "citations"), 1, "no other milestone is taken back");
    let en: Vec<db::CitingRecord> = recs(1, 3).into_iter().map(|r| db::CitingRecord { language: "en".into(), ..r }).collect();
    store(&mut c, "a", &en);
    milestones::evaluate_quietly(&c, "P", "");
    assert_eq!(has(&c, "languages"), 0);
    add(&c, "cited_articles", 5);
    add(&c, "languages", 3);
    milestones::evaluate_quietly(&c, "P", "");
    assert_eq!((has(&c, "cited_articles"), has(&c, "languages")), (1, 1), "only once");
    let _ = std::fs::remove_dir_all(&dir);
}

// ------------------------------------------------------------------ 4: bad answers

#[test]
fn a_failed_author_lookup_never_replaces_a_match() {
    let dir = tmp("authors");
    let path = db::db_path_in(&dir);
    snap(&mut db::open(&path).unwrap(), "2026-01-01T00:00:00Z", vec![art("k1", TITLE, 5, "")]);
    // 0.80: good enough inside the author set, not for a title search
    let near = "alpha beta gamma delta epsilon zeta eta theta lambda mu";
    let stub = Stub::new(openalex(near, 5, true));
    assert_eq!(stub.run(&path, backfill::Mode::All).matched, 1);
    stub.set(openalex(near, 5, false));
    let s = stub.run(&path, backfill::Mode::All);
    assert_eq!((s.matched, s.unmatched, s.failed), (0, 0, 1));
    let c = db::open(&path).unwrap();
    assert_eq!(count(&c, "SELECT COUNT(*) FROM backfill_citations"), 5);
    assert_eq!(count(&c, "SELECT COUNT(*) FROM article_matches WHERE match_method='orcid'"), 1);
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn an_empty_or_gutted_list_is_believed_the_third_time() {
    let dir = tmp("shrink");
    let path = db::db_path_in(&dir);
    snap(&mut db::open(&path).unwrap(), "2026-01-01T00:00:00Z", vec![art("k1", TITLE, 5, "")]);
    let stub = Stub::new(openalex(TITLE, 50, true));
    stub.run(&path, backfill::Mode::All);
    let c = db::open(&path).unwrap();
    let rows = || count(&c, "SELECT COUNT(*) FROM backfill_citations");

    stub.set(openalex(TITLE, 0, true));
    let a = stub.run(&path, backfill::Mode::Refresh);
    assert_eq!((a.failed, rows()), (1, 50));
    let message: String = c.query_row("SELECT message FROM backfill_runs ORDER BY id DESC LIMIT 1", [], |r| r.get(0)).unwrap();
    assert!(message.contains("0 instead of 50"), "{message}");
    // a normal answer in between starts the count again, and nothing is "new"
    stub.set(openalex(TITLE, 50, true));
    assert_eq!(stub.run(&path, backfill::Mode::Refresh).new_total, 0);

    stub.set(openalex(TITLE, 20, true));
    for _ in 0..2 {
        assert_eq!((stub.run(&path, backfill::Mode::Refresh).failed, rows()), (1, 50));
    }
    assert_eq!((stub.run(&path, backfill::Mode::All).failed, rows()), (0, 20));

    // the same guard for a scan that finds nothing any more
    stub.set(|p: &str| {
        if p.starts_with("/authors") {
            (200, r#"{"id":"https://openalex.org/A1"}"#.into())
        } else {
            (200, page(&[]))
        }
    });
    assert_eq!((stub.run(&path, backfill::Mode::All).failed, rows()), (1, 20));
    // the user's own correction is taken at once
    assert_eq!(stub.run(&path, backfill::Mode::Article("k1".into())).unmatched, 1);
    assert_eq!(rows(), 0);
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn small_lists_may_shrink() {
    let dir = tmp("small");
    let mut c = db::open(&db::db_path_in(&dir)).unwrap();
    store(&mut c, "a", &recs(1, 9));
    assert_eq!(db::held_back(&c, "a", &recs(1, 2)).unwrap(), None);
    assert_eq!(db::held_back(&c, "a", &[]).unwrap(), Some(9));
    let _ = std::fs::remove_dir_all(&dir);
}

// ------------------------------------------------------------------ 5: an unfinished first scan

fn country(i: u32) -> db::CitingRecord {
    db::CitingRecord {
        countries: format!("{}{}", (b'A' + (i % 26) as u8) as char, (b'A' + (i / 26 % 26) as u8) as char),
        work_type: "review".into(),
        ..rec(&format!("W{}", 1000 + i))
    }
}

fn partial_scan(dir: &Path) -> Connection {
    let mut c = db::open(&db::db_path_in(dir)).unwrap();
    snap(&mut c, "2026-01-01T00:00:00Z", vec![art("k1", "One", 500, ""), art("k2", "Two", 400, "")]);
    let run = db::start_run(&c, Utc::now(), 2).unwrap();
    store(&mut c, "k1", &(0..4).map(country).collect::<Vec<_>>());
    db::finish_run(&c, run, Utc::now(), "paused_budget", (1, 4), "").unwrap();
    c
}

#[test]
fn the_rest_of_a_first_scan_stays_quiet() {
    let dir = tmp("partial");
    let mut c = partial_scan(&dir);
    let now = Utc::now();
    assert!(milestones::evaluate_and_record(&c, "P", "", now).unwrap().is_empty());
    store(&mut c, "k2", &(10..600).map(country).collect::<Vec<_>>());
    let run = db::start_run(&c, now, 1).unwrap();
    db::finish_run(&c, run, now, "ok", (1, 590), "").unwrap();
    assert!(milestones::evaluate_and_record(&c, "P", "", now).unwrap().is_empty(), "still part of the first scan");
    assert!(count(&c, "SELECT COUNT(*) FROM milestones WHERE key='countries' AND tier=50") == 1);
    assert_eq!(count(&c, "SELECT COUNT(*) FROM app_state WHERE key='milestones_init_v2:P:openalex'"), 1);
    assert_eq!(count(&c, "SELECT COUNT(*) FROM app_events WHERE kind='milestone_initial' AND uniq='P:openalex'"), 1);
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn an_unfinished_first_scan_is_quiet_for_two_weeks_only() {
    let dir = tmp("cap");
    let mut c = partial_scan(&dir);
    let now = Utc::now();
    milestones::evaluate_and_record(&c, "P", "", now).unwrap();
    assert_eq!(count(&c, "SELECT COUNT(*) FROM app_state WHERE key='milestones_init_v2:P:openalex'"), 0);
    milestones::evaluate_and_record(&c, "P", "", now + Duration::days(15)).unwrap();
    assert_eq!(count(&c, "SELECT COUNT(*) FROM app_state WHERE key='milestones_init_v2:P:openalex'"), 1);
    store(&mut c, "k1", &(0..60).map(country).collect::<Vec<_>>());
    assert!(!milestones::evaluate_and_record(&c, "P", "", now + Duration::days(16)).unwrap().is_empty());
    let _ = std::fs::remove_dir_all(&dir);
}

// ------------------------------------------------------------------ 6: one work, two entries

#[test]
fn one_openalex_work_goes_to_the_more_cited_entry() {
    for authors_ok in [true, false] {
        let dir = tmp(if authors_ok { "twice-set" } else { "twice-search" });
        let path = db::db_path_in(&dir);
        snap(&mut db::open(&path).unwrap(), "2026-01-01T00:00:00Z", vec![art("preprint", TITLE, 2, ""), art("journal", TITLE, 10, "")]);
        let stub = Stub::new(openalex(TITLE, 10, authors_ok));
        let s = stub.run(&path, backfill::Mode::All);
        assert_eq!((s.matched, s.unmatched), (1, 1));
        let c = db::open(&path).unwrap();
        assert_eq!(count(&c, "SELECT COUNT(*) FROM article_matches WHERE article_key='journal' AND openalex_id='W1'"), 1);
        assert_eq!(count(&c, "SELECT COUNT(*) FROM backfill_citations"), 10);
        let _ = std::fs::remove_dir_all(&dir);
    }
}

#[test]
fn a_full_scan_undoes_an_old_double_match() {
    let dir = tmp("double");
    let path = db::db_path_in(&dir);
    let mut c = db::open(&path).unwrap();
    snap(&mut c, "2026-01-01T00:00:00Z", vec![art("journal", TITLE, 10, ""), art("preprint", TITLE, 2, "")]);
    for k in ["journal", "preprint"] {
        db::store_backfill_article(&mut c, &matched(k, "W1"), Utc::now(), &recs(100, 10)).unwrap();
    }
    Stub::new(openalex(TITLE, 10, true)).run(&path, backfill::Mode::All);
    assert_eq!(count(&c, "SELECT COUNT(*) FROM backfill_citations"), 10);
    assert_eq!(count(&c, "SELECT COUNT(*) FROM article_matches WHERE openalex_id='W1'"), 1);
    let _ = std::fs::remove_dir_all(&dir);
}

// ------------------------------------------------------------------ 7: Excel history

#[test]
fn the_history_sheet_has_changes_and_ends_only() {
    let dir = tmp("history");
    let mut c = db::open(&db::db_path_in(&dir)).unwrap();
    for (day, n) in [(1, 1), (2, 1), (3, 1), (4, 2), (5, 2), (6, 2), (7, 2)] {
        snap(&mut c, &format!("2026-01-0{day}T00:00:00Z"), vec![art("a", "One", n, "")]);
    }
    let (rows, cut) = export::history_rows(&c, 100).unwrap();
    let days: Vec<&str> = rows.iter().map(|r| &r.at[8..10]).collect();
    assert_eq!((days, cut), (vec!["01", "04", "07"], 0));
    let (rows, cut) = export::history_rows(&c, 3).unwrap();
    assert_eq!((rows.len(), cut), (3, 0));
    // over the limit: the newest stay and one row is left for the note
    let (rows, cut) = export::history_rows(&c, 2).unwrap();
    assert_eq!((rows.len(), cut, &rows[0].at[8..10]), (1, 2, "07"));
    export::write_xlsx(&c, &dir.join("x.xlsx"), "tr", "").unwrap();
    let _ = std::fs::remove_dir_all(&dir);
}

// ------------------------------------------------------------------ 8 to 10

#[test]
fn words_in_a_title_do_not_block_a_profile_page() {
    let url = "https://scholar.google.com/citations?user=x";
    let body = r#"<div id="gsc_prf_in">Ada</div><a class="gsc_a_at">Detecting unusual traffic with gs_captcha</a>"#;
    assert!(scholar::classify_response(200, url, body).is_ok());
    assert!(scholar::classify_response(200, url, "<p>unusual traffic from your network</p>").is_err());
    assert!(scholar::classify_response(429, url, body).is_err());
}

#[test]
fn a_citing_work_without_a_doi_opens_in_openalex() {
    let dir = tmp("links");
    let mut c = db::open(&db::db_path_in(&dir)).unwrap();
    snap(&mut c, "2026-01-01T00:00:00Z", vec![art("a", "One", 1, "")]);
    let r = db::CitingRecord { url: "https://publisher.example/paper".into(), cited_by: Some(3), ..rec("W7") };
    store(&mut c, "a", &[r]);
    let want = "https://openalex.org/W7";
    let top = citers::build_influential(&c, "", 2026, citers::Filter::default()).unwrap();
    assert_eq!(top.items[0].url, want);
    assert_eq!(crate::insights::build_recent(&c, 5).unwrap()[0].url, want);
    let d = milestones::detail(&c, "P", "", "independent_first", Utc::now()).unwrap();
    assert_eq!(d.items[0].work.as_ref().unwrap().url, want);
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn a_cycle_logged_in_the_future_does_not_stop_the_scheduler() {
    let now = Utc::now();
    let delay = Duration::seconds(30);
    let n = scheduler::compute_next_run(Some(now + Duration::days(365)), 3, now, delay);
    assert_eq!(n, now + Duration::minutes(15));
    let dir = tmp("clock");
    let c = db::open(&db::db_path_in(&dir)).unwrap();
    let past = db::ts(now - Duration::hours(1));
    for when in [db::ts(now + Duration::days(365)), past.clone()] {
        db::log_attempt(&c, &when, &when, 1, "ok", "").unwrap();
    }
    assert_eq!(db::last_cycle_start(&c).unwrap().map(db::ts), Some(past), "the latest usable one");
    let _ = std::fs::remove_dir_all(&dir);
}

// ------------------------------------------------------------------ citation file

use crate::citation_file::{self as cf, Filter};

const ME: &str = "0000-0002-1825-0097";

fn file(c: &Connection) -> cf::CitationFile {
    cf::build(c, ME, &Filter::default()).unwrap()
}

fn row<'a>(f: &'a cf::CitationFile, article: &str, id: &str) -> &'a cf::Row {
    f.rows.iter().find(|r| r.article.key == article && r.work.id == id).unwrap_or_else(|| panic!("no row {article} {id}"))
}

fn mark(c: &mut Connection, article: &str, id: &str, patch: serde_json::Value) {
    assert!(cf::set_mark(c, article, id, &patch).unwrap(), "{article} {id} {patch}");
}

fn mine(mut r: db::CitingRecord) -> db::CitingRecord {
    r.authors = "Ada Example".into();
    r
}

/// Two own articles; `k1` has more citations, so it is listed first.
fn two_articles(name: &str) -> (PathBuf, Connection) {
    let dir = tmp(name);
    let mut c = db::open(&db::db_path_in(&dir)).unwrap();
    snap(&mut c, "2026-01-01T00:00:00Z", vec![art("k1", "First invented article", 9, ""), art("k2", "Second invented article", 4, "")]);
    (dir, c)
}

#[test]
fn the_citing_work_carries_where_it_was_printed() {
    assert!(backfill::OA_CITING_SELECT.split(',').any(|f| f == "biblio"));
    let json = r#"{"results":[{"id":"https://openalex.org/W1","publication_year":2025,
        "biblio":{"volume":"12","issue":"3","first_page":"101","last_page":"118"}},
        {"id":"https://openalex.org/W2","publication_year":2025,"biblio":{"volume":null,"issue":null}},
        {"id":"https://openalex.org/W3","publication_year":2025,"biblio":null}],"meta":{}}"#;
    let (r, _) = backfill::parse_oa_citing(json).unwrap();
    assert_eq!((r[0].volume.as_str(), r[0].issue.as_str(), r[0].first_page.as_str(), r[0].last_page.as_str()), ("12", "3", "101", "118"));
    assert!(r[1].volume.is_empty() && r[2].first_page.is_empty());
    let (dir, mut c) = two_articles("biblio");
    store(&mut c, "k1", &r[..1]);
    let f = file(&c);
    assert_eq!(row(&f, "k1", "W1").work.last_page, "118");
    assert!(!row(&f, "k1", "W1").warnings.contains(&"no_volume_issue"));
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn adding_the_biblio_columns_reads_matched_rows_again_quietly() {
    let (dir, mut c) = two_articles("reread");
    store(&mut c, "k1", &recs(1, 3));
    milestones::evaluate_and_record(&c, "P", ME, Utc::now()).unwrap();
    let stars = count(&c, "SELECT COUNT(*) FROM milestones");
    c.execute_batch(
        "INSERT INTO backfill_citations(article_key, source, citing_id, citing_date, date_precision, enriched)
           VALUES ('gone','openalex','W99','2020-01-01','day',1);
         DROP VIEW live_citations;",
    )
    .unwrap();
    for col in ["volume", "issue", "first_page", "last_page"] {
        c.execute(&format!("ALTER TABLE backfill_citations DROP COLUMN {col}"), []).unwrap();
    }
    db::migrate(&c).unwrap();
    assert_eq!(count(&c, "SELECT COUNT(*) FROM backfill_citations WHERE enriched=0"), 3, "matched rows only");
    let f = file(&c);
    assert_eq!(f.pending_reread, 3);
    assert_eq!(row(&f, "k1", "W1").work.title, "An invented study number W1", "everything else stays visible");
    assert!(row(&f, "k1", "W1").warnings.contains(&"not_reread"));
    assert!(milestones::evaluate_and_record(&c, "P", ME, Utc::now()).unwrap().is_empty());
    assert_eq!(count(&c, "SELECT COUNT(*) FROM milestones"), stars);
    let fresh = db::refresh_citing(&mut c, "k1", "openalex", &recs(1, 3)).unwrap();
    assert!(fresh.is_empty(), "the second read announces nothing");
    assert_eq!(file(&c).pending_reread, 0);
    db::migrate(&c).unwrap();
    assert_eq!(count(&c, "SELECT COUNT(*) FROM backfill_citations WHERE enriched=0"), 0, "once only");
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn marks_and_hand_added_rows_survive_everything_but_clear_all() {
    let (dir, mut c) = two_articles("survive");
    store(&mut c, "k1", &recs(1, 12));
    assert!(db::add_manual_citing(&mut c, "k1", &rec("W500")).unwrap());
    assert!(!db::add_manual_citing(&mut c, "k1", &rec("W500")).unwrap(), "already listed");
    mark(&mut c, "k1", "W500", serde_json::json!({"evidence": true, "note": "  printed copy "}));
    mark(&mut c, "k1", "W1", serde_json::json!({"include": 0}));
    assert!(cf::set_venue_index(&mut c, "S7", "Invented Letters", "sci").unwrap());
    // a hand-added row is not part of OpenAlex's answer for the shrink guard
    assert_eq!(db::held_back(&c, "k1", &[]).unwrap(), Some(12));
    db::delete_state(&c, &db::shrink_key("k1")).unwrap();

    db::refresh_citing(&mut c, "k1", "openalex", &recs(1, 12)).unwrap();
    store(&mut c, "k1", &recs(1, 12));
    let f = file(&c);
    let manual = row(&f, "k1", "W500");
    assert!(manual.work.manual && manual.evidence && manual.note == "printed copy");
    assert_eq!(row(&f, "k1", "W1").reason, Some("forced_out"));
    assert_eq!(db::history_series(&c, "year").unwrap().total, 13, "it counts like any other citation");

    db::clear_backfill(&mut c).unwrap();
    assert_eq!(count(&c, "SELECT COUNT(*) FROM backfill_citations"), 1);
    assert_eq!(count(&c, "SELECT COUNT(*) FROM citation_marks"), 2);
    assert_eq!(count(&c, "SELECT COUNT(*) FROM venue_index"), 1);

    // the article gets a new key; the new key already has rows of its own
    store(&mut c, "k9", &recs(1, 2));
    let tx = c.transaction().unwrap();
    upkeep::move_article(&tx, "k1", "k9").unwrap();
    tx.commit().unwrap();
    assert_eq!(count(&c, "SELECT COUNT(*) FROM backfill_citations WHERE article_key='k9'"), 3);
    assert_eq!(count(&c, "SELECT COUNT(*) FROM citation_marks WHERE article_key='k9'"), 2);
    assert_eq!(count(&c, "SELECT COUNT(*) FROM citation_marks WHERE article_key='k1'"), 0);

    db::clear_all(&mut c).unwrap();
    for t in ["backfill_citations", "citation_marks", "venue_index"] {
        assert_eq!(count(&c, &format!("SELECT COUNT(*) FROM {t}")), 0, "{t}");
    }
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn openalex_takes_over_a_hand_added_row_and_the_marks_stay() {
    let (dir, mut c) = two_articles("takeover");
    store(&mut c, "k1", &recs(1, 2));
    let mut a = rec("W500");
    a.doi = "10.5555/a".into();
    let mut b = rec("W600");
    b.doi = "10.5555/b".into();
    assert!(db::add_manual_citing(&mut c, "k1", &a).unwrap());
    assert!(db::add_manual_citing(&mut c, "k1", &b).unwrap());
    mark(&mut c, "k1", "W500", serde_json::json!({"note": "same id"}));
    mark(&mut c, "k1", "W600", serde_json::json!({"note": "other id"}));
    // OpenAlex now lists the first under the same id and the second under another one
    let mut other = rec("W601");
    other.doi = "10.5555/B".into();
    other.citing_title = "Another invented title entirely".into();
    let mut answer = recs(1, 2);
    answer.extend([a.clone(), other]);
    let fresh = db::refresh_citing(&mut c, "k1", "openalex", &answer).unwrap();
    assert!(fresh.is_empty(), "the user had these already: {fresh:?}");
    let f = file(&c);
    assert_eq!(f.rows.len(), 4);
    assert!(!row(&f, "k1", "W500").work.manual);
    assert_eq!(row(&f, "k1", "W500").note, "same id");
    assert_eq!(row(&f, "k1", "W601").note, "other id");
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn marks_follow_the_canonical_record_of_a_work() {
    let (dir, mut c) = two_articles("canonical");
    let mut preprint = rec("W700");
    preprint.work_type = "preprint".into();
    preprint.doi = "10.5555/same".into();
    store(&mut c, "k1", std::slice::from_ref(&preprint));
    mark(&mut c, "k1", "W700", serde_json::json!({"note": "kept", "include": true}));
    let mut published = rec("W800");
    published.doi = "10.5555/same".into();
    store(&mut c, "k2", std::slice::from_ref(&published));
    let f = file(&c);
    let r = row(&f, "k1", "W800");
    assert_eq!((r.note.as_str(), r.include), ("kept", Some(1)));
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn the_self_citation_correction_applies_everywhere_and_takes_no_star() {
    let (dir, mut c) = two_articles("selfmark");
    let lang = |i: u32, l: &str| {
        let mut r = rec(&format!("W{i}"));
        r.language = l.into();
        r
    };
    let both = vec![lang(1, "en"), lang(2, "de"), lang(3, "fr")];
    store(&mut c, "k1", &both);
    store(&mut c, "k2", &[both[0].clone(), mine(rec("W4"))]);
    let flags = |c: &Connection, id: &str| citers::flags(c, ME, 2026).unwrap()[id].0;
    assert!(!flags(&c, "W1") && flags(&c, "W4"));
    milestones::evaluate_and_record(&c, "P", ME, Utc::now()).unwrap();
    let stars = count(&c, "SELECT COUNT(*) FROM milestones");

    mark(&mut c, "k1", "W1", serde_json::json!({"self_override": 1}));
    mark(&mut c, "k2", "W4", serde_json::json!({"self_override": false}));
    mark(&mut c, "k1", "W2", serde_json::json!({"self_override": 1}));
    mark(&mut c, "k1", "W3", serde_json::json!({"self_override": 1}));
    assert!(flags(&c, "W1") && !flags(&c, "W4"));
    let f = file(&c);
    for a in ["k1", "k2"] {
        let r = row(&f, a, "W1");
        assert_eq!((r.reason, r.self_by, r.self_override), (Some("self"), Some("user"), Some(1)), "{a}");
    }
    assert_eq!(row(&f, "k2", "W4").reason, None);
    assert!(!row(&f, "k2", "W4").is_self);
    db::migrate(&c).unwrap();
    c.execute("DELETE FROM app_state WHERE key LIKE 'milestones_recheck%'", []).unwrap();
    milestones::evaluate_and_record(&c, "P", ME, Utc::now()).unwrap();
    assert!(count(&c, "SELECT COUNT(*) FROM milestones") >= stars);
    mark(&mut c, "k1", "W1", serde_json::json!({"self_override": null}));
    assert!(!flags(&c, "W1"));
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn numbering_order_reasons_and_year() {
    let (dir, mut c) = two_articles("order");
    let dated = |id: &str, date: &str, ty: &str, title: &str| {
        let mut r = rec(id);
        r.citing_date = date.into();
        r.work_type = ty.into();
        r.citing_title = title.into();
        r
    };
    let mut undated = dated("W5", "", "article", "no date at all");
    undated.date_precision = "year".into();
    store(&mut c, "k2", &[dated("W1", "2026-02-01", "article", "b title"), dated("W6", "2025-12-30", "review", "early online")]);
    store(
        &mut c,
        "k1",
        &[
            dated("W1", "2026-02-01", "article", "b title"),
            dated("W2", "2026-02-01", "preprint", "a preprint"),
            dated("W3", "2026-01-01", "article", "z title"),
            mine(dated("W4", "2026-03-01", "article", "own work")),
        ],
    );
    assert!(db::add_manual_citing(&mut c, "k1", &undated).unwrap());
    let f = file(&c);
    let order: Vec<(&str, &str, Option<usize>)> = f.rows.iter().map(|r| (r.article.key.as_str(), r.work.id.as_str(), r.n)).collect();
    assert_eq!(
        order,
        [("k1", "W3", Some(1)), ("k1", "W2", None), ("k1", "W1", Some(2)), ("k1", "W4", None), ("k1", "W5", Some(3)),
         ("k2", "W6", Some(4)), ("k2", "W1", Some(5))]
    );
    assert_eq!(row(&f, "k1", "W2").reason, Some("type"));
    assert_eq!(row(&f, "k1", "W4").reason, Some("self"));
    assert_eq!((f.per_article[0].included, f.per_article[0].out), (3, 2));
    assert_eq!((f.summary.included, f.summary.out_self, f.summary.out_type), (5, 1, 1));
    assert_eq!(f.years_available, [2026, 2025]);
    assert!(row(&f, "k1", "W5").warnings.contains(&"no_year"));

    // forced in beats every reason; forced out comes first
    mark(&mut c, "k1", "W4", serde_json::json!({"include": 1}));
    mark(&mut c, "k1", "W2", serde_json::json!({"include": 1}));
    mark(&mut c, "k1", "W3", serde_json::json!({"include": 0}));
    mark(&mut c, "k2", "W6", serde_json::json!({"year_override": 2026}));
    let year = Filter { year_from: Some(2026), year_to: Some(2026), ..Default::default() };
    let f = cf::build(&c, ME, &year).unwrap();
    assert!(f.rows.iter().all(|r| r.work.id != "W5"), "no year: only under all");
    assert_eq!(row(&f, "k2", "W6").year(), Some(2026));
    assert_eq!(row(&f, "k2", "W6").work.year, Some(2025));
    assert_eq!(row(&f, "k1", "W4").reason, None);
    assert_eq!(row(&f, "k1", "W2").reason, None);
    assert_eq!(row(&f, "k1", "W3").reason, Some("forced_out"));
    assert_eq!(f.summary.out_forced, 1);
    assert!(cf::build(&c, ME, &Filter { year_to: Some(2025), ..Default::default() }).unwrap().rows.is_empty());
    let only = Filter { articles: vec!["k2".into()], ..Default::default() };
    let f = cf::build(&c, ME, &only).unwrap();
    assert_eq!(f.rows.len(), 2);
    assert_eq!(f.articles.len(), 2, "the select lists every article");

    // a changed year also changes the place in the list
    mark(&mut c, "k2", "W6", serde_json::json!({"year_override": 2027}));
    let f = cf::build(&c, ME, &only).unwrap();
    let order: Vec<&str> = f.rows.iter().map(|r| r.work.id.as_str()).collect();
    assert_eq!(order, ["W1", "W6"]);
    mark(&mut c, "k2", "W6", serde_json::json!({"year_override": 2026}));

    // the type choice is remembered
    let chosen = Filter { types: Some(vec!["review".into()]), ..Default::default() };
    cf::remember_types(&c, &chosen).unwrap();
    let f = file(&c);
    assert_eq!(f.filter.types.as_deref(), Some(&["review".to_string()][..]));
    assert_eq!(row(&f, "k2", "W1").reason, Some("type"));
    assert_eq!(cf::type_key("proceedings-article"), "conference-paper");
    assert_eq!(cf::type_key("peer-review"), "other");
    assert_eq!(cf::type_key(""), "unknown");

    assert!(!cf::set_mark(&mut c, "k1", "W999", &serde_json::json!({"evidence": true})).unwrap());
    assert!(!cf::set_mark(&mut c, "k1", "W1", &serde_json::json!({"include": 7})).unwrap());
    assert!(!cf::set_mark(&mut c, "k1", "W1", &serde_json::json!({"colour": "red"})).unwrap());
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn one_journal_has_one_index_with_and_without_its_id() {
    let (dir, mut c) = two_articles("venue");
    let at_venue = |id: &str, venue: &str, source: &str| {
        let mut r = rec(id);
        r.venue = venue.into();
        r.source_id = source.into();
        r
    };
    store(&mut c, "k1", &[at_venue("W1", "Invented Letters", "")]);
    assert_eq!(row(&file(&c), "k1", "W1").work.venue_id, "invented letters");
    assert!(cf::set_venue_index(&mut c, "invented letters", "Invented Letters", "sci").unwrap());
    // a later refresh brings the id; another row still lacks it
    store(&mut c, "k1", &[at_venue("W1", "Invented Letters", "S7")]);
    store(&mut c, "k2", &[at_venue("W2", "INVENTED LETTERS", "")]);
    let f = file(&c);
    for (a, id) in [("k1", "W1"), ("k2", "W2")] {
        assert_eq!((row(&f, a, id).work.venue_id.as_str(), row(&f, a, id).idx.as_str()), ("S7", "sci"), "{id}");
    }
    assert!(cf::set_venue_index(&mut c, "S7", "Invented Letters", "esci").unwrap());
    assert_eq!(count(&c, "SELECT COUNT(*) FROM venue_index"), 1);
    assert_eq!(file(&c).per_index.get("esci"), Some(&2));
    // the id disappears again
    store(&mut c, "k1", &[at_venue("W1", "Invented Letters", "")]);
    store(&mut c, "k2", &[at_venue("W2", "Invented Letters", "")]);
    assert_eq!(row(&file(&c), "k1", "W1").idx, "esci");
    assert!(cf::set_venue_index(&mut c, "invented letters", "Invented Letters", "").unwrap());
    assert_eq!(count(&c, "SELECT COUNT(*) FROM venue_index"), 0);
    assert_eq!(file(&c).summary.venues_without_index, 1);
    assert!(!cf::set_venue_index(&mut c, "S7", "x", "q1").unwrap());
    assert!(!cf::set_venue_index(&mut c, "", "x", "sci").unwrap());
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn a_citation_is_added_by_doi_and_announces_nothing() {
    let (dir, mut c) = two_articles("bydoi");
    let path = db::db_path_in(&dir);
    store(&mut c, "k1", &recs(1, 2));
    c.execute("UPDATE article_matches SET doi='10.5555/own', external_id='W4242' WHERE article_key='k1'", []).unwrap();
    let stub = Stub::new(|p: &str| {
        let found = |id: &str, doi: &str| {
            (200, format!(r#"{{"id":"https://openalex.org/{id}","doi":"https://doi.org/{doi}","title":"Found by hand","publication_year":2025,"type":"article","biblio":{{"volume":"4"}}}}"#))
        };
        match p {
            p if p.contains("10.5555/new") => found("W900", "10.5555/new"),
            p if p.contains("10.5555/alias") => found("W1", "10.5555/alias"),
            p if p.contains("10.5555/self") => found("W4242", "10.5555/self"),
            p if p.contains("10.5555/mine") => found("W77", "10.5555/mine"),
            p if p.contains("10.5555/broken") => (500, "{}".into()),
            _ => (404, "{}".into()),
        }
    });
    let http = backfill::Http::new(secrets::Keys::default()).unwrap().with_base(&stub.base);
    let rt = tokio::runtime::Builder::new_current_thread().enable_all().build().unwrap();
    let add = |article: &str, doi: &str| rt.block_on(cf::add_by_doi(&path, &http, article, doi, "en"));
    let key = |r: Result<cf::Added, cf::CfError>| r.unwrap_err().key;

    assert_eq!(key(add("k1", "not a doi")), "cf.err_bad_doi");
    assert_eq!(key(add("zz", "10.5555/new")), "cf.err_no_article");
    assert_eq!(key(add("k1", "10.5555/own")), "cf.err_own_article");
    assert_eq!(key(add("k1", "10.5555/self")), "cf.err_own_article", "the matched work under another DOI");
    assert_eq!(key(add("k1", "10.5555/nothing")), "cf.err_not_found");
    assert_eq!(key(add("k1", "10.5555/broken")), "cf.err_network");
    assert_eq!(key(add("k1", "10.5555/alias")), "cf.err_already_listed");
    let added = add("k1", "https://doi.org/10.5555/NEW").unwrap();
    assert_eq!((added.citing_id.as_str(), added.title.as_str()), ("W900", "Found by hand"));
    assert_eq!(key(add("k1", "10.5555/new")), "cf.err_already_listed");
    let f = file(&c);
    assert!(row(&f, "k1", "W900").work.manual);
    assert_eq!(row(&f, "k1", "W900").work.volume, "4");
    assert!(db::refresh_citing(&mut c, "k1", "openalex", &recs(1, 2)).unwrap().is_empty());
    assert_eq!(count(&c, "SELECT COUNT(*) FROM app_events WHERE kind LIKE '%citing%'"), 0);

    backfill::save_pause(&c, &backfill::make_pause(Utc::now(), "refresh", false)).unwrap();
    assert_eq!(key(add("k2", "10.5555/mine")), "cf.err_budget");

    assert!(db::remove_manual_citing(&mut c, "k1", "W900").unwrap());
    assert!(!db::remove_manual_citing(&mut c, "k1", "W1").unwrap(), "not added by hand");
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn the_workbook_and_the_print_payload_are_written() {
    let (dir, mut c) = two_articles("xlsx");
    let mut odd = rec("W1");
    odd.citing_title = "=HYPERLINK(\"x\")".into();
    odd.authors = "@Someone Else".into();
    odd.doi = "10.5555/a#b".into();
    odd.first_page = "5".into();
    odd.last_page = "9".into();
    store(&mut c, "k1", &[odd, mine(rec("W2"))]);
    store(&mut c, "k2", &recs(3, 2));
    mark(&mut c, "k1", "W1", serde_json::json!({"note": "+1", "evidence": true}));
    for lang in ["tr", "en"] {
        let path = dir.join(format!("cf-{lang}.xlsx"));
        cf::write_xlsx(&file(&c), &path, lang).unwrap();
        assert!(std::fs::metadata(&path).unwrap().len() > 3000);
        if let Ok(keep) = std::env::var("SCT_KEEP_XLSX") {
            std::fs::copy(&path, Path::new(&keep).join(format!("cf-{lang}.xlsx"))).unwrap();
        }
    }
    let p = cf::payload(&c, ME, "tr", "2026-12-25 10:00", file(&c)).unwrap();
    let v = serde_json::to_value(&p).unwrap();
    assert_eq!((v["kind"].as_str(), v["profile_name"].as_str()), (Some("citation_file"), Some("Ada Example")));
    assert_eq!(v["file"]["rows"][0]["work"]["type"], "article");
    assert_eq!(v["file"]["summary"]["in"], 3);
    assert_eq!(v["file"]["per_article"][0]["in"], 1);
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn a_record_that_is_only_in_a_repository_is_a_type_of_its_own() {
    let (dir, mut c) = two_articles("repo");
    let in_repository = |id: &str, work_type: &str| {
        let mut r = rec(id);
        r.work_type = work_type.into();
        r.source_type = "repository".into();
        r
    };
    store(&mut c, "k1", &[rec("W1"), in_repository("W2", "article"), in_repository("W3", "preprint")]);
    let f = file(&c);
    let state = |id: &str| (row(&f, "k1", id).work.work_type.clone(), row(&f, "k1", id).reason);
    assert_eq!(state("W1").1, None);
    assert_eq!(state("W2"), ("repository".to_string(), Some("type")));
    assert_eq!(state("W3"), ("preprint".to_string(), Some("type")));
    // the user's own addition is listed whatever its type is
    c.execute("UPDATE backfill_citations SET source='manual' WHERE citing_id='W2'", []).unwrap();
    assert_eq!(row(&file(&c), "k1", "W2").reason, None);
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn a_transaction_that_reads_first_can_still_write_when_another_connection_wants_to() {
    let dir = std::env::temp_dir().join(format!("sct-reg-lock-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    let path = dir.join("lock.db");
    let (a, b) = (db::open(&path).unwrap(), db::open(&path).unwrap());
    b.busy_timeout(std::time::Duration::ZERO).unwrap();
    let tx = a.unchecked_transaction().unwrap();
    assert_eq!(db::get_state(&tx, "x").unwrap(), None);
    assert!(db::set_state(&b, "x", "b").is_err(), "the other one waits until this one is done");
    db::set_state(&tx, "x", "a").unwrap();
    tx.commit().unwrap();
    db::set_state(&b, "x", "b").unwrap();
    drop((a, b));
    let _ = std::fs::remove_dir_all(&dir);
}

/// Scale check, run on demand: `cargo test --release citation_file_at_scale -- --ignored --nocapture`.
#[test]
#[ignore]
fn citation_file_at_scale() {
    let (dir, mut c) = two_articles("cfscale");
    let many: Vec<db::CitingRecord> = (1..=25_000u32)
        .map(|i| {
            let mut r = rec(&format!("W{i}"));
            r.venue = format!("Invented Journal {}", i % 900);
            r.source_id = format!("S{}", i % 900 + 1);
            r.authorships = r#"[{"n":"Bob Other","o":"","i":[]},{"n":"Cy Sample","o":"","i":[]}]"#.into();
            r.volume = "3".into();
            r
        })
        .collect();
    store(&mut c, "k1", &many);
    for _ in 0..2 {
        let start = std::time::Instant::now();
        let f = file(&c);
        let built = start.elapsed();
        let json = serde_json::to_string(&f).unwrap();
        println!("get_citation_file: {} rows, build {:?}, with JSON {:?} ({} KB)", f.rows.len(), built, start.elapsed(), json.len() / 1024);
    }
    let start = std::time::Instant::now();
    cf::write_xlsx(&file(&c), &dir.join("big.xlsx"), "tr").unwrap();
    println!("build + xlsx: {:?}", start.elapsed());
    let _ = std::fs::remove_dir_all(&dir);
}
