//! The citation file ("Atıf dosyası"): an evidence list with one row per own article and citing
//! work, what the user entered about rows and journals, and its Excel workbook. It never scores
//! anything and never guesses an index.

use std::collections::{BTreeMap, HashMap, HashSet};
use std::path::Path;

use anyhow::Result;
use chrono::Utc;
use rusqlite::{params, Connection, OptionalExtension};
use rust_xlsxwriter::{Color, Format, FormatAlign, FormatBorder, Formula, Url, Workbook, Worksheet};
use serde::{Deserialize, Serialize};

use crate::backfill::{self, ApiError, Http};
use crate::citers::{self, Ctx, Kind};
use crate::{db, i18n};

/// `app_state`: the work types switched on (comma separated).
const STATE_TYPES: &str = "citation_file_types";
/// Every type key, in menu order, and whether it starts switched on.
pub const TYPES: [(&str, bool); 13] = [
    ("article", true),
    ("review", true),
    ("book", true),
    ("book-chapter", true),
    ("editorial", true),
    ("letter", true),
    ("software-paper", true),
    ("unknown", true),
    ("preprint", false),
    (REPOSITORY, false),
    ("dissertation", false),
    ("conference-paper", false),
    ("dataset", false),
];
const OTHER: &str = "other";
/// A record that is only in a repository (Zenodo, a university archive), whatever OpenAlex calls it.
const REPOSITORY: &str = "repository";
/// Journal index values, in the order of the summary sheet ("" = not entered comes last there).
pub const INDEXES: [&str; 8] = ["sci", "esci", "scopus", "trdizin", "other_int", "book_int", "book_nat", "none"];

pub fn type_key(work_type: &str) -> &'static str {
    match work_type {
        "" => "unknown",
        "proceedings-article" | "proceedings" | "conference-paper" => "conference-paper",
        other => TYPES.iter().map(|t| t.0).find(|k| *k == other).unwrap_or(OTHER),
    }
}

/// The type the list goes by. An "article" whose only place is a repository was not published in
/// a journal, so it gets a type of its own; preprints, theses and data sets keep theirs.
fn listed_type<'a>(work_type: &'a str, source_type: &str) -> &'a str {
    let published = TYPES.iter().any(|(k, on)| *on && *k == type_key(work_type));
    if source_type == REPOSITORY && published {
        REPOSITORY
    } else {
        work_type
    }
}

/// An error the UI shows: the key and the localized text.
#[derive(Debug, Clone, Serialize, PartialEq)]
pub struct CfError {
    pub key: String,
    pub message: String,
}

