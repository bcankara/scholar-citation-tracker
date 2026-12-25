//! Data upkeep: the `live_citations` view every reader uses, the duplicate marking of citing
//! works, and the handling of articles that Google Scholar gave a new id.

use std::collections::{BTreeMap, HashMap, HashSet};
use std::path::Path;

use anyhow::{Context, Result};
use rusqlite::{params, Connection, OptionalExtension, Transaction};

use crate::backfill::normalize_title;
use crate::{citers, db};

/// Set once the duplicate records of databases written before 2.3.0 were marked.
const STATE_DUPS_MARKED: &str = "duplicates_marked_v230";
/// Set once articles split by a new Scholar id (before 2.3.0) were joined again.
const STATE_REKEY_REPAIRED: &str = "rekey_repaired_v230";
/// The copy of the database written before that repair.
pub const BACKUP_FILE: &str = "scholar_takip.before-2.3.0.db";
/// Titles shorter than this (normalized) are too common to identify a work.
const DUP_TITLE_MIN: usize = 20;

// ------------------------------------------------------------------ the view

/// Columns of `backfill_citations` that describe the citing work itself. A duplicate record
/// shows the values of its canonical record.
const WORK_COLS: [&str; 28] = [
    "citing_title", "citing_date", "date_precision", "venue", "doi", "url", "authors", "countries",
    "issn_list", "institutions", "authorships", "author_orcids", "topic", "topic_field",
    "topic_domain", "topic_subfield", "work_type", "language", "oa_status", "publisher",
    "source_type", "cited_by", "enriched", "source_id", "volume", "issue", "first_page", "last_page",
];

/// `live_citations`: the citing rows of articles that are in the latest snapshot (all rows while
/// there is no snapshot), one row per article and citing work. A duplicate record of a work
/// appears under the id of the canonical one, and not at all when the article already has it.
fn view_sql() -> String {
    let cols: Vec<String> = WORK_COLS
        .iter()
        .map(|c| format!("CASE WHEN k.citing_id IS NULL THEN b.{c} ELSE k.{c} END AS {c}"))
        .collect();
    format!(
        "CREATE VIEW live_citations AS
SELECT b.article_key AS article_key, b.source AS source,
       CASE WHEN b.dup_of='' THEN b.citing_id ELSE b.dup_of END AS citing_id,
       {}
FROM backfill_citations b
LEFT JOIN backfill_citations k ON k.rowid = CASE WHEN b.dup_of<>'' THEN
     (SELECT x.rowid FROM backfill_citations x WHERE x.citing_id=b.dup_of ORDER BY x.enriched DESC, x.rowid LIMIT 1) END
WHERE (NOT EXISTS(SELECT 1 FROM snapshots)
       OR b.article_key IN (SELECT article_key FROM article_citations WHERE snapshot_id=
                            (SELECT id FROM snapshots ORDER BY fetched_at DESC, id DESC LIMIT 1)))
  AND (b.dup_of='' OR (
       NOT EXISTS(SELECT 1 FROM backfill_citations c WHERE c.article_key=b.article_key AND c.citing_id=b.dup_of)
       AND NOT EXISTS(SELECT 1 FROM backfill_citations d WHERE d.article_key=b.article_key
                      AND d.dup_of<>'' AND d.dup_of=b.dup_of AND d.citing_id<b.citing_id)))",
        cols.join(",\n       ")
    )
}

fn ensure_view(conn: &Connection) -> Result<()> {
    conn.execute_batch(
        "CREATE INDEX IF NOT EXISTS idx_backfill_citing ON backfill_citations(citing_id);
         CREATE INDEX IF NOT EXISTS idx_backfill_dup ON backfill_citations(article_key, dup_of, citing_id) WHERE dup_of<>'';",
    )?;
    let want = view_sql();
    let have: Option<String> = conn
        .query_row("SELECT sql FROM sqlite_master WHERE type='view' AND name='live_citations'", [], |r| r.get(0))
        .optional()?;
    if have.as_deref() != Some(want.as_str()) {
        conn.execute_batch(&format!("BEGIN IMMEDIATE; DROP VIEW IF EXISTS live_citations; {want}; COMMIT;"))?;
    }
    Ok(())
}