impl CfError {
    pub fn new(lang: &str, key: &str) -> CfError {
        CfError { key: key.to_string(), message: i18n::tr(lang, key).to_string() }
    }
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct Filter {
    pub year_from: Option<i32>,
    pub year_to: Option<i32>,
    /// Own article keys; empty = all.
    pub articles: Vec<String>,
    /// Types switched on; `None` = the remembered choice.
    pub types: Option<Vec<String>>,
}

#[derive(Debug, Clone, Serialize)]
pub struct OwnArticle {
    pub key: String,
    pub title: String,
    pub year: Option<i64>,
    pub venue: String,
    pub doi: String,
}

#[derive(Debug, Clone, Serialize)]
pub struct CitingWork {
    pub id: String,
    pub title: String,
    pub authors: Vec<String>,
    pub venue: String,
    pub venue_id: String,
    pub year: Option<i32>,
    pub date: String,
    pub precision: String,
    pub volume: String,
    pub issue: String,
    pub first_page: String,
    pub last_page: String,
    pub doi: String,
    pub url: String,
    #[serde(rename = "type")]
    pub work_type: String,
    pub manual: bool,
}

#[derive(Debug, Clone, Serialize)]
pub struct Row {
    /// Number in the list (rows that are in only).
    pub n: Option<usize>,
    pub article: OwnArticle,
    pub work: CitingWork,
    pub idx: String,
    pub include_state: &'static str,
    pub reason: Option<&'static str>,
    pub include: Option<u8>,
    pub is_self: bool,
    pub self_by: Option<&'static str>,
    pub self_override: Option<u8>,
    pub is_coauthor: bool,
    pub evidence: bool,
    pub note: String,
    pub year_override: Option<i32>,
    pub warnings: Vec<&'static str>,
}

impl Row {
    pub fn year(&self) -> Option<i32> {
        self.year_override.or(self.work.year)
    }
}

#[derive(Debug, Clone, Serialize)]
pub struct ArticleCount {
    pub key: String,
    pub title: String,
    #[serde(rename = "in")]
    pub included: usize,
    pub out: usize,
}

#[derive(Debug, Clone, Default, Serialize)]
pub struct Summary {
    #[serde(rename = "in")]
    pub included: usize,
    pub out_self: usize,
    pub out_type: usize,
    pub out_forced: usize,
    pub venues_without_index: usize,
}

#[derive(Debug, Clone, Serialize)]
pub struct TypeCount {
    pub key: &'static str,
    pub on: bool,
    pub count: usize,
}

#[derive(Debug, Clone, Serialize)]
pub struct ArticleName {
    pub key: String,
    pub title: String,
}

#[derive(Debug, Clone, Serialize)]
pub struct CitationFile {
    pub filter: Filter,
    pub rows: Vec<Row>,
    pub per_article: Vec<ArticleCount>,
    pub per_index: BTreeMap<String, usize>,
    pub summary: Summary,
    pub types: Vec<TypeCount>,
    pub articles: Vec<ArticleName>,
    pub years_available: Vec<i32>,
    pub pending_reread: i64,
}

// ------------------------------------------------------------------ reading

#[derive(Default, Clone)]
struct Mark {
    include: Option<bool>,
    evidence: bool,
    year_override: Option<i32>,
    note: String,
}

struct Stored {
    article_key: String,
    citing_id: String,
    manual: bool,
    title: String,
    date: String,
    precision: String,
    venue: String,
    source_id: String,
    doi: String,
    authors: String,
    authorships: String,
    author_orcids: String,
    work_type: String,
    source_type: String,
    enriched: bool,
    volume: String,
    issue: String,
    first_page: String,
    last_page: String,
}

fn load_stored(conn: &Connection) -> Result<Vec<Stored>> {
    let mut st = conn.prepare(
        "SELECT article_key, citing_id, source='manual', citing_title, citing_date, date_precision, venue, source_id, doi,
                authors, authorships, author_orcids, work_type, enriched, volume, issue, first_page, last_page, source_type
         FROM live_citations ORDER BY citing_date DESC, citing_id, article_key",
    )?;
    let rows = st.query_map([], |r| {
        Ok(Stored {
            article_key: r.get(0)?,
            citing_id: r.get(1)?,
            manual: r.get(2)?,
            title: r.get(3)?,
            date: r.get(4)?,
            precision: r.get(5)?,
            venue: r.get(6)?,
            source_id: r.get(7)?,
            doi: r.get(8)?,
            authors: r.get(9)?,
            authorships: r.get(10)?,
            author_orcids: r.get(11)?,
            work_type: r.get(12)?,
            enriched: r.get::<_, i64>(13)? != 0,
            volume: r.get(14)?,
            issue: r.get(15)?,
            first_page: r.get(16)?,
            last_page: r.get(17)?,
            source_type: r.get(18)?,
        })
    })?;
    Ok(rows.collect::<rusqlite::Result<Vec<_>>>()?)
}

fn load_marks(conn: &Connection) -> Result<HashMap<(String, String), Mark>> {
    let mut st = conn.prepare(
        "SELECT article_key, citing_id, include, evidence, year_override, note FROM citation_marks",
    )?;
    let rows = st.query_map([], |r| {
        Ok((
            (r.get::<_, String>(0)?, r.get::<_, String>(1)?),
            Mark {
                include: r.get::<_, Option<i64>>(2)?.map(|v| v != 0),
                evidence: r.get::<_, i64>(3)? != 0,
                year_override: r.get(4)?,
                note: r.get(5)?,
            },
        ))
    })?;
    Ok(rows.collect::<rusqlite::Result<HashMap<_, _>>>()?)
}

fn name_key(venue: &str) -> String {
    venue.trim().to_lowercase()
}

/// The entered journal indexes, found by source id or by name, so that a journal keeps its entry
/// when a later refresh brings the id it did not have.
struct Indexes {
    by_id: HashMap<String, String>,
    by_name: HashMap<String, String>,
}

impl Indexes {
    fn load(conn: &Connection) -> Result<Indexes> {
        let mut st = conn.prepare("SELECT venue_id, venue_name, idx FROM venue_index ORDER BY updated_at, rowid")?;
        let rows = st
            .query_map([], |r| Ok((r.get::<_, String>(0)?, r.get::<_, String>(1)?, r.get::<_, String>(2)?)))?
            .collect::<rusqlite::Result<Vec<_>>>()?;
        let mut out = Indexes { by_id: HashMap::new(), by_name: HashMap::new() };
        for (id, name, idx) in rows {
            out.by_name.insert(name_key(&name), idx.clone());
            out.by_id.insert(id, idx);
        }
        Ok(out)
    }

    fn of(&self, venue_id: &str, venue: &str) -> String {
        if venue_id.is_empty() {
            return String::new();
        }
        let name = name_key(venue);
        self.by_id
            .get(venue_id)
            .or_else(|| self.by_id.get(&name))
            // the row lost its id: fall back to the entry of the same name
            .or_else(|| if venue_id == name { self.by_name.get(&name) } else { None })
            .cloned()
            .unwrap_or_default()
    }
}

/// Own articles in list order: citations in the latest snapshot (most first), then title.
fn own_articles(conn: &Connection) -> Result<Vec<OwnArticle>> {
    let mut st = conn.prepare(
        "SELECT a.article_key, a.title, a.year, a.venue,
                COALESCE((SELECT doi FROM article_overrides o WHERE o.article_key=a.article_key AND doi<>''),
                         (SELECT doi FROM article_matches m WHERE m.article_key=a.article_key), ''),
                COALESCE((SELECT citations FROM article_citations c WHERE c.article_key=a.article_key AND c.snapshot_id=
                          (SELECT id FROM snapshots ORDER BY fetched_at DESC, id DESC LIMIT 1)), 0) AS cites
         FROM articles a ORDER BY cites DESC, a.title, a.article_key",
    )?;
    let rows = st.query_map([], |r| {
        Ok(OwnArticle { key: r.get(0)?, title: r.get(1)?, year: r.get(2)?, venue: r.get(3)?, doi: r.get(4)? })
    })?;
    Ok(rows.collect::<rusqlite::Result<Vec<_>>>()?)
}

fn types_on(conn: &Connection, filter: &Filter) -> Result<HashSet<String>> {
    if let Some(t) = &filter.types {
        return Ok(t.iter().cloned().collect());
    }
    Ok(match db::get_state(conn, STATE_TYPES)? {
        Some(s) => s.split(',').filter(|x| !x.is_empty()).map(str::to_string).collect(),
        None => TYPES.iter().filter(|t| t.1).map(|t| t.0.to_string()).collect(),
    })
}

/// Saves the type choice of a filter that names one.
pub fn remember_types(conn: &Connection, filter: &Filter) -> Result<()> {
    if let Some(t) = &filter.types {
        db::set_state(conn, STATE_TYPES, &t.join(","))?;
    }
    Ok(())
}

pub fn build(conn: &Connection, orcid: &str, filter: &Filter) -> Result<CitationFile> {
    use chrono::Datelike;
    let stored = load_stored(conn)?;
    let marks = load_marks(conn)?;
    let indexes = Indexes::load(conn)?;
    let ctx = Ctx::load(conn, orcid, chrono::Local::now().year())?;
    let articles = own_articles(conn)?;
    let order: HashMap<&str, usize> = articles.iter().enumerate().map(|(i, a)| (a.key.as_str(), i)).collect();
    let on = types_on(conn, filter)?;

    // a work is described by one of its rows (the first that was read with all fields), and a
    // journal seen anywhere with a source id has that id everywhere
    let mut best: HashMap<&str, &Stored> = HashMap::new();
    let mut ids: HashMap<String, &str> = HashMap::new();
    for s in &stored {
        let e = best.entry(s.citing_id.as_str()).or_insert(s);
        if !e.enriched && s.enriched {
            *e = s;
        }
        if !s.source_id.is_empty() {
            ids.entry(name_key(&s.venue)).or_insert(s.source_id.as_str());
        }
    }
    type Described = (CitingWork, Kind, &'static str);
    let mut works: HashMap<&str, Described> = HashMap::with_capacity(best.len());
    for (&id, s) in &best {
        let (authors, orcids) = citers::people_of(&s.authorships, &s.authors, &s.author_orcids);
        let kind = citers::kind_of(id, &authors, &orcids, &ctx);
        let by = if !kind.is_self() {
            ""
        } else if ctx.self_marks.contains_key(id) {
            "user"
        } else if kind == Kind::SelfOrcid {
            "orcid"
        } else {
            "name"
        };
        let venue = s.venue.trim().to_string();
        let venue_id = if !s.source_id.is_empty() {
            s.source_id.clone()
        } else {
            let name = name_key(&venue);
            ids.get(&name).map(|i| i.to_string()).filter(|_| !name.is_empty()).unwrap_or(name)
        };
        let work = CitingWork {
            id: id.to_string(),
            title: s.title.clone(),
            authors: authors.into_iter().map(|a| a.name).filter(|n| !n.is_empty()).collect(),
            venue,
            venue_id,
            year: s.date.get(..4).and_then(|y| y.parse().ok()),
            date: s.date.clone(),
            precision: s.precision.clone(),
            volume: s.volume.clone(),
            issue: s.issue.clone(),
            first_page: s.first_page.clone(),
            last_page: s.last_page.clone(),
            doi: s.doi.clone(),
            url: db::work_url(&s.doi, id),
            work_type: listed_type(&s.work_type, &s.source_type).to_string(),
            manual: false,
        };
        works.insert(id, (work, kind, by));
    }

    let mut years: HashSet<i32> = HashSet::new();
    let mut listed: HashSet<usize> = HashSet::new();
    let mut picked: Vec<(usize, Row)> = Vec::new();
    for s in &stored {
        let Some(&at) = order.get(s.article_key.as_str()) else { continue };
        let Some((work, kind, by)) = works.get(s.citing_id.as_str()) else { continue };
        let mark = marks.get(&(s.article_key.clone(), s.citing_id.clone())).cloned().unwrap_or_default();
        let year = mark.year_override.or(work.year);
        years.extend(year);
        listed.insert(at);
        if !filter.articles.is_empty() && !filter.articles.contains(&s.article_key) {
            continue;
        }
        if filter.year_from.is_some() || filter.year_to.is_some() {
            let Some(y) = year else { continue };
            if filter.year_from.is_some_and(|f| y < f) || filter.year_to.is_some_and(|t| y > t) {
                continue;
            }
        }
        let is_self = kind.is_self();
        let reason = match mark.include {
            Some(false) => Some("forced_out"),
            Some(true) => None,
            None if is_self => Some("self"),
            // a work the user added by hand is wanted, whatever its type
            None if !s.manual && !on.contains(type_key(&work.work_type)) => Some("type"),
            None => None,
        };
        let idx = indexes.of(&work.venue_id, &work.venue);
        let mut warnings = Vec::new();
        if !s.manual && !best[s.citing_id.as_str()].enriched {
            warnings.push("not_reread");
        } else if work.volume.is_empty() && work.issue.is_empty() {
            warnings.push("no_volume_issue");
        }
        if idx.is_empty() {
            warnings.push("no_index");
        }
        if !mark.evidence {
            warnings.push("no_evidence");
        }
        if year.is_none() {
            warnings.push("no_year");
        }
        let mut work = work.clone();
        work.manual = s.manual;
        picked.push((
            at,
            Row {
                n: None,
                article: articles[at].clone(),
                work,
                idx,
                include_state: if reason.is_none() { "in" } else { "out" },
                reason,
                include: mark.include.map(u8::from),
                is_self,
                self_by: (!by.is_empty()).then_some(*by),
                self_override: ctx.self_marks.get(&s.citing_id).map(|&v| u8::from(v)),
                is_coauthor: *kind == Kind::Coauthor,
                evidence: mark.evidence,
                note: mark.note,
                year_override: mark.year_override,
                warnings,
            },
        ));
    }
    // own article, then citing work by the year it is listed under, then date (undated last), title
    picked.sort_by(|(a, x), (b, y)| {
        a.cmp(b)
            .then_with(|| x.year().is_none().cmp(&y.year().is_none()))
            .then_with(|| x.year().cmp(&y.year()))
            .then_with(|| x.work.date.is_empty().cmp(&y.work.date.is_empty()))
            .then_with(|| x.work.date.cmp(&y.work.date))
            .then_with(|| x.work.title.cmp(&y.work.title))
            .then_with(|| x.work.id.cmp(&y.work.id))
    });

    let mut rows: Vec<Row> = Vec::with_capacity(picked.len());
    let mut per_article: Vec<ArticleCount> = Vec::new();
    let mut per_index: BTreeMap<String, usize> = BTreeMap::new();
    let mut summary = Summary::default();
    let mut without: HashSet<String> = HashSet::new();
    let mut counts: HashMap<&'static str, usize> = HashMap::new();
    for (_, mut row) in picked {
        if per_article.last().is_none_or(|a| a.key != row.article.key) {
            per_article.push(ArticleCount { key: row.article.key.clone(), title: row.article.title.clone(), included: 0, out: 0 });
        }
        let article = per_article.last_mut().expect("just pushed");
        *counts.entry(type_key(&row.work.work_type)).or_default() += 1;
        match row.reason {
            None => {
                summary.included += 1;
                row.n = Some(summary.included);
                article.included += 1;
                *per_index.entry(row.idx.clone()).or_default() += 1;
                if row.idx.is_empty() && !row.work.venue_id.is_empty() {
                    without.insert(row.work.venue_id.clone());
                }
            }
            Some(why) => {
                article.out += 1;
                match why {
                    "self" => summary.out_self += 1,
                    "type" => summary.out_type += 1,
                    _ => summary.out_forced += 1,
                }
            }
        }
        rows.push(row);
    }
    summary.venues_without_index = without.len();
    let types = TYPES
        .iter()
        .map(|t| t.0)
        .chain([OTHER])
        .map(|key| TypeCount { key, on: on.contains(key), count: counts.get(key).copied().unwrap_or(0) })
        .collect();
    let mut years_available: Vec<i32> = years.into_iter().collect();
    years_available.sort_unstable_by(|a, b| b.cmp(a));
    let names = articles
        .iter()
        .enumerate()
        .filter(|(i, _)| listed.contains(i))
        .map(|(_, a)| ArticleName { key: a.key.clone(), title: a.title.clone() })
        .collect();
    let mut filter = filter.clone();
    filter.types = Some(TYPES.iter().map(|t| t.0).chain([OTHER]).filter(|k| on.contains(*k)).map(str::to_string).collect());
    Ok(CitationFile {
        filter,
        rows,
        per_article,
        per_index,
        summary,
        types,
        articles: names,
        years_available,
        pending_reread: db::unenriched_rows(conn)?,
    })
}

// ------------------------------------------------------------------ what the user enters

/// Applies `patch` to the marks of one row. `false`: the row does not exist or a value is
/// unreadable (nothing is written). "Self-citation" belongs to the work, so it is written for
/// every article that lists it.
pub fn set_mark(conn: &mut Connection, article: &str, citing: &str, patch: &serde_json::Value) -> Result<bool> {
    let Some(patch) = patch.as_object() else { return Ok(false) };
    // Some(None) = back to the rule
    let flag = |v: &serde_json::Value| -> Option<Option<bool>> {
        match v {
            serde_json::Value::Null => Some(None),
            serde_json::Value::Bool(b) => Some(Some(*b)),
            serde_json::Value::Number(n) => match n.as_i64() {
                Some(0) => Some(Some(false)),
                Some(1) => Some(Some(true)),
                _ => None,
            },
            _ => None,
        }
    };
    let tx = conn.transaction()?;
    let mut st = tx.prepare("SELECT article_key FROM live_citations WHERE citing_id=?1")?;
    let listed = st.query_map([citing], |r| r.get::<_, String>(0))?.collect::<rusqlite::Result<Vec<_>>>()?;
    drop(st);
    if !listed.iter().any(|a| a == article) {
        return Ok(false);
    }
    let now = db::ts(Utc::now());
    let touch = |key: &str| {
        tx.execute(
            "INSERT OR IGNORE INTO citation_marks(article_key, citing_id, updated_at) VALUES (?1,?2,?3)",
            params![key, citing, now],
        )
    };
    let write = |key: &str, column: &str, value: &dyn rusqlite::ToSql| {
        tx.execute(
            &format!("UPDATE citation_marks SET {column}=?3, updated_at=?4 WHERE article_key=?1 AND citing_id=?2"),
            params![key, citing, value, now],
        )
    };
    for (name, value) in patch {
        match name.as_str() {
            "include" => {
                let Some(v) = flag(value) else { return Ok(false) };
                touch(article)?;
                write(article, "include", &v)?;
            }
            "self_override" => {
                let Some(v) = flag(value) else { return Ok(false) };
                for key in &listed {
                    touch(key)?;
                    write(key, "self_override", &v)?;
                }
                // also rows of articles that are not listed at the moment
                tx.execute("UPDATE citation_marks SET self_override=?2 WHERE citing_id=?1", params![citing, v])?;
            }
            "evidence" => {
                let Some(Some(v)) = flag(value) else { return Ok(false) };
                touch(article)?;
                write(article, "evidence", &v)?;
            }
            "year_override" => {
                let v = match value {
                    serde_json::Value::Null => None,
                    other => match other.as_i64().filter(|y| (1800..=2200).contains(y)) {
                        Some(y) => Some(y),
                        None => return Ok(false),
                    },
                };
                touch(article)?;
                write(article, "year_override", &v)?;
            }
            "note" => {
                let Some(v) = value.as_str() else { return Ok(false) };
                touch(article)?;
                write(article, "note", &v.trim())?;
            }
            _ => return Ok(false),
        }
    }
    tx.execute(
        "DELETE FROM citation_marks WHERE include IS NULL AND self_override IS NULL AND evidence=0
           AND year_override IS NULL AND note=''",
        [],
    )?;
    tx.commit()?;
    Ok(true)
}

/// Sets (or, with an empty `idx`, removes) the index of a journal. `false`: bad input.
pub fn set_venue_index(conn: &mut Connection, venue_id: &str, venue_name: &str, idx: &str) -> Result<bool> {
    if venue_id.is_empty() || !(idx.is_empty() || INDEXES.contains(&idx)) {
        return Ok(false);
    }
    let name = name_key(venue_name);
    let tx = conn.transaction()?;
    // one entry per journal: the given id, the entry made before the id was known, and, when the
    // row has no id, whatever carries the same name
    let old: Vec<(String, String)> = {
        let mut st = tx.prepare("SELECT venue_id, venue_name FROM venue_index")?;
        let rows = st.query_map([], |r| Ok((r.get(0)?, r.get(1)?)))?;
        rows.collect::<rusqlite::Result<Vec<_>>>()?
    };
    for (id, other) in old {
        if id == venue_id || id == name || (venue_id == name && name_key(&other) == name) {
            tx.execute("DELETE FROM venue_index WHERE venue_id=?1", [id])?;
        }
    }
    if !idx.is_empty() {
        tx.execute(
            "INSERT INTO venue_index(venue_id, venue_name, idx, updated_at) VALUES (?1,?2,?3,?4)",
            params![venue_id, venue_name.trim(), idx, db::ts(Utc::now())],
        )?;
    }
    tx.commit()?;
    Ok(true)
}

#[derive(Debug, Clone, Serialize, PartialEq)]
pub struct Added {
    pub article_key: String,
    pub citing_id: String,
    pub title: String,
}

/// Looks the DOI up in OpenAlex and stores the work as a citation of `article`, added by hand.
/// No notification is made of it.
pub async fn add_by_doi(path: &Path, http: &Http, article: &str, doi: &str, lang: &str) -> Result<Added, CfError> {
    let err = |key: &str| CfError::new(lang, key);
    let failed = |e: anyhow::Error| CfError { key: "cf.err_save".into(), message: format!("{e:#}") };
    let doi = backfill::normalize_doi(doi).ok_or_else(|| err("cf.err_bad_doi"))?;
    let own_match: Option<String> = {
        let conn = db::open(path).map_err(failed)?;
        let known: bool = conn
            .query_row("SELECT EXISTS(SELECT 1 FROM articles WHERE article_key=?1)", [article], |r| r.get(0))
            .map_err(|e| failed(e.into()))?;
        if !known {
            return Err(err("cf.err_no_article"));
        }
        let own = own_articles(&conn).map_err(failed)?;
        if own.iter().any(|a| a.key == article && a.doi.eq_ignore_ascii_case(&doi)) {
            return Err(err("cf.err_own_article"));
        }
        let listed: bool = conn
            .query_row(
                "SELECT EXISTS(SELECT 1 FROM backfill_citations WHERE article_key=?1 AND lower(doi)=?2)",
                params![article, doi],
                |r| r.get(0),
            )
            .map_err(|e| failed(e.into()))?;
        if listed {
            return Err(err("cf.err_already_listed"));
        }
        if backfill::pause_active(&conn, Utc::now()).map_err(failed)?.is_some() {
            return Err(err("cf.err_budget"));
        }
        db::matched_work(&conn, article).map_err(failed)?
    };
    let record = match backfill::work_by_doi(http, &doi).await {
        Ok(Some(r)) => r,
        Ok(None) => return Err(err("cf.err_not_found")),
        Err(ApiError::DailyBudget) => return Err(err("cf.err_budget")),
        Err(_) => return Err(err("cf.err_network")),
    };
    if own_match.as_deref() == Some(record.citing_id.as_str()) {
        return Err(err("cf.err_own_article"));
    }
    let mut conn = db::open(path).map_err(failed)?;
    if !db::add_manual_citing(&mut conn, article, &record).map_err(failed)? {
        return Err(err("cf.err_already_listed"));
    }
    Ok(Added { article_key: article.to_string(), citing_id: record.citing_id, title: record.citing_title })
}

// ------------------------------------------------------------------ Excel

fn pages(w: &CitingWork) -> String {
    match (w.first_page.as_str(), w.last_page.as_str()) {
        ("", "") => String::new(),
        (f, "") => f.to_string(),
        ("", l) => l.to_string(),
        (f, l) if f == l => f.to_string(),
        (f, l) => format!("{f}-{l}"),
    }
}

fn header(ws: &mut Worksheet, columns: &[(&str, f64)], rows: usize) -> Result<()> {
    let format = Format::new().set_bold().set_background_color(Color::RGB(0xE8EEF7)).set_border_bottom(FormatBorder::Thin);
    let cell = Format::new().set_text_wrap().set_align(FormatAlign::Top);
    for (c, (title, width)) in columns.iter().enumerate() {
        ws.write_string_with_format(0, c as u16, *title, &format)?;
        ws.set_column_width(c as u16, *width)?;
        ws.set_column_format(c as u16, &cell)?;
    }
    ws.set_freeze_panes(1, 0)?;
    ws.autofilter(0, 0, rows.max(1) as u32, (columns.len() - 1) as u16)?;
    Ok(())
}

/// Text cells are written as strings, so a title that starts with `=`, `+`, `-` or `@` stays text.
fn write_doi(ws: &mut Worksheet, row: u32, col: u16, doi: &str) -> Result<()> {
    if doi.is_empty() {
        return Ok(());
    }
    // a `#` would be read as a place inside the page and open another work
    if doi.contains('#') || ws.write_url_with_text(row, col, Url::new(format!("https://doi.org/{doi}")), doi).is_err() {
        ws.write_string(row, col, doi)?;
    }
    Ok(())
}

fn column_letter(mut c: usize) -> String {
    let mut out = String::new();
    loop {
        out.insert(0, (b'A' + (c % 26) as u8) as char);
        if c < 26 {
            return out;
        }
        c = c / 26 - 1;
    }
}

/// The workbook: the list, what was left out and why, and the counts per article and index as
/// live formulas over the list.
pub fn write_xlsx(file: &CitationFile, path: &Path, lang: &str) -> Result<()> {
    let tr = |k: &str| i18n::tr(lang, k);
    let index_name = |idx: &str| tr(&format!("cf.idx.{}", if idx.is_empty() { "empty" } else { idx })).to_string();
    let included: Vec<&Row> = file.rows.iter().filter(|r| r.n.is_some()).collect();
    let left: Vec<&Row> = file.rows.iter().filter(|r| r.n.is_none()).collect();
    // own articles with rows in the list, numbered for the formulas (titles can be too long for
    // a COUNTIFS criterion or contain wildcards)
    let mut own: Vec<&OwnArticle> = Vec::new();
    for r in &included {
        if own.last().is_none_or(|a| a.key != r.article.key) {
            own.push(&r.article);
        }
    }
    let mut wb = Workbook::new();

    let sheet1 = tr("cf.xl.sheet.list");
    {
        let ws = wb.add_worksheet();
        ws.set_name(sheet1)?;
        let columns = [
            (tr("cf.xl.n"), 6.0),
            (tr("cf.xl.own"), 40.0),
            (tr("cf.xl.authors"), 36.0),
            (tr("cf.xl.title"), 50.0),
            (tr("cf.xl.venue"), 30.0),
            (tr("cf.xl.year"), 7.0),
            (tr("cf.xl.volume"), 8.0),
            (tr("cf.xl.issue"), 7.0),
            (tr("cf.xl.pages"), 11.0),
            ("DOI", 30.0),
            (tr("cf.xl.date"), 11.0),
            (tr("cf.xl.index"), 22.0),
            (tr("cf.xl.evidence"), 8.0),
            (tr("cf.xl.note"), 30.0),
            (tr("cf.xl.coauthor"), 12.0),
            (tr("cf.xl.own_no"), 10.0),
        ];
        header(ws, &columns, included.len())?;
        let mut at = 0usize;
        for (i, r) in included.iter().enumerate() {
            let row = i as u32 + 1;
            while own[at].key != r.article.key {
                at += 1;
            }
            ws.write_number(row, 0, r.n.unwrap_or_default() as f64)?;
            ws.write_string(row, 1, &r.article.title)?;
            ws.write_string(row, 2, r.work.authors.join("; "))?;
            ws.write_string(row, 3, &r.work.title)?;
            ws.write_string(row, 4, &r.work.venue)?;
            if let Some(y) = r.year() {
                ws.write_number(row, 5, f64::from(y))?;
            }
            ws.write_string(row, 6, &r.work.volume)?;
            ws.write_string(row, 7, &r.work.issue)?;
            ws.write_string(row, 8, pages(&r.work))?;
            write_doi(ws, row, 9, &r.work.doi)?;
            ws.write_string(row, 10, &r.work.date)?;
            ws.write_string(row, 11, index_name(&r.idx))?;
            ws.write_string(row, 12, if r.evidence { "✓" } else { "" })?;
            ws.write_string(row, 13, &r.note)?;
            ws.write_string(row, 14, if r.is_coauthor { tr("cf.xl.coauthor_mark") } else { "" })?;
            ws.write_number(row, 15, (at + 1) as f64)?;
        }
    }

    {
        let ws = wb.add_worksheet();
        ws.set_name(tr("cf.xl.sheet.out"))?;
        let columns = [
            (tr("cf.xl.own"), 40.0),
            (tr("cf.xl.authors"), 36.0),
            (tr("cf.xl.title"), 50.0),
            (tr("cf.xl.venue"), 30.0),
            (tr("cf.xl.year"), 7.0),
            ("DOI", 30.0),
            (tr("cf.xl.date"), 11.0),
            (tr("cf.xl.reason"), 24.0),
        ];
        header(ws, &columns, left.len())?;
        for (i, r) in left.iter().enumerate() {
            let row = i as u32 + 1;
            ws.write_string(row, 0, &r.article.title)?;
            ws.write_string(row, 1, r.work.authors.join("; "))?;
            ws.write_string(row, 2, &r.work.title)?;
            ws.write_string(row, 3, &r.work.venue)?;
            if let Some(y) = r.year() {
                ws.write_number(row, 4, f64::from(y))?;
            }
            write_doi(ws, row, 5, &r.work.doi)?;
            ws.write_string(row, 6, &r.work.date)?;
            ws.write_string(row, 7, tr(&format!("cf.reason.{}", r.reason.unwrap_or_default())))?;
        }
    }

    {
        let ws = wb.add_worksheet();
        ws.set_name(tr("cf.xl.sheet.summary"))?;
        let kinds: Vec<&str> = INDEXES.iter().copied().chain([""]).collect();
        let labels: Vec<String> = kinds.iter().map(|k| index_name(k)).collect();
        let mut columns: Vec<(&str, f64)> = vec![(tr("cf.xl.own_no"), 10.0), (tr("cf.xl.own"), 60.0)];
        columns.extend(labels.iter().map(|l| (l.as_str(), 16.0)));
        columns.push((tr("cf.xl.total"), 10.0));
        header(ws, &columns, own.len())?;
        let last = included.len() + 1;
        let quoted = format!("'{}'", sheet1.replace('\'', "''"));
        let numbers = format!("{quoted}!$P$2:$P${last}");
        let index_col = format!("{quoted}!$L$2:$L${last}");
        let mut counts = vec![vec![0usize; kinds.len()]; own.len()];
        let mut at = 0usize;
        for r in &included {
            while own[at].key != r.article.key {
                at += 1;
            }
            counts[at][kinds.iter().position(|k| *k == r.idx).unwrap_or(kinds.len() - 1)] += 1;
        }
        for (i, a) in own.iter().enumerate() {
            let row = i as u32 + 1;
            ws.write_number(row, 0, (i + 1) as f64)?;
            ws.write_string(row, 1, &a.title)?;
            for (k, n) in counts[i].iter().enumerate() {
                let head = format!("{}$1", column_letter(k + 2));
                let formula = format!("=COUNTIFS({numbers},$A{},{index_col},{head})", row + 1);
                ws.write_formula(row, (k + 2) as u16, Formula::new(formula).set_result(n.to_string()))?;
            }
            let total: usize = counts[i].iter().sum();
            let formula = format!("=SUM(C{0}:{1}{0})", row + 1, column_letter(kinds.len() + 1));
            ws.write_formula(row, (kinds.len() + 2) as u16, Formula::new(formula).set_result(total.to_string()))?;
        }
        if !own.is_empty() {
            let row = own.len() as u32 + 1;
            let bold = Format::new().set_bold().set_border_top(FormatBorder::Thin);
            ws.write_string_with_format(row, 1, tr("cf.xl.total"), &bold)?;
            for k in 0..=kinds.len() {
                let col = column_letter(k + 2);
                let n: usize = if k < kinds.len() { counts.iter().map(|c| c[k]).sum() } else { included.len() };
                let formula = Formula::new(format!("=SUM({col}2:{col}{row})")).set_result(n.to_string());
                ws.write_formula_with_format(row, (k + 2) as u16, formula, &bold)?;
            }
        }
        ws.write_string(own.len() as u32 + 3, 1, tr("cf.source_note"))?;
    }

    wb.save(path)?;
    Ok(())
}

// ------------------------------------------------------------------ PDF

/// What the hidden report window prints.
#[derive(Debug, Serialize)]
pub struct PrintPayload {
    pub kind: &'static str,
    pub lang: String,
    pub profile_name: String,
    pub orcid: String,
    pub generated: String,
    pub file: CitationFile,
}

pub fn payload(conn: &Connection, orcid: &str, lang: &str, generated: &str, file: CitationFile) -> Result<PrintPayload> {
    let profile_name = conn
        .query_row("SELECT name FROM snapshots ORDER BY fetched_at DESC, id DESC LIMIT 1", [], |r| r.get(0))
        .optional()?
        .unwrap_or_default();
    Ok(PrintPayload {
        kind: "citation_file",
        lang: lang.to_string(),
        profile_name,
        orcid: orcid.to_string(),
        generated: generated.to_string(),
        file,
    })
}