/// The 2.3.0 part of the migration (runs on every open, does its one-time work once).
pub fn migrate(conn: &Connection) -> Result<()> {
    let tables: i64 = conn.query_row(
        "SELECT COUNT(*) FROM sqlite_master WHERE type='table' AND name IN
           ('snapshots','articles','article_citations','article_matches','article_overrides',
            'backfill_citations','app_state','app_events')",
        [],
        |r| r.get(0),
    )?;
    if tables < 8 {
        return Ok(());
    }
    ensure_view(conn)?;
    // an empty database has nothing to repair or to mark
    let has = |t: &str| -> Result<bool> { Ok(conn.query_row(&format!("SELECT EXISTS(SELECT 1 FROM {t})"), [], |r| r.get(0))?) };
    if has("snapshots")? && db::get_state(conn, STATE_REKEY_REPAIRED)?.is_none() {
        // a failed backup or repair changes nothing and is tried again at the next start
        if let Err(e) = repair_split(conn) {
            eprintln!("split articles not repaired: {e:#}");
        }
    }
    if has("backfill_citations")? && db::get_state(conn, STATE_DUPS_MARKED)?.is_none() {
        let tx = conn.unchecked_transaction()?;
        mark_duplicates(&tx)?;
        db::set_state(&tx, STATE_DUPS_MARKED, &db::ts(chrono::Utc::now()))?;
        tx.commit()?;
    }
    Ok(())
}

// ------------------------------------------------------------------ duplicates

struct Citing {
    id: String,
    doi: String,
    title: String,
    author: String,
    year: Option<i32>,
    preprint: bool,
    enriched: bool,
    /// The marks its rows carry now (they can differ right after a write).
    marks: HashSet<String>,
}

fn find(parent: &mut [usize], mut i: usize) -> usize {
    while parent[i] != i {
        parent[i] = parent[parent[i]];
        i = parent[i];
    }
    i
}

fn union(parent: &mut [usize], a: usize, b: usize) {
    let (ra, rb) = (find(parent, a), find(parent, b));
    if ra != rb {
        parent[ra.max(rb)] = ra.min(rb);
    }
}

/// Canonical order: published before preprint, with a DOI before without, then the smallest id.
fn rank(c: &Citing) -> (bool, bool, usize, &str) {
    (c.preprint, c.doi.is_empty(), c.id.len(), c.id.as_str())
}

fn year_gap(a: Option<i32>, b: Option<i32>) -> Option<i32> {
    Some((a? - b?).abs()).filter(|g| *g <= 2)
}

/// Sets `dup_of` on every stored citing row (empty for the canonical record). Two records are
/// the same work when their DOIs are equal, or when title (20 characters or more) and first
/// author are equal, the years are at most two apart and one of them is a preprint. Called after
/// every write of citing rows.
pub fn mark_duplicates(conn: &Connection) -> Result<()> {
    let mut by_id: BTreeMap<String, Citing> = BTreeMap::new();
    {
        let mut st = conn.prepare(
            "SELECT citing_id, doi, citing_title, authors, citing_date, work_type, enriched, dup_of FROM backfill_citations",
        )?;
        let mut rows = st.query([])?;
        while let Some(r) = rows.next()? {
            let id: String = r.get(0)?;
            let enriched = r.get::<_, i64>(6)? != 0;
            let mark: String = r.get(7)?;
            if let Some(c) = by_id.get_mut(&id) {
                c.marks.insert(mark.clone());
                if c.enriched || !enriched {
                    continue;
                }
            }
            let title: String = r.get(2)?;
            let authors: String = r.get(3)?;
            let first = authors.split(';').next().unwrap_or("").trim();
            let author = citers::author_key(first).unwrap_or_else(|| citers::fold_name(first));
            let date: String = r.get(4)?;
            let marks = by_id.remove(&id).map(|c| c.marks).unwrap_or_else(|| HashSet::from([mark]));
            by_id.insert(
                id.clone(),
                Citing {
                    id,
                    doi: r.get::<_, String>(1)?.trim().to_ascii_lowercase(),
                    title: normalize_title(&title),
                    author,
                    year: date.get(..4).and_then(|y| y.parse().ok()),
                    preprint: r.get::<_, String>(5)? == "preprint",
                    enriched,
                    marks,
                },
            );
        }
    }
    let works: Vec<Citing> = by_id.into_values().collect();
    let mut parent: Vec<usize> = (0..works.len()).collect();

    let mut dois: HashMap<&str, usize> = HashMap::new();
    for (i, w) in works.iter().enumerate() {
        if !w.doi.is_empty() {
            let first = *dois.entry(w.doi.as_str()).or_insert(i);
            union(&mut parent, first, i);
        }
    }

    let mut titles: BTreeMap<(&str, &str), Vec<usize>> = BTreeMap::new();
    for (i, w) in works.iter().enumerate() {
        if w.title.chars().count() >= DUP_TITLE_MIN && !w.author.is_empty() {
            titles.entry((w.title.as_str(), w.author.as_str())).or_default().push(i);
        }
    }
    for group in titles.values().filter(|g| g.len() > 1) {
        // the groups the DOIs already made, restricted to this title
        let mut clusters: BTreeMap<usize, Vec<usize>> = BTreeMap::new();
        for &i in group {
            clusters.entry(find(&mut parent, i)).or_default().push(i);
        }
        let (mut published, mut preprints): (Vec<_>, Vec<_>) =
            clusters.into_values().partition(|c| c.iter().any(|&i| !works[i].preprint));
        published.sort_by_key(|c| c.iter().map(|&i| rank(&works[i])).min());
        preprints.sort_by_key(|c| c.iter().filter_map(|&i| works[i].year).min());
        let works = &works;
        let gap = |a: &[usize], b: &[usize]| {
            a.iter().flat_map(|&i| b.iter().filter_map(move |&j| year_gap(works[i].year, works[j].year))).min()
        };
        // A preprint joins one published version only: two published works never merge through it.
        let mut alone: Vec<Vec<usize>> = Vec::new();
        for p in preprints {
            match published.iter().filter_map(|c| gap(&p, c).map(|g| (g, c))).min_by_key(|(g, _)| *g) {
                Some((_, c)) => union(&mut parent, p[0], c[0]),
                None => match alone.iter().find(|a| gap(&p, a.as_slice()).is_some()) {
                    Some(a) => union(&mut parent, p[0], a[0]),
                    None => alone.push(p),
                },
            }
        }
    }

    let mut canon: HashMap<usize, usize> = HashMap::new();
    for i in 0..works.len() {
        let root = find(&mut parent, i);
        let best = canon.entry(root).or_insert(i);
        if rank(&works[i]) < rank(&works[*best]) {
            *best = i;
        }
    }
    // what the user typed is kept under the canonical id, also when that id changes later
    let marked: HashSet<String> = {
        let mut st = conn.prepare("SELECT DISTINCT citing_id FROM citation_marks")?;
        let rows = st.query_map([], |r| r.get(0))?;
        rows.collect::<rusqlite::Result<HashSet<_>>>()?
    };
    let mut set = conn.prepare("UPDATE backfill_citations SET dup_of=?2 WHERE citing_id=?1 AND dup_of<>?2")?;
    for (i, w) in works.iter().enumerate() {
        let best = canon[&find(&mut parent, i)];
        if best != i && marked.contains(&w.id) {
            let articles: Vec<String> = {
                let mut st = conn.prepare("SELECT article_key FROM citation_marks WHERE citing_id=?1")?;
                let rows = st.query_map([&w.id], |r| r.get(0))?;
                rows.collect::<rusqlite::Result<Vec<_>>>()?
            };
            for a in articles {
                move_mark(conn, &a, &w.id, &works[best].id)?;
            }
        }
        let want = if best == i { "" } else { works[best].id.as_str() };
        if w.marks.len() != 1 || !w.marks.contains(want) {
            set.execute(params![w.id, want])?;
        }
    }
    Ok(())
}

// ------------------------------------------------------------------ new Scholar ids

/// What identifies a profile entry apart from its Scholar id.
#[derive(Debug, Clone)]
pub struct Entry {
    pub key: String,
    title: String,
    year: Option<i64>,
    cites: HashSet<String>,
}

impl Entry {
    pub fn new(key: &str, title: &str, year: Option<i64>, cites_ids: &str) -> Entry {
        Entry {
            key: key.to_string(),
            title: normalize_title(title),
            year,
            cites: cites_ids.split(',').map(str::trim).filter(|c| !c.is_empty()).map(str::to_string).collect(),
        }
    }

    /// The same entry under another id: a shared cited-by id, or the same title and year.
    pub fn same(&self, other: &Entry) -> bool {
        !self.cites.is_disjoint(&other.cites)
            || (!self.title.is_empty() && self.title == other.title && self.year == other.year)
    }
}

/// The pairs `(old, new)` in which neither key appears in another pair.
pub fn one_to_one(pairs: Vec<(String, String)>) -> Vec<(String, String)> {
    let mut olds: HashMap<String, usize> = HashMap::new();
    let mut news: HashMap<String, usize> = HashMap::new();
    for (o, n) in &pairs {
        *olds.entry(o.clone()).or_default() += 1;
        *news.entry(n.clone()).or_default() += 1;
    }
    pairs.into_iter().filter(|(o, n)| olds[o] == 1 && news[n] == 1).collect()
}

fn exists(tx: &Transaction, sql: &str, key: &str) -> Result<bool> {
    Ok(tx.query_row(&format!("SELECT EXISTS({sql})"), [key], |r| r.get(0))?)
}

/// Gives everything stored under `old` to `new`. Where both have something of their own, the
/// new key's match, citing rows and override stay; the citation history and the older
/// `first_seen` always move.
pub fn move_article(tx: &Transaction, old: &str, new: &str) -> Result<()> {
    let both = [old, new];
    // what the user entered goes with the article whatever happens to the OpenAlex rows
    for table in ["citation_marks", "backfill_citations"] {
        let only = if table == "citation_marks" { "" } else { " AND source='manual'" };
        tx.execute(&format!("UPDATE OR IGNORE {table} SET article_key=?2 WHERE article_key=?1{only}"), both)?;
    }
    tx.execute("DELETE FROM citation_marks WHERE article_key=?1", [old])?;
    // an "unmatched" note is not worth more than the old key's matched work
    let new_has = exists(tx, "SELECT 1 FROM backfill_citations WHERE article_key=?1 AND source<>'manual'", new)?
        || exists(tx, "SELECT 1 FROM article_matches WHERE article_key=?1 AND source IS NOT NULL", new)?
        || (exists(tx, "SELECT 1 FROM article_matches WHERE article_key=?1", new)?
            && !exists(tx, "SELECT 1 FROM article_matches WHERE article_key=?1 AND source IS NOT NULL", old)?);
    for table in ["article_matches", "backfill_citations"] {
        if !new_has {
            let keep = if table == "backfill_citations" { " AND source<>'manual'" } else { "" };
            tx.execute(&format!("DELETE FROM {table} WHERE article_key=?1{keep}"), [new])?;
            tx.execute(&format!("UPDATE OR IGNORE {table} SET article_key=?2 WHERE article_key=?1"), both)?;
        }
        tx.execute(&format!("DELETE FROM {table} WHERE article_key=?1"), [old])?;
    }
    for table in ["article_citations", "article_overrides"] {
        tx.execute(&format!("UPDATE OR IGNORE {table} SET article_key=?2 WHERE article_key=?1"), both)?;
        tx.execute(&format!("DELETE FROM {table} WHERE article_key=?1"), [old])?;
    }
    if exists(tx, "SELECT 1 FROM articles WHERE article_key=?1", new)? {
        tx.execute(
            "UPDATE articles SET
               first_seen=MIN(first_seen, (SELECT first_seen FROM articles WHERE article_key=?1)),
               cites_ids=CASE WHEN cites_ids<>'' THEN cites_ids ELSE (SELECT cites_ids FROM articles WHERE article_key=?1) END
             WHERE article_key=?2",
            both,
        )?;
        tx.execute("DELETE FROM articles WHERE article_key=?1", [old])?;
    } else {
        tx.execute("UPDATE articles SET article_key=?2 WHERE article_key=?1", both)?;
    }
    tx.execute("DELETE FROM app_state WHERE key=?1", [db::shrink_key(old)])?;
    rename_in_events(tx, old, new)
}

/// Moves the user's marks of one row to another citing id; where both have marks the newer stay.
pub fn move_mark(conn: &Connection, article: &str, old: &str, new: &str) -> Result<()> {
    conn.execute(
        "DELETE FROM citation_marks WHERE article_key=?1 AND citing_id=?3 AND updated_at <
           (SELECT updated_at FROM citation_marks WHERE article_key=?1 AND citing_id=?2)",
        params![article, old, new],
    )?;
    conn.execute(
        "UPDATE OR IGNORE citation_marks SET citing_id=?3 WHERE article_key=?1 AND citing_id=?2",
        params![article, old, new],
    )?;
    conn.execute("DELETE FROM citation_marks WHERE article_key=?1 AND citing_id=?2", params![article, old])?;
    Ok(())
}

/// Notification data holds article keys in fields named "k".
fn rename_in_events(tx: &Transaction, old: &str, new: &str) -> Result<()> {
    fn walk(v: &mut serde_json::Value, old: &str, new: &str) -> bool {
        let mut changed = false;
        match v {
            serde_json::Value::Object(map) => {
                for (name, x) in map {
                    if name == "k" && x.as_str() == Some(old) {
                        *x = serde_json::Value::String(new.to_string());
                        changed = true;
                    } else {
                        changed |= walk(x, old, new);
                    }
                }
            }
            serde_json::Value::Array(list) => {
                for x in list {
                    changed |= walk(x, old, new);
                }
            }
            _ => {}
        }
        changed
    }
    let rows: Vec<(i64, String)> = {
        let mut st = tx.prepare("SELECT id, data FROM app_events")?;
        let rows = st.query_map([], |r| Ok((r.get(0)?, r.get(1)?)))?;
        rows.collect::<rusqlite::Result<Vec<_>>>()?
    };
    for (id, data) in rows {
        let Ok(mut v) = serde_json::from_str::<serde_json::Value>(&data) else { continue };
        if walk(&mut v, old, new) {
            tx.execute("UPDATE app_events SET data=?2 WHERE id=?1", params![id, v.to_string()])?;
        }
    }
    Ok(())
}

/// Keys that were split by an id change before 2.3.0: the old key's last snapshot is directly
/// followed by the new key's first one, and they are the same entry. Ordered by that moment.
fn split_pairs(conn: &Connection) -> Result<Vec<(String, String)>> {
    let mut entries: HashMap<String, Entry> = HashMap::new();
    {
        let mut st = conn.prepare("SELECT article_key, title, year, cites_ids FROM articles")?;
        let mut rows = st.query([])?;
        while let Some(r) = rows.next()? {
            let key: String = r.get(0)?;
            let e = Entry::new(&key, &r.get::<_, String>(1)?, r.get(2)?, &r.get::<_, String>(3)?);
            entries.insert(key, e);
        }
    }
    // the positions of every key in its profile's sequence of snapshots
    let mut at: BTreeMap<(String, String), Vec<usize>> = BTreeMap::new();
    {
        let mut st = conn.prepare(
            "SELECT s.profile_id, s.id, c.article_key FROM snapshots s
             LEFT JOIN article_citations c ON c.snapshot_id=s.id
             ORDER BY s.profile_id, s.fetched_at, s.id",
        )?;
        let mut rows = st.query([])?;
        let (mut profile, mut snapshot, mut pos) = (String::new(), 0i64, 0usize);
        while let Some(r) = rows.next()? {
            let (p, id): (String, i64) = (r.get(0)?, r.get(1)?);
            if p != profile {
                (profile, snapshot, pos) = (p, id, 0);
            } else if id != snapshot {
                snapshot = id;
                pos += 1;
            }
            if let Some(key) = r.get::<_, Option<String>>(2)? {
                at.entry((profile.clone(), key)).or_default().push(pos);
            }
        }
    }
    let mut starts: HashMap<(&str, usize), Vec<&(String, String)>> = HashMap::new();
    for (id, positions) in &at {
        starts.entry((id.0.as_str(), positions[0])).or_default().push(id);
    }
    let mut pairs: Vec<(usize, String, String)> = Vec::new();
    for (old, positions) in &at {
        let last = positions[positions.len() - 1];
        for new in starts.get(&(old.0.as_str(), last + 1)).into_iter().flatten() {
            let (Some(a), Some(b)) = (entries.get(&old.1), entries.get(&new.1)) else { continue };
            // the sets cannot overlap: the new one starts after the old one ended
            if a.same(b) {
                pairs.push((last, a.key.clone(), b.key.clone()));
            }
        }
    }
    pairs.sort();
    let order: Vec<(String, String)> = pairs.into_iter().map(|(_, o, n)| (o, n)).collect();
    Ok(one_to_one(order))
}

/// A consistent copy next to the database. An existing copy is kept.
fn backup(conn: &Connection) -> Result<()> {
    let db_path = conn.path().filter(|p| !p.is_empty()).context("the database has no file")?;
    let target = Path::new(db_path).with_file_name(BACKUP_FILE);
    if target.exists() {
        return Ok(());
    }
    // written under another name first: a half-written copy must not pass for a backup
    let part = target.with_extension("db.part");
    let _ = std::fs::remove_file(&part);
    conn.execute("VACUUM INTO ?1", [part.to_string_lossy()]).context("backup failed")?;
    std::fs::rename(&part, &target).context("backup failed")?;
    Ok(())
}

fn repair_split(conn: &Connection) -> Result<()> {
    let pairs = split_pairs(conn)?;
    if !pairs.is_empty() {
        backup(conn)?;
    }
    let tx = conn.unchecked_transaction()?;
    for (old, new) in &pairs {
        move_article(&tx, old, new)?;
    }
    if !pairs.is_empty() {
        mark_duplicates(&tx)?;
    }
    db::set_state(&tx, STATE_REKEY_REPAIRED, &db::ts(chrono::Utc::now()))?;
    tx.commit()?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_unambiguous_pairs_are_taken() {
        let p = |a: &str, b: &str| (a.to_string(), b.to_string());
        assert_eq!(one_to_one(vec![p("a", "x"), p("b", "y"), p("b", "z"), p("c", "w"), p("d", "w")]), vec![p("a", "x")]);
        let e = |title: &str, year, cites: &str| Entry::new("k", title, year, cites);
        assert!(e("A", None, "1,2").same(&e("B", Some(2020), "2")));
        assert!(e("Same Title!", Some(2020), "").same(&e("same title", Some(2020), "")));
        assert!(!e("Same Title", Some(2020), "1").same(&e("Same Title", Some(2021), "2")));
    }
}
