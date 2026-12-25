//! Milestones: quiet markers of what the tracked profile has reached (citations, h-index, how many
//! countries cite it, ...). Each one is a (key, tier) pair that is recorded once: a value that
//! later falls back does not take it away, and it is never announced twice.
//!
//! Two sources feed the catalogue. The Scholar ones read the stored snapshots (and may include
//! self-citations). The OpenAlex ones read the stored citing works and leave self-citations out.
//! The first time a source is evaluated for a profile, what it already holds is stored silently
//! (seen, no animation, no notification); only tiers reached afterwards are new.
//!
//! `get_milestone_detail` (see `detail`) explains one milestone: for every tier the citing work or
//! article that completed it, and the list of what the milestone counts.

use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet};

use anyhow::{anyhow, Result};
use chrono::{DateTime, Local, Utc};
use rusqlite::{params, Connection, OptionalExtension};
use serde::{Deserialize, Serialize};

use crate::citers::{self, Kind, Work};
use crate::db;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Source {
    Scholar,
    OpenAlex,
}

impl Source {
    pub fn as_str(self) -> &'static str {
        match self {
            Source::Scholar => "scholar",
            Source::OpenAlex => "openalex",
        }
    }
}

pub struct Def {
    pub key: &'static str,
    pub category: &'static str,
    pub tiers: &'static [i64],
    pub source: Source,
}

const fn def(key: &'static str, category: &'static str, tiers: &'static [i64], source: Source) -> Def {
    Def { key, category, tiers, source }
}

/// An own article counts as "cited" for `cited_articles` from this many citations on.
const CITED_ARTICLE_MIN: i64 = 25;
/// A language / field counts once this many citing works carry it.
const LANGUAGE_MIN_WORKS: usize = 3;
const FIELD_MIN_WORKS: usize = 3;
/// A subfield counts for an article once this many of its citing works carry it.
const SUBFIELD_MIN_WORKS: usize = 2;
/// An article is "enduring" when a work this many years younger cites it.
const ENDURING_YEARS: i32 = 10;
/// The detail list shows at most this many items.
const DETAIL_MAX: usize = 20;
/// After the 2.2.0 renewal the OpenAlex tiers are filled silently until the citing rows were read
/// again (they gain author ids and subfields), but for at most this long.
const RENEWAL_GRACE_DAYS: i64 = 14;

/// The catalogue. The tiers are a draft and are tuned in this one place.
pub const CATALOG: [Def; 27] = [
    // start
    def("first_citation", "start", &[1], Source::Scholar),
    def("independent_first", "start", &[1], Source::OpenAlex),
    // impact (Scholar)
    def("citations", "impact", &[100, 1000, 5000, 15000, 40000], Source::Scholar),
    def("h_index", "impact", &[5, 15, 35, 60, 85], Source::Scholar),
    def("best_paper", "impact", &[50, 250, 1000, 5000], Source::Scholar),
    def("cited_articles", "impact", &[5, 20, 75], Source::Scholar),
    def("yearly_peak", "impact", &[50, 250, 1000, 2500], Source::Scholar),
    // time
    def("citation_streak", "time", &[5, 10, 20, 30], Source::Scholar),
    def("long_lived", "time", &[10, 20, 30], Source::OpenAlex),
    def("enduring_articles", "time", &[5, 20, 50], Source::OpenAlex),
    def("paper_streak", "time", &[5, 10, 20], Source::OpenAlex),
    // reach (OpenAlex, not self-citations)
    def("countries", "reach", &[10, 50, 120], Source::OpenAlex),
    def("paper_countries", "reach", &[10, 40, 100], Source::OpenAlex),
    def("institutions", "reach", &[50, 300, 1500, 5000], Source::OpenAlex),
    def("cross_border", "reach", &[10, 75, 500, 2500], Source::OpenAlex),
    def("languages", "reach", &[3, 8, 20], Source::OpenAlex),
    // fields
    def("fields", "fields", &[5, 15, 22], Source::OpenAlex),
    def("paper_subfields", "fields", &[5, 20, 50], Source::OpenAlex),
    // type of the citing work
    def("cited_in_review", "type", &[3, 15, 75, 500], Source::OpenAlex),
    def("cited_in_book", "type", &[1, 5, 25, 250], Source::OpenAlex),
    def("cited_in_thesis", "type", &[3, 15, 75, 500], Source::OpenAlex),
    def("cited_in_conference", "type", &[3, 15, 75, 500], Source::OpenAlex),
    def("citing_venues", "type", &[50, 500, 2500], Source::OpenAlex),
    // the people and works that cite you
    def("independent_works", "citers", &[50, 400, 2500, 10000], Source::OpenAlex),
    def("citing_authors", "citers", &[250, 1500, 10000, 50000], Source::OpenAlex),
    def("highly_cited_citing", "citers", &[500, 2500, 10000], Source::OpenAlex),
    def("open_access_citing", "citers", &[50, 400, 2500, 10000], Source::OpenAlex),
];

pub fn lookup(key: &str) -> Option<&'static Def> {
    CATALOG.iter().find(|d| d.key == key)
}

fn valid_country(raw: &str) -> Option<String> {
    let t = raw.trim();
    (t.len() == 2 && t.bytes().all(|b| b.is_ascii_alphabetic())).then(|| t.to_ascii_uppercase())
}

// ------------------------------------------------------------------ loading

struct ScholarFacts {
    snapshot_id: i64,
    first_fetched: String,
    n_snapshots: i64,
    cit_all: i64,
    h_all: i64,
}

fn scholar_facts(conn: &Connection, profile_id: &str) -> Result<Option<ScholarFacts>> {
    let latest = conn
        .query_row(
            "SELECT id, cit_all, h_all FROM snapshots WHERE profile_id=?1
             ORDER BY fetched_at DESC, id DESC LIMIT 1",
            [profile_id],
            |r| Ok((r.get::<_, i64>(0)?, r.get::<_, i64>(1)?, r.get::<_, i64>(2)?)),
        )
        .optional()?;
    let Some((snapshot_id, cit_all, h_all)) = latest else {
        return Ok(None);
    };
    let (first_fetched, n_snapshots): (String, i64) = conn.query_row(
        "SELECT MIN(fetched_at), COUNT(*) FROM snapshots WHERE profile_id=?1",
        [profile_id],
        |r| Ok((r.get(0)?, r.get(1)?)),
    )?;
    Ok(Some(ScholarFacts { snapshot_id, first_fetched, n_snapshots, cit_all, h_all }))
}

/// One own article, with its citations in the latest snapshot.
#[derive(Debug, Clone)]
struct ArticleInfo {
    key: String,
    title: String,
    year: Option<i64>,
    url: String,
    citations: Option<i64>,
}

/// Everything a measurement reads, loaded once.
struct Env {
    scholar: Option<ScholarFacts>,
    articles: HashMap<String, ArticleInfo>,
    /// (year, citations) of the latest snapshot, oldest year first.
    histogram: Vec<(i64, i64)>,
    /// The calendar year of `now`: a year before it is completed.
    current_year: i32,
    /// Every distinct citing work (empty when `openalex_loaded` is false).
    works: Vec<Work>,
    /// A scan is running (its works are not read yet).
    scanning: bool,
    openalex_loaded: bool,
}

impl Env {
    fn load(conn: &Connection, profile_id: &str, orcid: &str, now: DateTime<Utc>, wait_for_scan: bool) -> Result<Env> {
        use chrono::Datelike;
        let scholar = scholar_facts(conn, profile_id)?;
        let latest = scholar.as_ref().map(|f| f.snapshot_id).unwrap_or(-1);
        let mut articles = HashMap::new();
        {
            let mut st = conn.prepare(
                "SELECT a.article_key, a.title, a.year, a.url,
                        (SELECT c.citations FROM article_citations c WHERE c.snapshot_id=?1 AND c.article_key=a.article_key)
                 FROM articles a",
            )?;
            let rows = st.query_map([latest], |r| {
                Ok(ArticleInfo {
                    key: r.get(0)?,
                    title: r.get(1)?,
                    year: r.get::<_, Option<i64>>(2)?.filter(|y| *y > 0),
                    url: r.get::<_, Option<String>>(3)?.unwrap_or_default(),
                    citations: r.get(4)?,
                })
            })?;
            for row in rows {
                let a = row?;
                articles.insert(a.key.clone(), a);
            }
        }
        let histogram: Vec<(i64, i64)> = {
            let mut st = conn.prepare("SELECT year, count FROM yearly_citations WHERE snapshot_id=?1 ORDER BY year")?;
            let rows = st.query_map([latest], |r| Ok((r.get::<_, i64>(0)?, r.get::<_, i64>(1)?)))?;
            rows.collect::<rusqlite::Result<Vec<_>>>()?
        };
        // A running scan is still adding citing works: wait for it to finish before reading them
        let scanning: bool = conn.query_row("SELECT EXISTS(SELECT 1 FROM backfill_runs WHERE status='running')", [], |r| r.get(0))?;
        let openalex_loaded = !(wait_for_scan && scanning);
        let works = if openalex_loaded {
            let ctx = citers::Ctx::load(conn, orcid, Local::now().year())?;
            citers::build_works(&citers::load_raws(conn)?, "", &ctx)
        } else {
            Vec::new()
        };
        Ok(Env { scholar, articles, histogram, current_year: now.with_timezone(&Local).year(), works, scanning, openalex_loaded })
    }

    /// The works that do not cite the user's own work (not self-citations), oldest first.
    fn own(&self) -> Vec<&Work> {
        let mut v: Vec<&Work> = self.works.iter().filter(|w| !w.kind.is_self()).collect();
        sort_by_date(&mut v);
        v
    }

    /// The works of authors who are neither the user nor a co-author, oldest first.
    fn independent(&self) -> Vec<&Work> {
        let mut v: Vec<&Work> = self.works.iter().filter(|w| w.kind == Kind::External).collect();
        sort_by_date(&mut v);
        v
    }

    fn article_year(&self, key: &str) -> Option<i32> {
        self.articles.get(key).and_then(|a| a.year).and_then(|y| i32::try_from(y).ok())
    }

    /// Own articles with their latest citation count, most cited first.
    fn cited_articles(&self) -> Vec<&ArticleInfo> {
        let mut v: Vec<&ArticleInfo> = self.articles.values().filter(|a| a.citations.is_some()).collect();
        v.sort_by(|a, b| b.citations.cmp(&a.citations).then_with(|| a.title.cmp(&b.title)).then_with(|| a.key.cmp(&b.key)));
        v
    }

    /// Completed years of the latest histogram (the current year is still running).
    fn completed_years(&self) -> Vec<(i64, i64)> {
        self.histogram.iter().copied().filter(|(y, _)| *y < i64::from(self.current_year)).collect()
    }
}

fn sort_by_date(works: &mut [&Work]) {
    works.sort_by(|a, b| a.start.cmp(&b.start).then_with(|| a.id.cmp(&b.id)));
}

// ------------------------------------------------------------------ measuring

/// One tier that the data reaches, with what is known about when.
#[derive(Debug, Clone, Default)]
struct Reach {
    tier: i64,
    /// OpenAlex: date and precision of the work that completed the tier.
    evidence: Option<(String, String)>,
    /// OpenAlex: the work that completed the tier.
    work_id: Option<String>,
    /// The own article that completed (or holds) the tier, when the milestone is about one article.
    article: Option<String>,
    /// Scholar, silent fill only: when the stored snapshots first showed the tier.
    snapshot_at: Option<String>,
    /// Scholar, silent fill only: the profile's first snapshot already had it.
    before_tracking: bool,
}

#[derive(Debug, Clone, Default)]
struct Measured {
    value: i64,
    reached: Vec<Reach>,
    /// Per-article milestones: the article that holds the value.
    best_article: Option<String>,
}

/// Tiers of a Scholar value, dated by the first stored snapshot that held them (`first_at`).
fn dated_scholar(f: &ScholarFacts, value: i64, tiers: &[i64], first_at: impl Fn(i64) -> Result<Option<String>>) -> Result<Measured> {
    let mut reached = Vec::new();
    for &tier in tiers.iter().filter(|&&t| t <= value) {
        let first = first_at(tier)?;
        let before = first.as_deref() == Some(f.first_fetched.as_str());
        reached.push(Reach { tier, snapshot_at: if before { None } else { first }, before_tracking: before, ..Reach::default() });
    }
    Ok(Measured { value, reached, best_article: None })
}

/// `dated_scholar` for a counter column of `snapshots`.
fn dated_counter(conn: &Connection, profile_id: &str, f: &ScholarFacts, col: &str, value: i64, tiers: &[i64]) -> Result<Measured> {
    // `col` is one of the literals below, never user input
    debug_assert!(matches!(col, "cit_all" | "h_all"));
    dated_scholar(f, value, tiers, |tier| {
        Ok(conn.query_row(
            &format!("SELECT MIN(fetched_at) FROM snapshots WHERE profile_id=?1 AND {col}>=?2"),
            params![profile_id, tier],
            |r| r.get(0),
        )?)
    })
}

/// Tiers of a Scholar value that has no history to date them by.
fn undated_scholar(f: &ScholarFacts, value: i64, tiers: &[i64]) -> Measured {
    Measured {
        value,
        reached: tiers
            .iter()
            .filter(|&&t| t <= value)
            .map(|&tier| Reach { tier, before_tracking: f.n_snapshots <= 1, ..Reach::default() })
            .collect(),
        best_article: None,
    }
}

/// Longest run of consecutive numbers in an ascending list.
fn longest_run(sorted: &[i64]) -> i64 {
    let (mut best, mut run, mut prev) = (0i64, 0i64, None::<i64>);
    for &y in sorted {
        run = if prev == Some(y - 1) { run + 1 } else if prev == Some(y) { run } else { 1 };
        best = best.max(run);
        prev = Some(y);
    }
    best
}

fn measure_scholar(conn: &Connection, profile_id: &str, env: &Env, f: &ScholarFacts, d: &Def) -> Result<Measured> {
    Ok(match d.key {
        "first_citation" | "citations" => dated_counter(conn, profile_id, f, "cit_all", f.cit_all, d.tiers)?,
        "h_index" => dated_counter(conn, profile_id, f, "h_all", f.h_all, d.tiers)?,
        "best_paper" => {
            let top = env.cited_articles().first().and_then(|a| a.citations).unwrap_or(0);
            let mut m = dated_scholar(f, top, d.tiers, |tier| {
                Ok(conn.query_row(
                    "SELECT MIN(s.fetched_at) FROM snapshots s JOIN article_citations c ON c.snapshot_id=s.id
                     WHERE s.profile_id=?1 AND c.citations>=?2",
                    params![profile_id, tier],
                    |r| r.get(0),
                )?)
            })?;
            m.best_article = env.cited_articles().first().map(|a| a.key.clone());
            m
        }
        "cited_articles" => {
            let n = env.articles.values().filter(|a| a.citations.is_some_and(|c| c >= CITED_ARTICLE_MIN)).count();
            undated_scholar(f, n as i64, d.tiers)
        }
        "yearly_peak" => {
            let peak = env.completed_years().iter().map(|(_, c)| *c).max().unwrap_or(0);
            undated_scholar(f, peak, d.tiers)
        }
        "citation_streak" => {
            let years: Vec<i64> = env.completed_years().iter().filter(|(_, c)| *c > 0).map(|(y, _)| *y).collect();
            undated_scholar(f, longest_run(&years), d.tiers)
        }
        _ => Measured::default(),
    })
}

fn evidence_of(w: &Work) -> Option<(String, String)> {
    Some((w.date.clone(), w.precision.clone()))
}

fn reach_by(w: &Work, tier: i64) -> Reach {
    Reach { tier, evidence: evidence_of(w), work_id: Some(w.id.clone()), ..Reach::default() }
}

/// One distinct thing a milestone counts, and the citing work that brought it in.
struct Ev<'a> {
    key: String,
    label: String,
    work: &'a Work,
}

/// Distinct items over the works in date order. An item counts once `min` distinct works carry
/// it; the work that brings it to `min` is its evidence.
fn events<'a>(works: &[&'a Work], min: usize, items: impl Fn(&Work) -> Vec<(String, String)>) -> Vec<Ev<'a>> {
    let mut counts: HashMap<String, usize> = HashMap::new();
    let mut done: HashSet<String> = HashSet::new();
    let mut out = Vec::new();
    for &w in works {
        let mut in_work: HashSet<String> = HashSet::new();
        for (key, label) in items(w) {
            if key.is_empty() || !in_work.insert(key.clone()) {
                continue;
            }
            let c = counts.entry(key.clone()).or_insert(0);
            *c += 1;
            if *c >= min && done.insert(key.clone()) {
                out.push(Ev { key, label, work: w });
            }
        }
    }
    out
}

/// A tier is reached by the work that makes the count touch it; that work's date is the evidence.
fn reach_from_events(evs: &[Ev], tiers: &[i64], article_keys: bool) -> Measured {
    let mut reached = Vec::new();
    for &tier in tiers {
        let Some(i) = usize::try_from(tier - 1).ok().filter(|i| *i < evs.len()) else { break };
        let mut r = reach_by(evs[i].work, tier);
        if article_keys {
            r.article = Some(evs[i].key.clone());
        }
        reached.push(r);
    }
    Measured { value: evs.len() as i64, reached, best_article: None }
}

fn pair(s: String) -> (String, String) {
    (s.clone(), s)
}

fn just_work(w: &Work) -> Vec<(String, String)> {
    vec![pair(w.id.clone())]
}

/// The events of the keys that count distinct things over the works; `None` for the other keys.
fn oa_events<'a>(env: &Env, key: &str, own: &[&'a Work], independent: &[&'a Work]) -> Option<Vec<Ev<'a>>> {
    let countries = |w: &Work| -> Vec<(String, String)> { w.countries.iter().filter_map(|c| valid_country(c)).map(pair).collect() };
    let typed = |w: &Work, f: fn(&Work) -> bool| if f(w) { just_work(w) } else { Vec::new() };
    Some(match key {
        "independent_first" | "independent_works" => events(independent, 1, just_work),
        "countries" => events(own, 1, countries),
        "institutions" => events(own, 1, |w| {
            w.insts
                .iter()
                .filter(|i| !i.key.is_empty())
                .map(|i| (i.key.clone(), if i.name.is_empty() { i.key.clone() } else { i.name.clone() }))
                .collect()
        }),
        "cross_border" => events(own, 1, |w| {
            let distinct: BTreeSet<String> = w.countries.iter().filter_map(|c| valid_country(c)).collect();
            if distinct.len() >= 2 { just_work(w) } else { Vec::new() }
        }),
        "languages" => events(own, LANGUAGE_MIN_WORKS, |w| {
            let l = w.language.trim().to_ascii_lowercase();
            if l.is_empty() { Vec::new() } else { vec![pair(l)] }
        }),
        "fields" => events(own, FIELD_MIN_WORKS, |w| {
            let f = w.field.trim();
            if f.is_empty() { Vec::new() } else { vec![pair(f.to_string())] }
        }),
        "cited_in_review" => events(own, 1, |w| typed(w, |w| w.work_type == "review")),
        "cited_in_book" => events(own, 1, |w| typed(w, |w| matches!(w.work_type.as_str(), "book" | "book-chapter"))),
        "cited_in_thesis" => events(own, 1, |w| typed(w, |w| w.work_type == "dissertation")),
        "cited_in_conference" => events(own, 1, |w| typed(w, |w| w.source_type == "conference")),
        "open_access_citing" => events(own, 1, |w| {
            typed(w, |w| {
                let oa = w.oa.trim();
                !oa.is_empty() && !oa.eq_ignore_ascii_case("closed")
            })
        }),
        "citing_venues" => events(own, 1, |w| {
            let name = w.venue.trim();
            let id = w.source_id.trim();
            if !id.is_empty() {
                vec![(id.to_string(), if name.is_empty() { id.to_string() } else { name.to_string() })]
            } else if !name.is_empty() {
                vec![(name.to_lowercase(), name.to_string())]
            } else {
                Vec::new()
            }
        }),
        "citing_authors" => events(own, 1, |w| {
            w.authors
                .iter()
                .filter_map(|a| {
                    // the OpenAlex author id; the ORCID only when there is none; never the name
                    let key = if !a.id.is_empty() {
                        a.id.clone()
                    } else if !a.orcid.is_empty() {
                        format!("orcid:{}", a.orcid)
                    } else {
                        return None;
                    };
                    let label = if a.name.trim().is_empty() { key.clone() } else { a.name.trim().to_string() };
                    Some((key, label))
                })
                .collect()
        }),
        "enduring_articles" => events(own, 1, |w| {
            w.articles
                .iter()
                .filter(|(k, _)| env.article_year(k).is_some_and(|ay| w.year >= ay + ENDURING_YEARS))
                .map(|(k, t)| (k.clone(), t.clone()))
                .collect()
        }),
        _ => return None,
    })
}

/// Per own article, a score over what its citing works carry; the milestone is the best score and a
/// tier is reached by the work that lifts the best score to it.
fn per_article(
    own: &[&Work],
    tiers: &[i64],
    items: impl Fn(&Work) -> Vec<String>,
    score: impl Fn(&BTreeMap<String, usize>) -> i64,
) -> Measured {
    let mut state: HashMap<String, BTreeMap<String, usize>> = HashMap::new();
    let (mut best, mut best_article, mut next) = (0i64, None::<String>, 0usize);
    let mut reached = Vec::new();
    for &w in own {
        let its: BTreeSet<String> = items(w).into_iter().collect();
        for (akey, _) in &w.articles {
            let m = state.entry(akey.clone()).or_default();
            for it in &its {
                *m.entry(it.clone()).or_insert(0) += 1;
            }
            let s = score(m);
            if s > best {
                best = s;
                best_article = Some(akey.clone());
                while next < tiers.len() && best >= tiers[next] {
                    let mut r = reach_by(w, tiers[next]);
                    r.article = Some(akey.clone());
                    reached.push(r);
                    next += 1;
                }
            }
        }
    }
    Measured { value: best, reached, best_article }
}

fn year_key(w: &Work) -> Vec<String> {
    if w.year > 0 { vec![format!("{:06}", w.year)] } else { Vec::new() }
}

fn run_of_year_keys(m: &BTreeMap<String, usize>) -> i64 {
    let years: Vec<i64> = m.keys().filter_map(|k| k.parse().ok()).collect();
    longest_run(&years)
}

fn subfield_items(w: &Work) -> Vec<String> {
    let s = w.subfield.trim();
    if s.is_empty() { Vec::new() } else { vec![s.to_string()] }
}

fn distinct_countries(w: &Work) -> Vec<String> {
    w.countries.iter().filter_map(|c| valid_country(c)).collect()
}

/// Years between one of your articles and the work that cites it, the largest over the articles it
/// cites; `None` when no cited article has a year.
fn gap_of(env: &Env, w: &Work) -> Option<(i64, String)> {
    w.articles
        .iter()
        .filter_map(|(key, _)| env.article_year(key).map(|a| (i64::from(w.year) - i64::from(a), key.clone())))
        .max_by_key(|(g, _)| *g)
}

fn measure_openalex(env: &Env, d: &Def, own: &[&Work], independent: &[&Work]) -> Measured {
    if let Some(evs) = oa_events(env, d.key, own, independent) {
        return reach_from_events(&evs, d.tiers, d.key == "enduring_articles");
    }
    match d.key {
        "long_lived" => {
            let gap = |w: &Work| gap_of(env, w).map_or(i64::MIN, |g| g.0);
            let value = own.iter().map(|w| gap(w)).max().filter(|&g| g > i64::MIN).unwrap_or(0).max(0);
            let reached = d
                .tiers
                .iter()
                .filter_map(|&tier| own.iter().find(|w| gap(w) >= tier).map(|w| reach_by(w, tier)))
                .collect();
            Measured { value, reached, best_article: None }
        }
        "paper_countries" => per_article(own, d.tiers, distinct_countries, |m| m.len() as i64),
        "paper_subfields" => per_article(own, d.tiers, subfield_items, |m| m.values().filter(|&&n| n >= SUBFIELD_MIN_WORKS).count() as i64),
        "paper_streak" => per_article(own, d.tiers, year_key, run_of_year_keys),
        "highly_cited_citing" => {
            let value = own.iter().filter_map(|w| w.cited_by).max().unwrap_or(0).max(0);
            let reached = d
                .tiers
                .iter()
                .filter_map(|&tier| own.iter().find(|w| w.cited_by.is_some_and(|c| c >= tier)).map(|w| reach_by(w, tier)))
                .collect();
            Measured { value, reached, best_article: None }
        }
        _ => Measured::default(),
    }
}

// ------------------------------------------------------------------ recording

#[derive(Debug, Clone, Serialize, PartialEq, Eq)]
pub struct NewMilestone {
    pub key: String,
    pub tier: i64,
}

/// "Evaluated once for this source" marker. `v2` is the renewed catalogue of 2.2.0.
fn init_key(profile_id: &str, source: Source) -> String {
    format!("milestones_init_v2:{profile_id}:{}", source.as_str())
}

/// Sources (comma-separated) that were evaluated before 2.2.0 and have not been filled with the
/// renewed catalogue yet. While it exists their silent fill is announced by one bell event.
fn renew_key(profile_id: &str) -> String {
    format!("milestones_renew:{profile_id}")
}

/// Set once the renewal event of the profile was recorded.
fn renewed_key(profile_id: &str) -> String {
    format!("milestones_renewed:{profile_id}")
}

/// Time the first citing works were seen while the first scan was still incomplete.
fn first_scan_key(profile_id: &str) -> String {
    format!("milestones_first_scan:{profile_id}")
}

/// True when scans have run but the picture is not complete: an article of the latest snapshot
/// was never looked up, or the last run stopped on the budget or was cancelled.
fn first_scan_unfinished(conn: &Connection) -> Result<bool> {
    Ok(conn.query_row(
        "SELECT EXISTS(SELECT 1 FROM backfill_runs) AND (
           EXISTS(SELECT 1 FROM article_citations c
                  WHERE c.snapshot_id=(SELECT id FROM snapshots ORDER BY fetched_at DESC, id DESC LIMIT 1)
                    AND NOT EXISTS(SELECT 1 FROM article_matches m WHERE m.article_key=c.article_key))
           OR COALESCE((SELECT status IN ('paused_budget','cancelled') FROM backfill_runs ORDER BY id DESC LIMIT 1), 0))",
        [],
        |r| r.get(0),
    )?)
}

/// Time the renewal started: the OpenAlex tiers are filled silently until the citing rows were read again.
fn grace_key(profile_id: &str) -> String {
    format!("milestones_enrich_grace:{profile_id}")
}

/// 2.2.0: the catalogue was renewed. Runs on every open but only does something while the
/// pre-2.2.0 "evaluated" markers exist, so it happens once:
/// - rows of milestones that are gone, or of tiers that do not exist any more, are deleted; rows
///   whose (key, tier) is still in the catalogue keep their dates;
/// - the old markers are replaced by a renewal marker, so the first evaluation with the new
///   catalogue is silent and the profile gets one bell event instead of one per source.
pub fn migrate_v2(conn: &Connection) -> Result<()> {
    let has = |t: &str| -> Result<bool> {
        Ok(conn.query_row("SELECT EXISTS(SELECT 1 FROM sqlite_master WHERE type='table' AND name=?1)", [t], |r| r.get(0))?)
    };
    if !has("milestones")? || !has("app_state")? {
        return Ok(());
    }
    let old: Vec<String> = {
        let mut st = conn.prepare("SELECT key FROM app_state WHERE key LIKE 'milestones\\_init:%' ESCAPE '\\'")?;
        let rows = st.query_map([], |r| r.get::<_, String>(0))?;
        rows.collect::<rusqlite::Result<Vec<_>>>()?
    };
    if old.is_empty() {
        return Ok(());
    }
    let tx = conn.unchecked_transaction()?;
    let stored: Vec<(String, i64)> = {
        let mut st = tx.prepare("SELECT DISTINCT key, tier FROM milestones")?;
        let rows = st.query_map([], |r| Ok((r.get::<_, String>(0)?, r.get::<_, i64>(1)?)))?;
        rows.collect::<rusqlite::Result<Vec<_>>>()?
    };
    for (key, tier) in stored {
        if !lookup(&key).is_some_and(|d| d.tiers.contains(&tier)) {
            tx.execute("DELETE FROM milestones WHERE key=?1 AND tier=?2", params![key, tier])?;
        }
    }
    let mut by_profile: BTreeMap<String, Vec<String>> = BTreeMap::new();
    for key in &old {
        let rest = key.strip_prefix("milestones_init:").unwrap_or(key);
        if let Some((profile, source)) = rest.rsplit_once(':') {
            by_profile.entry(profile.to_string()).or_default().push(source.to_string());
        }
        db::delete_state(&tx, key)?;
    }
    let now = db::ts(Utc::now());
    for (profile, mut sources) in by_profile {
        sources.sort();
        sources.dedup();
        db::set_state(&tx, &renew_key(&profile), &sources.join(","))?;
        if sources.iter().any(|s| s == Source::OpenAlex.as_str()) {
            db::set_state(&tx, &grace_key(&profile), &now)?;
        }
    }
    tx.commit()?;
    Ok(())
}

struct Evaluated {
    fresh: Vec<NewMilestone>,
    values: HashMap<&'static str, i64>,
    /// Events other than one per new tier (the renewal notice).
    extra_events: usize,
}

/// A stored milestone is only dated by the Scholar snapshot when the tier was already there before the app saw it.
fn evaluate(conn: &Connection, profile_id: &str, orcid: &str, now: DateTime<Utc>) -> Result<Evaluated> {
    let tx = conn.unchecked_transaction()?;
    let mut measured: Vec<(&'static Def, Measured)> = Vec::new();

    let env = Env::load(&tx, profile_id, orcid, now, true)?;
    if let Some(f) = &env.scholar {
        for d in CATALOG.iter().filter(|d| d.source == Source::Scholar) {
            measured.push((d, measure_scholar(&tx, profile_id, &env, f, d)?));
        }
    }
    let openalex_present = env.openalex_loaded && !env.works.is_empty();
    if env.openalex_loaded {
        let (own, independent) = (env.own(), env.independent());
        for d in CATALOG.iter().filter(|d| d.source == Source::OpenAlex) {
            measured.push((d, measure_openalex(&env, d, &own, &independent)));
        }
    }
    let scanning = env.scanning;

    let mut values: HashMap<&'static str, i64> = HashMap::new();
    let mut fresh: Vec<NewMilestone> = Vec::new();
    // distinct milestones (cards), not tiers, per source
    let mut silent_n: HashMap<&'static str, HashSet<&'static str>> = HashMap::new();
    let initialized = |s: Source| -> Result<bool> { Ok(db::get_state(&tx, &init_key(profile_id, s))?.is_some()) };
    let scholar_ready = initialized(Source::Scholar)?;
    let openalex_ready = initialized(Source::OpenAlex)?;
    let when = db::ts(now);

    // A first scan that is not complete yet (articles never looked up, or a run that stopped on
    // the budget or by the user) stays part of the silent fill, for at most two weeks.
    let unfinished = first_scan_unfinished(&tx)?;
    let mut first_scan_waiting = false;
    if !openalex_ready && openalex_present && unfinished {
        let key = first_scan_key(profile_id);
        let since = match db::get_state(&tx, &key)?.and_then(|s| db::parse_ts(&s)) {
            Some(t) => t,
            None => {
                db::set_state(&tx, &key, &when)?;
                now
            }
        };
        first_scan_waiting = now - since < chrono::Duration::days(RENEWAL_GRACE_DAYS);
    }

    // After the renewal the stored citing rows lack the author ids and subfields some milestones
    // count; what the second read adds is part of the silent fill, not news.
    let grace_started = db::get_state(&tx, &grace_key(profile_id))?;
    let grace_waiting = match &grace_started {
        Some(at) => {
            let fresh_enough = db::parse_ts(at).is_none_or(|t| now - t < chrono::Duration::days(RENEWAL_GRACE_DAYS));
            fresh_enough && db::unenriched_rows(&tx)? > 0
        }
        None => false,
    };

    // 2.3.0, once: `cited_articles` and `languages` changed their meaning in 2.2.0 but kept
    // their keys, so tiers earned under the older, easier rule survived. This is the only case in
    // which a milestone is taken back.
    let openalex_complete = openalex_present && !scanning && !unfinished && db::unenriched_rows(&tx)? == 0;
    // a tier is never taken back because the user marked a work as their own: wait while such a
    // mark could lower the count
    let marked_self: bool =
        tx.query_row("SELECT EXISTS(SELECT 1 FROM citation_marks WHERE self_override=1)", [], |r| r.get(0))?;
    for (key, ready) in [
        ("cited_articles", env.scholar.is_some()),
        ("languages", openalex_complete && !marked_self),
    ] {
        let guard = format!("milestones_recheck_v230:{profile_id}:{key}");
        if !ready || db::get_state(&tx, &guard)?.is_some() {
            continue;
        }
        if let Some((_, m)) = measured.iter().find(|(d, _)| d.key == key) {
            tx.execute("DELETE FROM milestones WHERE profile_id=?1 AND key=?2 AND tier>?3", params![profile_id, key, m.value])?;
            db::set_state(&tx, &guard, &when)?;
        }
    }

    for (d, m) in &measured {
        values.insert(d.key, m.value);
        let silent = if d.source == Source::Scholar { !scholar_ready } else { !openalex_ready || grace_started.is_some() };
        for r in &m.reached {
            let (date, precision) = r.evidence.clone().unwrap_or_default();
            let added = if silent {
                tx.execute(
                    "INSERT OR IGNORE INTO milestones(profile_id, key, tier, observed_at, evidence_date, evidence_precision, before_tracking, seen)
                     VALUES (?1,?2,?3,?4,?5,?6,?7,1)",
                    params![profile_id, d.key, r.tier, r.snapshot_at, date, precision, r.before_tracking],
                )?
            } else {
                tx.execute(
                    "INSERT OR IGNORE INTO milestones(profile_id, key, tier, observed_at, evidence_date, evidence_precision, before_tracking, seen)
                     VALUES (?1,?2,?3,?4,?5,?6,0,0)",
                    params![profile_id, d.key, r.tier, when, date, precision],
                )?
            };
            if added == 0 {
                continue;
            }
            if silent {
                silent_n.entry(d.source.as_str()).or_default().insert(d.key);
            } else {
                fresh.push(NewMilestone { key: d.key.to_string(), tier: r.tier });
                db::record_event(
                    &tx,
                    now,
                    "milestone",
                    &format!("{profile_id}:{}:{}", d.key, r.tier),
                    &serde_json::json!({ "key": d.key, "tier": r.tier }),
                )?;
            }
        }
    }
    // the silent window after the renewal ends with the pass that saw every citing row read again
    if grace_started.is_some() && env.openalex_loaded && !grace_waiting {
        db::delete_state(&tx, &grace_key(profile_id))?;
    }

    // sources that were evaluated before 2.2.0: their silent fill is told by one event, below
    let mut renewing: Vec<String> = db::get_state(&tx, &renew_key(profile_id))?
        .map(|s| s.split(',').filter(|x| !x.is_empty()).map(str::to_string).collect())
        .unwrap_or_default();
    let renewing_before = renewing.clone();

    // the silent fill is done once per source; OpenAlex waits until there is at least one citing work
    for (source, ready, can) in [
        (Source::Scholar, scholar_ready, env.scholar.is_some()),
        (Source::OpenAlex, openalex_ready, !scanning && openalex_present && !first_scan_waiting),
    ] {
        if ready || !can {
            continue;
        }
        db::set_state(&tx, &init_key(profile_id, source), &db::ts(now))?;
        if renewing.iter().any(|s| s == source.as_str()) {
            renewing.retain(|s| s != source.as_str());
            continue;
        }
        // OpenAlex tiers may have been filled over several passes while the first scan ran
        let n = match source {
            Source::OpenAlex => {
                let mut st = tx.prepare("SELECT DISTINCT key FROM milestones WHERE profile_id=?1")?;
                let keys = st.query_map([profile_id], |r| r.get::<_, String>(0))?.collect::<rusqlite::Result<Vec<_>>>()?;
                keys.iter().filter(|k| lookup(k).is_some_and(|d| d.source == source)).count()
            }
            Source::Scholar => silent_n.get(source.as_str()).map_or(0, |k| k.len()),
        };
        if n > 0 {
            db::record_event(
                &tx,
                now,
                "milestone_initial",
                &format!("{profile_id}:{}", source.as_str()),
                &serde_json::json!({ "n": n }),
            )?;
        }
    }

    // one bell event for the whole renewal, once every source that was evaluated before is filled
    let mut extra_events = 0;
    if !renewing_before.is_empty() {
        if renewing.is_empty() {
            let count: i64 = tx.query_row("SELECT COUNT(*) FROM milestones WHERE profile_id=?1", [profile_id], |r| r.get(0))?;
            if db::get_state(&tx, &renewed_key(profile_id))?.is_none()
                && db::record_event(&tx, now, "milestones_renewed", profile_id, &serde_json::json!({ "count": count }))?
            {
                extra_events = 1;
            }
            db::set_state(&tx, &renewed_key(profile_id), &db::ts(now))?;
            db::delete_state(&tx, &renew_key(profile_id))?;
        } else if renewing != renewing_before {
            db::set_state(&tx, &renew_key(profile_id), &renewing.join(","))?;
        }
    }
    tx.commit()?;
    Ok(Evaluated { fresh, values, extra_events })
}

/// Measures every milestone and stores the tiers reached. Returns the ones that are new (not the
/// silently filled past). Idempotent: a second call with the same data returns nothing.
#[cfg(test)]
pub fn evaluate_and_record(conn: &Connection, profile_id: &str, orcid: &str, now: DateTime<Utc>) -> Result<Vec<NewMilestone>> {
    evaluate(conn, profile_id, orcid, now).map(|e| e.fresh)
}

/// Runs the evaluation where a failure must not stop anything. Returns how many events it
/// stored (new tiers, and the renewal notice), so the caller can tell the window.
pub fn evaluate_quietly(conn: &Connection, profile_id: &str, orcid: &str) -> usize {
    match evaluate(conn, profile_id, orcid, Utc::now()) {
        Ok(e) => e.fresh.len() + e.extra_events,
        Err(e) => {
            eprintln!("milestones not evaluated: {e:#}");
            0
        }
    }
}

// ------------------------------------------------------------------ reading

#[derive(Debug, Clone, Serialize, PartialEq)]
pub struct Item {
    pub key: String,
    pub category: String,
    pub tier: i64,
    /// All tiers of the milestone (for the dots).
    pub tiers: Vec<i64>,
    /// The current value (what the data shows now; it can be below `tier` after a correction).
    pub value: i64,
    pub observed_at: Option<String>,
    pub evidence_date: String,
    pub evidence_precision: String,
    pub before_tracking: bool,
    pub seen: bool,
    pub source: String,
    /// Day (`YYYY-MM-DD`) the cards are ordered by: when the app saw it, else the evidence date.
    pub sort_day: String,
}

#[derive(Debug, Clone, Serialize, PartialEq)]
pub struct State {
    /// The highest tier of each milestone that was reached.
    pub items: Vec<Item>,
    /// Every tier not yet shown, oldest first.
    pub pending: Vec<Item>,
    /// New events this call recorded (stored already); not sent to the window.
    #[serde(skip)]
    pub fresh: usize,
}

#[derive(Debug, Clone, Deserialize)]
pub struct MilestoneRef {
    pub key: String,
    pub tier: i64,
}

fn day_of(date: &str) -> String {
    let d = date.trim();
    match d.len() {
        0..=3 => String::new(),
        4 => format!("{d}-01-01"),
        5..=7 => format!("{}-01", &d[..d.len().min(7)]),
        _ => d.chars().take(10).collect(),
    }
}

/// Stored milestones of the profile (evaluated first), highest tier per key plus the unseen ones.
pub fn state(conn: &Connection, profile_id: &str, orcid: &str, now: DateTime<Utc>) -> Result<State> {
    let (fresh, values) = match evaluate(conn, profile_id, orcid, now) {
        Ok(done) => (done.fresh.len() + done.extra_events, done.values),
        Err(e) => {
            eprintln!("milestones not evaluated: {e:#}");
            (0, HashMap::new())
        }
    };
    let mut st = conn.prepare(
        "SELECT key, tier, observed_at, evidence_date, evidence_precision, before_tracking, seen
         FROM milestones WHERE profile_id=?1 ORDER BY key, tier",
    )?;
    let rows = st
        .query_map([profile_id], |r| {
            Ok((
                r.get::<_, String>(0)?,
                r.get::<_, i64>(1)?,
                r.get::<_, Option<String>>(2)?,
                r.get::<_, String>(3)?,
                r.get::<_, String>(4)?,
                r.get::<_, i64>(5)? != 0,
                r.get::<_, i64>(6)? != 0,
            ))
        })?
        .collect::<rusqlite::Result<Vec<_>>>()?;
    let mut all: Vec<Item> = Vec::new();
    for (key, tier, observed_at, evidence_date, evidence_precision, before_tracking, seen) in rows {
        let Some(d) = lookup(&key) else { continue };
        let sort_day = match &observed_at {
            Some(o) => day_of(o),
            None => day_of(&evidence_date),
        };
        all.push(Item {
            key: key.clone(),
            category: d.category.to_string(),
            tier,
            tiers: d.tiers.to_vec(),
            value: values.get(d.key).copied().unwrap_or(tier),
            observed_at,
            evidence_date,
            evidence_precision,
            before_tracking,
            seen,
            source: d.source.as_str().to_string(),
            sort_day,
        });
    }
    let mut pending: Vec<Item> = all.iter().filter(|i| !i.seen).cloned().collect();
    pending.sort_by(|a, b| a.observed_at.cmp(&b.observed_at).then(a.tier.cmp(&b.tier)).then(a.key.cmp(&b.key)));
    let mut items: Vec<Item> = Vec::new();
    for it in all {
        match items.last_mut() {
            Some(last) if last.key == it.key => *last = it, // rows come in tier order
            _ => items.push(it),
        }
    }
    // catalogue order
    items.sort_by_key(|i| CATALOG.iter().position(|d| d.key == i.key).unwrap_or(usize::MAX));
    Ok(State { items, pending, fresh })
}

/// Marks the given (key, tier) pairs as shown.
pub fn mark_seen(conn: &Connection, profile_id: &str, refs: &[MilestoneRef]) -> Result<()> {
    let tx = conn.unchecked_transaction()?;
    {
        let mut stmt = tx.prepare("UPDATE milestones SET seen=1 WHERE profile_id=?1 AND key=?2 AND tier=?3")?;
        for r in refs {
            stmt.execute(params![profile_id, r.key, r.tier])?;
        }
    }
    tx.commit()?;
    Ok(())
}

// ------------------------------------------------------------------ detail

/// One of the user's own articles.
#[derive(Debug, Clone, Serialize, PartialEq)]
pub struct ArticleRef {
    /// The article key of the database.
    pub key: String,
    pub title: String,
    pub year: Option<i64>,
    /// Citations in the latest snapshot.
    pub citations: Option<i64>,
    pub url: String,
}

/// One citing work.
#[derive(Debug, Clone, Serialize, PartialEq)]
pub struct WorkRef {
    /// OpenAlex work id (`W...`).
    pub id: String,
    pub title: String,
    pub venue: String,
    pub year: i32,
    pub date: String,
    pub doi: String,
    /// Where a click goes: the DOI, else the OpenAlex page.
    pub url: String,
    pub countries: Vec<String>,
    /// Which of the user's articles it cites.
    pub articles: Vec<ArticleRef>,
}

#[derive(Debug, Clone, Serialize, PartialEq)]
pub struct DetailItem {
    /// Country code, institution, language code, field, subfield, venue, author name, year, ...
    pub label: Option<String>,
    pub work: Option<WorkRef>,
    pub article: Option<ArticleRef>,
    pub metric: Option<i64>,
}

#[derive(Debug, Clone, Serialize, PartialEq)]
pub struct DetailTier {
    pub tier: i64,
    pub reached: bool,
    pub date: Option<String>,
    /// `day`, `month` or `year`.
    pub precision: Option<String>,
    pub before_tracking: bool,
    /// The citing work that completed the tier (OpenAlex milestones).
    pub work: Option<WorkRef>,
    pub article: Option<ArticleRef>,
}

#[derive(Debug, Clone, Serialize, PartialEq)]
pub struct Detail {
    pub key: String,
    pub category: String,
    pub source: String,
    pub value: i64,
    pub tiers: Vec<DetailTier>,
    /// At most 20 of what the milestone counts.
    pub items: Vec<DetailItem>,
    /// How many there are in all.
    pub total_items: usize,
    /// An i18n key for a remark the window shows under the list.
    pub note: Option<String>,
}

fn article_ref(env: &Env, key: &str) -> Option<ArticleRef> {
    env.articles.get(key).map(|a| ArticleRef {
        key: a.key.clone(),
        title: a.title.clone(),
        year: a.year,
        citations: a.citations,
        url: a.url.clone(),
    })
}

fn work_ref(env: &Env, w: &Work) -> WorkRef {
    let url = db::work_url(&w.doi, &w.id);
    WorkRef {
        id: w.id.clone(),
        title: w.title.clone(),
        venue: w.venue.clone(),
        year: w.year,
        date: w.date.clone(),
        doi: w.doi.clone(),
        url,
        countries: w.countries.iter().filter_map(|c| valid_country(c)).collect::<BTreeSet<_>>().into_iter().collect(),
        articles: w
            .articles
            .iter()
            .map(|(k, t)| {
                article_ref(env, k).unwrap_or_else(|| ArticleRef { key: k.clone(), title: t.clone(), year: None, citations: None, url: String::new() })
            })
            .collect(),
    }
}

fn find_work<'a>(env: &'a Env, id: &str) -> Option<&'a Work> {
    env.works.iter().find(|w| w.id == id)
}

fn item_of_work(env: &Env, w: &Work, label: Option<String>, metric: Option<i64>) -> DetailItem {
    DetailItem { label, work: Some(work_ref(env, w)), article: None, metric }
}

/// What milestone `key` of the profile is built from: for every tier the citing work or article that
/// completed it, and the list of what it counts. Reads the stored milestones for the tier dates.
pub fn detail(conn: &Connection, profile_id: &str, orcid: &str, key: &str, now: DateTime<Utc>) -> Result<Detail> {
    let d = lookup(key).ok_or_else(|| anyhow!("unknown milestone: {key}"))?;
    let env = Env::load(conn, profile_id, orcid, now, false)?;
    let (own, independent) = (env.own(), env.independent());
    let measured = match d.source {
        Source::Scholar => match &env.scholar {
            Some(f) => measure_scholar(conn, profile_id, &env, f, d)?,
            None => Measured::default(),
        },
        Source::OpenAlex => measure_openalex(&env, d, &own, &independent),
    };

    type Stored = (Option<String>, String, String, bool);
    let mut stored: HashMap<i64, Stored> = HashMap::new();
    {
        let mut st = conn.prepare(
            "SELECT tier, observed_at, evidence_date, evidence_precision, before_tracking FROM milestones WHERE profile_id=?1 AND key=?2",
        )?;
        let rows = st.query_map(params![profile_id, key], |r| {
            Ok((r.get::<_, i64>(0)?, (r.get::<_, Option<String>>(1)?, r.get::<_, String>(2)?, r.get::<_, String>(3)?, r.get::<_, i64>(4)? != 0)))
        })?;
        for row in rows {
            let (tier, s) = row?;
            stored.insert(tier, s);
        }
    }
    let tiers = d
        .tiers
        .iter()
        .map(|&tier| {
            let row = stored.get(&tier);
            let live = measured.reached.iter().find(|r| r.tier == tier);
            let (date, precision) = match row {
                Some((_, evidence_date, precision, _)) if !evidence_date.is_empty() => {
                    (Some(evidence_date.clone()), Some(if precision.is_empty() { "day".to_string() } else { precision.clone() }))
                }
                Some((Some(observed), ..)) => (Some(day_of(observed)), Some("day".to_string())),
                _ => (None, None),
            };
            // the first citation shows the first work of someone else that the app knows, whatever Scholar counted
            let work = if key == "first_citation" {
                own.first().map(|w| work_ref(&env, w))
            } else {
                live.and_then(|r| r.work_id.as_deref()).and_then(|id| find_work(&env, id)).map(|w| work_ref(&env, w))
            };
            let article = match (key, live) {
                ("best_paper", _) => measured
                    .best_article
                    .as_deref()
                    .and_then(|k| article_ref(&env, k))
                    .filter(|a| a.citations.is_some_and(|c| c >= tier)),
                (_, Some(r)) => r.article.as_deref().and_then(|k| article_ref(&env, k)),
                _ => None,
            };
            DetailTier {
                tier,
                reached: row.is_some(),
                date,
                precision,
                before_tracking: row.is_some_and(|s| s.3),
                work: if row.is_some() { work } else { None },
                article: if row.is_some() { article } else { None },
            }
        })
        .collect();

    let (items, total_items, note) = detail_items(&env, d, &measured, &own, &independent);
    Ok(Detail {
        key: d.key.to_string(),
        category: d.category.to_string(),
        source: d.source.as_str().to_string(),
        value: measured.value,
        tiers,
        items,
        total_items,
        note,
    })
}

fn detail_items(env: &Env, d: &Def, m: &Measured, own: &[&Work], independent: &[&Work]) -> (Vec<DetailItem>, usize, Option<String>) {
    const NO_CITER: &str = "ms.note.scholar_no_citer";
    // the labelled lists: one item per distinct label, with the first work that brought it
    let labelled = |evs: Vec<Ev>, article: Option<&ArticleRef>| -> (Vec<DetailItem>, usize) {
        let total = evs.len();
        let items = evs
            .iter()
            .take(DETAIL_MAX)
            .map(|e| DetailItem { label: Some(e.label.clone()), work: Some(work_ref(env, e.work)), article: article.cloned(), metric: None })
            .collect();
        (items, total)
    };
    let article_list = |list: Vec<&ArticleInfo>| -> (Vec<DetailItem>, usize) {
        let total = list.len();
        let items = list
            .into_iter()
            .take(DETAIL_MAX)
            .map(|a| DetailItem { label: None, work: None, article: article_ref(env, &a.key), metric: a.citations })
            .collect();
        (items, total)
    };
    let year_item = |(y, c): (i64, i64)| DetailItem { label: Some(y.to_string()), work: None, article: None, metric: Some(c) };

    match d.key {
        "first_citation" => {
            let items: Vec<DetailItem> = own.first().map(|w| item_of_work(env, w, None, None)).into_iter().collect();
            let n = items.len();
            (items, n, None)
        }
        "independent_first" => {
            let items: Vec<DetailItem> = independent.first().map(|w| item_of_work(env, w, None, None)).into_iter().collect();
            let n = items.len();
            (items, n, None)
        }
        "citations" | "h_index" => {
            let (items, total) = article_list(env.cited_articles());
            (items, total, Some(NO_CITER.to_string()))
        }
        "best_paper" => {
            let (items, total) = article_list(env.cited_articles());
            (items, total, None)
        }
        "cited_articles" => {
            let (items, total) = article_list(env.cited_articles().into_iter().filter(|a| a.citations.is_some_and(|c| c >= CITED_ARTICLE_MIN)).collect());
            (items, total, None)
        }
        "yearly_peak" => {
            let mut years = env.completed_years();
            years.sort_by(|a, b| b.1.cmp(&a.1).then(a.0.cmp(&b.0)));
            let total = years.len();
            (years.into_iter().take(DETAIL_MAX).map(year_item).collect(), total, None)
        }
        "citation_streak" => {
            let years = env.completed_years();
            let total = years.len();
            let skip = total.saturating_sub(DETAIL_MAX);
            (years.into_iter().skip(skip).map(year_item).collect(), total, None)
        }
        "long_lived" => {
            let mut v: Vec<(i64, &Work, String)> = own
                .iter()
                .filter_map(|w| gap_of(env, w).filter(|(g, _)| *g >= 1).map(|(g, k)| (g, *w, k)))
                .collect();
            v.sort_by(|a, b| b.0.cmp(&a.0).then_with(|| a.1.start.cmp(&b.1.start)).then_with(|| a.1.id.cmp(&b.1.id)));
            let total = v.len();
            let items = v
                .into_iter()
                .take(DETAIL_MAX)
                .map(|(g, w, k)| DetailItem { label: None, work: Some(work_ref(env, w)), article: article_ref(env, &k), metric: Some(g) })
                .collect();
            (items, total, None)
        }
        "highly_cited_citing" => {
            let mut v: Vec<&Work> = own.iter().copied().filter(|w| w.cited_by.is_some_and(|c| c > 0)).collect();
            v.sort_by(|a, b| b.cited_by.cmp(&a.cited_by).then_with(|| a.start.cmp(&b.start)).then_with(|| a.id.cmp(&b.id)));
            let total = v.len();
            (v.into_iter().take(DETAIL_MAX).map(|w| item_of_work(env, w, None, w.cited_by)).collect(), total, None)
        }
        "paper_countries" | "paper_subfields" | "paper_streak" => {
            let Some(akey) = m.best_article.as_deref() else { return (Vec::new(), 0, None) };
            let article = article_ref(env, akey);
            let of_article: Vec<&Work> = own.iter().copied().filter(|w| w.articles.iter().any(|(k, _)| k == akey)).collect();
            let evs = match d.key {
                "paper_countries" => events(&of_article, 1, |w| distinct_countries(w).into_iter().map(pair).collect()),
                "paper_subfields" => events(&of_article, SUBFIELD_MIN_WORKS, |w| subfield_items(w).into_iter().map(pair).collect()),
                _ => events(&of_article, 1, |w| year_key(w).into_iter().map(|k| (k.clone(), k.trim_start_matches('0').to_string())).collect()),
            };
            let (items, total) = labelled(evs, article.as_ref());
            (items, total, None)
        }
        key => {
            let evs = oa_events(env, key, own, independent).unwrap_or_default();
            if matches!(key, "countries" | "institutions" | "languages" | "fields" | "citing_venues" | "citing_authors") {
                let (items, total) = labelled(evs, None);
                (items, total, None)
            } else {
                // lists of works (or, for enduring articles, of articles with the work that proves it)
                let total = evs.len();
                let items = evs
                    .iter()
                    .take(DETAIL_MAX)
                    .map(|e| DetailItem {
                        label: None,
                        work: Some(work_ref(env, e.work)),
                        article: if key == "enduring_articles" { article_ref(env, &e.key) } else { None },
                        metric: None,
                    })
                    .collect();
                (items, total, None)
            }
        }
    }
}

// ------------------------------------------------------------------ tests

#[cfg(test)]
mod tests {
    use super::*;
    use chrono::Duration;

    const ME: &str = "0000-0002-1825-0097";

    fn t(s: &str) -> DateTime<Utc> {
        db::parse_ts(s).expect("ts")
    }

    fn temp_db(tag: &str) -> (std::path::PathBuf, Connection) {
        let dir = std::env::temp_dir().join(format!("sct-milestones-{tag}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).expect("dir");
        let c = db::open(&db::db_path_in(&dir)).expect("open");
        (dir, c)
    }

    /// A snapshot with the given counters. Article `k1` (2018) has `cit` citations, `k2` (2020) one.
    fn snap(conn: &Connection, at: &str, cit: i64, h: i64, i10: i64) -> i64 {
        conn.execute(
            "INSERT INTO snapshots(fetched_at, profile_id, name, cit_all, cit_since, h_all, h_since, i10_all, i10_since, since_year)
             VALUES (?1,'P','Ada Example',?2,?2,?3,?3,?4,?4,2021)",
            params![at, cit, h, i10],
        )
        .expect("snapshot");
        let id = conn.last_insert_rowid();
        conn.execute_batch(
            "INSERT OR IGNORE INTO articles(article_key, title, authors, year, first_seen, last_seen)
               VALUES ('k1','Article one','Ada Example, C Sample',2018,'2026-01-01T00:00:00Z','2026-01-01T00:00:00Z'),
                      ('k2','Article two','Ada Example',2020,'2026-01-01T00:00:00Z','2026-01-01T00:00:00Z');",
        )
        .expect("articles");
        conn.execute("INSERT INTO article_citations(snapshot_id, article_key, citations) VALUES (?1,'k1',?2)", params![id, cit])
            .expect("c1");
        conn.execute("INSERT INTO article_citations(snapshot_id, article_key, citations) VALUES (?1,'k2',?2)", params![id, i64::from(cit > 0)])
            .expect("c2");
        conn.execute("INSERT INTO yearly_citations(snapshot_id, year, count) VALUES (?1,2025,?2)", params![id, cit.min(4)])
            .expect("y");
        id
    }

    /// A snapshot with chosen citations per article (articles are created, 2019) and a yearly histogram.
    fn snap_with(conn: &Connection, at: &str, cit: i64, arts: &[(&str, i64)], hist: &[(i64, i64)]) -> i64 {
        conn.execute(
            "INSERT INTO snapshots(fetched_at, profile_id, name, cit_all, cit_since, h_all, h_since, i10_all, i10_since, since_year)
             VALUES (?1,'P','Ada Example',?2,?2,1,1,0,0,2021)",
            params![at, cit],
        )
        .expect("snapshot");
        let id = conn.last_insert_rowid();
        for (k, c) in arts {
            conn.execute(
                "INSERT OR IGNORE INTO articles(article_key, title, authors, year, first_seen, last_seen)
                 VALUES (?1,?2,'Ada Example',2019,'2026-01-01T00:00:00Z','2026-01-01T00:00:00Z')",
                params![k, format!("Article {k}")],
            )
            .expect("article");
            conn.execute("INSERT INTO article_citations(snapshot_id, article_key, citations) VALUES (?1,?2,?3)", params![id, k, c])
                .expect("citations");
        }
        for (y, c) in hist {
            conn.execute("INSERT INTO yearly_citations(snapshot_id, year, count) VALUES (?1,?2,?3)", params![id, y, c]).expect("year");
        }
        id
    }

    #[derive(Default)]
    struct Row<'a> {
        id: &'a str,
        article: &'a str,
        date: &'a str,
        precision: &'a str,
        countries: &'a str,
        institutions: &'a str,
        authorships: &'a str,
        field: &'a str,
        subfield: &'a str,
        domain: &'a str,
        work_type: &'a str,
        language: &'a str,
        venue: &'a str,
        source_id: &'a str,
        source_type: &'a str,
        oa: &'a str,
        cited_by: Option<i64>,
    }

    fn citing(conn: &Connection, r: Row) {
        conn.execute(
            "INSERT INTO backfill_citations(article_key, source, citing_id, citing_title, citing_date, date_precision,
                countries, institutions, authorships, topic_field, topic_subfield, topic_domain, work_type, language,
                venue, source_id, source_type, oa_status, cited_by, enriched)
             VALUES (?1,'openalex',?2,'Citing work',?3,?4,?5,?6,?7,?8,?9,?10,?11,?12,?13,?14,?15,?16,?17,1)",
            params![
                r.article,
                r.id,
                r.date,
                if r.precision.is_empty() { "day" } else { r.precision },
                r.countries,
                r.institutions,
                r.authorships,
                r.field,
                r.subfield,
                r.domain,
                r.work_type,
                r.language,
                r.venue,
                r.source_id,
                r.source_type,
                r.oa,
                r.cited_by
            ],
        )
        .expect("citing row");
    }

    fn other_author() -> &'static str {
        r#"[{"n":"Bo Different","o":"","i":[]}]"#
    }

    fn rows(conn: &Connection) -> Vec<(String, i64, bool, Option<String>)> {
        let mut st = conn
            .prepare("SELECT key, tier, seen, observed_at FROM milestones ORDER BY key, tier")
            .expect("prepare");
        st.query_map([], |r| Ok((r.get(0)?, r.get(1)?, r.get::<_, i64>(2)? != 0, r.get(3)?)))
            .expect("query")
            .collect::<rusqlite::Result<Vec<_>>>()
            .expect("rows")
    }

    fn has(conn: &Connection, key: &str, tier: i64) -> bool {
        rows(conn).iter().any(|(k, t, _, _)| k == key && *t == tier)
    }

    fn event_kinds(conn: &Connection) -> Vec<String> {
        db::list_events(conn).expect("events").into_iter().map(|e| e.kind).collect()
    }

    fn evidence(conn: &Connection, key: &str, tier: i64) -> String {
        conn.query_row("SELECT evidence_date FROM milestones WHERE key=?1 AND tier=?2", params![key, tier], |r| r.get(0))
            .unwrap_or_else(|e| panic!("{key} {tier}: {e}"))
    }

    const NOW: &str = "2026-03-02T00:00:00Z";

    fn reach_db(tag: &str) -> (std::path::PathBuf, Connection) {
        let (dir, conn) = temp_db(tag);
        snap(&conn, "2026-03-01T10:00:00Z", 3, 1, 0);
        (dir, conn)
    }

    fn value_of(conn: &Connection, key: &str) -> i64 {
        let e = evaluate(conn, "P", ME, t("2026-12-01T00:00:00Z")).expect("evaluate");
        e.values.get(key).copied().unwrap_or(-1)
    }

    fn done(dir: &std::path::Path) {
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn catalogue_is_consistent() {
        assert_eq!(CATALOG.len(), 27);
        for d in &CATALOG {
            assert!(!d.tiers.is_empty() && d.tiers.len() <= 5 && d.tiers.windows(2).all(|w| w[0] < w[1]), "{}", d.key);
            assert!(["start", "impact", "time", "reach", "fields", "type", "citers"].contains(&d.category), "{}", d.key);
        }
        let mut keys: Vec<&str> = CATALOG.iter().map(|d| d.key).collect();
        keys.sort_unstable();
        keys.dedup();
        assert_eq!(keys.len(), 27);
        for gone in ["i10_index", "continents", "domains", "distinct_years", "early_echo", "top_ojp"] {
            assert!(lookup(gone).is_none(), "{gone}");
        }
        // the Scholar ones are the impact ones plus the Scholar part of start / time
        for d in CATALOG.iter().filter(|d| d.category == "impact") {
            assert_eq!(d.source, Source::Scholar, "{}", d.key);
        }
    }

    #[test]
    fn the_first_evaluation_fills_the_past_silently() {
        let (dir, conn) = temp_db("silent");
        snap(&conn, "2026-03-01T10:00:00Z", 120, 3, 1);
        citing(&conn, Row { id: "W1", article: "k1", date: "2024-05-01", countries: "DE,FR,TR,US,BR,JP,IN,CN,KR,AU", authorships: other_author(), ..Row::default() });
        let fresh = evaluate_and_record(&conn, "P", ME, t(NOW)).expect("evaluate");
        assert!(fresh.is_empty(), "the past is not announced");
        assert!(has(&conn, "citations", 100) && has(&conn, "first_citation", 1) && has(&conn, "countries", 10) && has(&conn, "best_paper", 50));
        assert!(rows(&conn).iter().all(|(_, _, seen, _)| *seen), "everything is seen");
        assert_eq!(db::unread_events(&conn).expect("n"), 2, "one summary per source");
        assert_eq!(event_kinds(&conn), ["milestone_initial", "milestone_initial"]);
        let n: i64 = conn
            .query_row("SELECT COUNT(*) FROM milestones WHERE before_tracking=1", [], |r| r.get(0))
            .expect("count");
        assert!(n >= 3, "citations, first_citation and best_paper were there from the first snapshot: {n}");
        assert!(db::get_state(&conn, "milestones_init_v2:P:scholar").expect("s").is_some());
        assert!(db::get_state(&conn, "milestones_init_v2:P:openalex").expect("s").is_some());
        done(&dir);
    }

    #[test]
    fn a_later_tier_is_one_event_and_a_second_run_adds_nothing() {
        let (dir, conn) = temp_db("later");
        snap(&conn, "2026-03-01T10:00:00Z", 8, 3, 0);
        assert!(evaluate_and_record(&conn, "P", ME, t("2026-03-01T11:00:00Z")).expect("first").is_empty());
        assert!(rows(&conn).iter().all(|(k, _, _, _)| k == "first_citation"));

        snap(&conn, "2026-04-01T10:00:00Z", 300, 6, 2);
        let now = t("2026-04-01T10:05:00Z");
        let fresh = evaluate_and_record(&conn, "P", ME, now).expect("second");
        let got: Vec<(String, i64)> = fresh.iter().map(|m| (m.key.clone(), m.tier)).collect();
        for want in [("citations", 100), ("h_index", 5), ("best_paper", 50), ("best_paper", 250)] {
            assert!(got.contains(&(want.0.to_string(), want.1)), "{want:?} in {got:?}");
        }
        let (seen, observed): (i64, String) = conn
            .query_row("SELECT seen, observed_at FROM milestones WHERE key='citations' AND tier=100", [], |r| Ok((r.get(0)?, r.get(1)?)))
            .expect("row");
        assert_eq!((seen, observed.as_str()), (0, "2026-04-01T10:05:00Z"));
        assert_eq!(db::list_events(&conn).expect("events").iter().filter(|e| e.kind == "milestone").count(), fresh.len());
        let ev = db::list_events(&conn).expect("events").into_iter().find(|e| e.kind == "milestone" && e.data["key"] == "citations").expect("event");
        assert_eq!(ev.data["tier"], 100);

        let again = evaluate_and_record(&conn, "P", ME, now + Duration::minutes(5)).expect("third");
        assert!(again.is_empty(), "idempotent");
        assert_eq!(db::list_events(&conn).expect("events").iter().filter(|e| e.kind == "milestone").count(), fresh.len());
        done(&dir);
    }

    #[test]
    fn scholar_tiers_found_in_older_snapshots_take_their_date() {
        let (dir, conn) = temp_db("dates");
        snap(&conn, "2026-01-01T10:00:00Z", 60, 2, 0);
        snap(&conn, "2026-02-01T10:00:00Z", 300, 3, 1);
        snap(&conn, "2026-03-01T10:00:00Z", 320, 3, 1);
        evaluate_and_record(&conn, "P", ME, t(NOW)).expect("evaluate");
        let row = |key: &str, tier: i64| -> (Option<String>, i64, i64) {
            conn.query_row("SELECT observed_at, before_tracking, seen FROM milestones WHERE key=?1 AND tier=?2", params![key, tier], |r| {
                Ok((r.get(0)?, r.get(1)?, r.get(2)?))
            })
            .expect("row")
        };
        assert_eq!(row("citations", 100), (Some("2026-02-01T10:00:00Z".into()), 0, 1));
        assert_eq!(row("best_paper", 250), (Some("2026-02-01T10:00:00Z".into()), 0, 1), "first snapshot in which an article had 250");
        assert_eq!(row("best_paper", 50), (None, 1, 1), "the first snapshot already had it");
        assert_eq!(row("first_citation", 1), (None, 1, 1));
        done(&dir);
    }

    #[test]
    fn a_value_that_falls_back_takes_nothing_away_and_announces_nothing() {
        let (dir, conn) = temp_db("noundo");
        snap(&conn, "2026-03-01T10:00:00Z", 3, 1, 0);
        evaluate_and_record(&conn, "P", ME, t("2026-03-01T11:00:00Z")).expect("baseline");
        snap(&conn, "2026-04-01T10:00:00Z", 120, 5, 1);
        assert!(!evaluate_and_record(&conn, "P", ME, t("2026-04-01T11:00:00Z")).expect("up").is_empty());
        snap(&conn, "2026-05-01T10:00:00Z", 90, 4, 1);
        assert!(evaluate_and_record(&conn, "P", ME, t("2026-05-01T11:00:00Z")).expect("down").is_empty());
        assert!(has(&conn, "citations", 100) && has(&conn, "h_index", 5));
        snap(&conn, "2026-06-01T10:00:00Z", 130, 5, 1);
        assert!(evaluate_and_record(&conn, "P", ME, t("2026-06-01T11:00:00Z")).expect("up again").is_empty(), "no re-announcement");
        let st = state(&conn, "P", ME, t("2026-06-01T12:00:00Z")).expect("state");
        let c = st.items.iter().find(|i| i.key == "citations").expect("citations");
        assert_eq!((c.tier, c.value), (100, 130));
        done(&dir);
    }

    #[test]
    fn self_citations_are_left_out_of_countries_and_institutions() {
        let (dir, conn) = reach_db("self");
        let me = format!(r#"[{{"n":"Ada Example","o":"{ME}","i":["I9"]}}]"#);
        citing(&conn, Row { id: "W1", article: "k1", date: "2024-01-10", countries: "DE,FR", institutions: r#"[{"i":"I1","n":"Uni one","c":"DE"}]"#, authorships: other_author(), ..Row::default() });
        citing(&conn, Row { id: "W2", article: "k1", date: "2024-02-10", countries: "JP,IN,CN", institutions: r#"[{"i":"I9","n":"My uni","c":"JP"}]"#, authorships: &me, ..Row::default() });
        // same name, no ORCID: a self-citation by name
        citing(&conn, Row { id: "W3", article: "k1", date: "2024-03-10", countries: "BR", institutions: r#"[{"i":"I8","n":"Name uni","c":"BR"}]"#, authorships: r#"[{"n":"Ada Example","o":"","i":[]}]"#, ..Row::default() });
        evaluate_and_record(&conn, "P", ME, t(NOW)).expect("evaluate");
        assert_eq!(value_of(&conn, "countries"), 2, "DE and FR only");
        assert_eq!(value_of(&conn, "institutions"), 1);
        assert_eq!(value_of(&conn, "independent_works"), 1);
        assert_eq!(value_of(&conn, "cross_border"), 1, "W1 has two countries");
        done(&dir);
    }

    #[test]
    fn evidence_is_the_work_that_completes_the_tier() {
        let (dir, conn) = reach_db("evidence");
        evaluate_and_record(&conn, "P", ME, t(NOW)).expect("baseline without citing works");
        // ten countries, one more work each; the tenth (in date order) completes the tier
        for (i, (cc, date, precision)) in [("DE", "2023-01-05", "day"), ("FR", "2023-02", "month"), ("TR", "2023-03-09", "day"), ("US", "2024", "year"), ("BR", "2024-06-01", "month"), ("JP", "2024-07-01", "month"), ("IN", "2024-08-01", "month"), ("CN", "2024-09-01", "month"), ("KR", "2024-10-01", "month"), ("AU", "2024-11-01", "month")].into_iter().enumerate() {
            citing(&conn, Row { id: &format!("W{i}"), article: "k1", date, precision, countries: cc, authorships: other_author(), field: "Physics", domain: "Physical Sciences", language: "en", ..Row::default() });
        }
        let fresh = evaluate_and_record(&conn, "P", ME, t("2026-03-03T00:00:00Z")).expect("evaluate");
        assert!(fresh.is_empty(), "the first OpenAlex evaluation is silent even though the Scholar one ran before");
        let (date, precision): (String, String) = conn
            .query_row("SELECT evidence_date, evidence_precision FROM milestones WHERE key='countries' AND tier=10", [], |r| Ok((r.get(0)?, r.get(1)?)))
            .expect("row");
        assert_eq!((date.as_str(), precision.as_str()), ("2024-11-01", "month"));
        let (date, precision): (String, String) = conn
            .query_row("SELECT evidence_date, evidence_precision FROM milestones WHERE key='independent_first'", [], |r| Ok((r.get(0)?, r.get(1)?)))
            .expect("row");
        assert_eq!((date.as_str(), precision.as_str()), ("2023-01-05", "day"), "a single-tier milestone: the first fitting work");
        // the same work is the evidence in the detail
        let d = detail(&conn, "P", ME, "countries", t("2026-03-03T00:00:00Z")).expect("detail");
        let tier5 = d.tiers.iter().find(|x| x.tier == 10).expect("tier 10");
        assert!(tier5.reached);
        assert_eq!(tier5.work.as_ref().map(|w| w.id.as_str()), Some("W9"));
        assert_eq!(tier5.date.as_deref(), Some("2024-11-01"));
        assert_eq!(tier5.precision.as_deref(), Some("month"));
        done(&dir);
    }

    #[test]
    fn long_lived_counts_the_gap_to_an_own_article() {
        let (dir, conn) = reach_db("time");
        // k1 is from 2018, k2 from 2020
        citing(&conn, Row { id: "W1", article: "k1", date: "2019-06-01", authorships: other_author(), ..Row::default() });
        citing(&conn, Row { id: "W2", article: "k1", date: "2029-02-01", authorships: other_author(), ..Row::default() });
        citing(&conn, Row { id: "W3", article: "k2", date: "2021-03-01", authorships: other_author(), ..Row::default() });
        let me = format!(r#"[{{"n":"Ada Example","o":"{ME}","i":[]}}]"#);
        // a self-citation 22 years later must not count
        citing(&conn, Row { id: "W4", article: "k1", date: "2040-01-01", authorships: &me, ..Row::default() });
        evaluate_and_record(&conn, "P", ME, t(NOW)).expect("evaluate");
        assert_eq!(value_of(&conn, "long_lived"), 11, "2029 - 2018");
        assert!(has(&conn, "long_lived", 10) && !has(&conn, "long_lived", 20));
        assert_eq!(evidence(&conn, "long_lived", 10), "2029-02-01");

        // a coauthor's work counts for long_lived (not self), but not for the independent milestones
        let (dir2, conn2) = reach_db("time2");
        citing(&conn2, Row { id: "W5", article: "k1", date: "2019-01-01", authorships: r#"[{"n":"C Sample","o":"","i":[]}]"#, ..Row::default() });
        citing(&conn2, Row { id: "W6", article: "k1", date: "2040-01-01", authorships: r#"[{"n":"C Sample","o":"","i":[]}]"#, ..Row::default() });
        evaluate_and_record(&conn2, "P", ME, t(NOW)).expect("evaluate");
        assert!(has(&conn2, "long_lived", 20));
        assert!(!has(&conn2, "independent_first", 1));
        done(&dir);
        done(&dir2);
    }

    #[test]
    fn enduring_articles_need_a_work_ten_years_younger() {
        let (dir, conn) = reach_db("enduring");
        // k1 2018, k2 2020; three older articles
        for k in ["k3", "k4", "k5"] {
            conn.execute(
                "INSERT INTO articles(article_key, title, authors, year, first_seen, last_seen) VALUES (?1,?2,'Ada Example',2000,'2026-01-01T00:00:00Z','2026-01-01T00:00:00Z')",
                params![k, format!("Article {k}")],
            )
            .expect("article");
        }
        let me = format!(r#"[{{"n":"Ada Example","o":"{ME}","i":[]}}]"#);
        for (id, art, date, mine) in [
            ("W1", "k1", "2027-12-31", false), // 9 years: not yet
            ("W2", "k1", "2028-01-01", false),
            ("W3", "k1", "2029-05-01", false), // k1 again: still one article
            ("W4", "k2", "2030-02-01", false),
            ("W6", "k3", "2031-01-01", false),
            ("W7", "k4", "2032-01-01", false),
            ("WS", "k5", "2032-06-01", true), // a self-citation does not count
            ("W8", "k5", "2033-03-01", false),
        ] {
            citing(&conn, Row { id, article: art, date, authorships: if mine { &me } else { other_author() }, ..Row::default() });
        }
        conn.execute_batch(
            "INSERT INTO article_citations(snapshot_id, article_key, citations)
             SELECT (SELECT MAX(id) FROM snapshots), article_key, 1 FROM articles WHERE article_key IN ('k3','k4','k5');",
        )
        .expect("in the profile");
        evaluate_and_record(&conn, "P", ME, t(NOW)).expect("evaluate");
        assert_eq!(value_of(&conn, "enduring_articles"), 5);
        assert!(has(&conn, "enduring_articles", 5));
        assert_eq!(evidence(&conn, "enduring_articles", 5), "2033-03-01", "the work that brings the fifth article");
        let d = detail(&conn, "P", ME, "enduring_articles", t(NOW)).expect("detail");
        assert_eq!(d.total_items, 5);
        assert_eq!(d.items[0].article.as_ref().map(|a| a.key.as_str()), Some("k1"));
        assert_eq!(d.items[0].work.as_ref().map(|w| w.id.as_str()), Some("W2"));
        assert_eq!(d.tiers[0].article.as_ref().map(|a| a.key.as_str()), Some("k5"), "the article that completed the tier");
        done(&dir);
    }

    #[test]
    fn paper_streak_is_the_longest_run_of_years_of_one_article() {
        let (dir, conn) = reach_db("streak");
        for (i, (art, date)) in [("k1", "2019-06-01"), ("k1", "2020-06-01"), ("k1", "2020-09-01"), ("k1", "2021-06-01"), ("k1", "2022-06-01"), ("k1", "2023-06-01"), ("k2", "2020-01-01"), ("k2", "2022-01-01"), ("k2", "2024-01-01")]
            .into_iter()
            .enumerate()
        {
            citing(&conn, Row { id: &format!("W{i}"), article: art, date, authorships: other_author(), ..Row::default() });
        }
        let me = format!(r#"[{{"n":"Ada Example","o":"{ME}","i":[]}}]"#);
        citing(&conn, Row { id: "WS", article: "k1", date: "2024-01-01", authorships: &me, ..Row::default() }); // would make the run 6
        evaluate_and_record(&conn, "P", ME, t(NOW)).expect("evaluate");
        assert_eq!(value_of(&conn, "paper_streak"), 5, "k1: 2019 to 2023; the self-citation of 2024 is left out");
        assert!(has(&conn, "paper_streak", 5) && !has(&conn, "paper_streak", 10));
        assert_eq!(evidence(&conn, "paper_streak", 5), "2023-06-01");
        let d = detail(&conn, "P", ME, "paper_streak", t(NOW)).expect("detail");
        assert_eq!(d.items.iter().filter_map(|i| i.label.clone()).collect::<Vec<_>>(), ["2019", "2020", "2021", "2022", "2023"]);
        assert_eq!(d.items[0].article.as_ref().map(|a| a.key.as_str()), Some("k1"));
        done(&dir);
    }

    #[test]
    fn paper_countries_and_subfields_are_counted_for_one_article() {
        let (dir, conn) = reach_db("paper");
        let k1_countries = ["DE", "FR", "TR", "US", "BR", "JP", "IN", "CN", "KR", "AU"];
        let k2_countries = ["CA", "ES", "IT", "NL", "SE", "NO", "FI", "DK", "PL"];
        // k1: ten countries, one per work; every two works share a subfield (five subfields)
        for (i, cc) in k1_countries.iter().enumerate() {
            citing(&conn, Row { id: &format!("A{i}"), article: "k1", date: &format!("2023-{:02}-01", i + 1), countries: cc, subfield: &format!("Sub{}", i / 2), authorships: other_author(), ..Row::default() });
        }
        // a subfield with one work only does not count
        citing(&conn, Row { id: "A10", article: "k1", date: "2023-11-01", subfield: "Photonics", authorships: other_author(), ..Row::default() });
        // k2: nine other countries; each article is counted alone
        for (i, cc) in k2_countries.iter().enumerate() {
            citing(&conn, Row { id: &format!("B{i}"), article: "k2", date: &format!("2023-{:02}-02", i + 1), countries: cc, subfield: "Other", authorships: other_author(), ..Row::default() });
        }
        evaluate_and_record(&conn, "P", ME, t(NOW)).expect("evaluate");
        assert_eq!(value_of(&conn, "paper_countries"), 10, "k1 alone; k2 has 9 and nothing is added across articles");
        assert!(has(&conn, "paper_countries", 10) && !has(&conn, "paper_countries", 40));
        assert_eq!(evidence(&conn, "paper_countries", 10), "2023-10-01");
        assert_eq!(value_of(&conn, "paper_subfields"), 5, "Sub0..Sub4 have two works each; Photonics has one");
        assert!(has(&conn, "paper_subfields", 5) && !has(&conn, "paper_subfields", 20));
        assert_eq!(evidence(&conn, "paper_subfields", 5), "2023-10-01", "the work that brings the fifth subfield to two");
        let d = detail(&conn, "P", ME, "paper_countries", t(NOW)).expect("detail");
        assert_eq!(d.items.iter().filter_map(|i| i.label.as_deref()).collect::<Vec<_>>(), k1_countries);
        assert_eq!(d.tiers[0].article.as_ref().map(|a| a.key.as_str()), Some("k1"));
        let d = detail(&conn, "P", ME, "paper_subfields", t(NOW)).expect("detail");
        assert_eq!(d.total_items, 5);
        assert_eq!(d.items[4].label.as_deref(), Some("Sub4"));
        done(&dir);
    }

    #[test]
    fn languages_and_fields_count_once_three_works_carry_them() {
        let (dir, conn) = reach_db("langs");
        // 15 works: language by n % 3, field by n % 5, so each language has 5 works and each field 3
        for n in 0..15usize {
            citing(&conn, Row {
                id: &format!("W{n}"),
                article: "k1",
                date: &format!("2024-01-{:02}", n + 1),
                language: ["en", "de", "tr"][n % 3],
                field: &format!("Field{}", n % 5),
                authorships: other_author(),
                ..Row::default()
            });
        }
        // French has two works only
        for n in 15..17usize {
            citing(&conn, Row { id: &format!("W{n}"), article: "k1", date: &format!("2024-02-{:02}", n - 14), language: "fr", authorships: other_author(), ..Row::default() });
        }
        evaluate_and_record(&conn, "P", ME, t(NOW)).expect("evaluate");
        assert_eq!(value_of(&conn, "languages"), 3, "fr has two works only");
        assert!(has(&conn, "languages", 3) && !has(&conn, "languages", 8));
        assert_eq!(evidence(&conn, "languages", 3), "2024-01-09", "the work that brings the third language to three works");
        assert_eq!(value_of(&conn, "fields"), 5);
        assert!(has(&conn, "fields", 5) && !has(&conn, "fields", 15));
        assert_eq!(evidence(&conn, "fields", 5), "2024-01-15");
        done(&dir);
    }

    #[test]
    fn work_types_venues_authors_and_open_access() {
        let (dir, conn) = reach_db("types");
        let mut n = 0;
        let mut add = |date: &str, r: Row, authorships: &str| {
            n += 1;
            citing(&conn, Row { id: &format!("W{n}"), article: "k1", date, authorships, ..r });
        };
        add("2024-01-01", Row { work_type: "review", venue: "Journal A", source_id: "S1", oa: "gold", cited_by: Some(120), ..Row::default() },
            r#"[{"n":"Xavier Alpha","o":"","a":"A1","i":[]},{"n":"Yara Beta","o":"0000-0001-0000-0001","a":"","i":[]},{"n":"Name Only","o":"","a":"","i":[]}]"#);
        add("2024-02-01", Row { work_type: "book-chapter", venue: "Journal A again", source_id: "S1", oa: "closed", cited_by: Some(7), ..Row::default() },
            r#"[{"n":"Xavier Renamed","o":"","a":"A1","i":[]},{"n":"Zoe Gamma","o":"","a":"A3","i":[]}]"#);
        add("2024-03-01", Row { work_type: "dissertation", venue: "Repo", oa: "green", cited_by: None, ..Row::default() },
            r#"[{"n":"Zoe Gamma","o":"","a":"A3","i":[]}]"#);
        add("2024-04-01", Row { work_type: "article", venue: "Proceedings", source_id: "S2", source_type: "conference", oa: "", cited_by: Some(900), ..Row::default() },
            r#"[{"n":"Dora Epsilon","o":"","a":"A4","i":[]}]"#);
        // a coauthor's work: not independent, but a citing work, and its author counts
        add("2024-05-01", Row { work_type: "article", venue: "repo", ..Row::default() }, r#"[{"n":"C Sample","o":"","a":"A5","i":[]}]"#);
        // a venue without an id is told apart by its lower-cased name
        add("2024-06-01", Row { work_type: "article", venue: "REPO", ..Row::default() }, other_author());
        evaluate_and_record(&conn, "P", ME, t(NOW)).expect("evaluate");
        assert_eq!(value_of(&conn, "cited_in_review"), 1);
        assert!(!has(&conn, "cited_in_review", 3) && has(&conn, "cited_in_book", 1) && !has(&conn, "cited_in_thesis", 3));
        assert_eq!(value_of(&conn, "cited_in_conference"), 1);
        assert!(!has(&conn, "cited_in_conference", 3));
        assert_eq!(value_of(&conn, "citing_venues"), 3, "S1, S2 and the name 'repo'");
        assert_eq!(value_of(&conn, "open_access_citing"), 2, "gold and green; closed and unknown do not count");
        assert_eq!(value_of(&conn, "highly_cited_citing"), 900);
        assert_eq!(value_of(&conn, "independent_works"), 5, "the coauthor's work is left out");
        assert_eq!(value_of(&conn, "citing_authors"), 5, "A1 (twice), the ORCID of Yara Beta, A3, A4, A5; the name-only author is not counted");
        // the detail of the highly cited list: top works by their own citations
        let d = detail(&conn, "P", ME, "highly_cited_citing", t(NOW)).expect("detail");
        assert_eq!(d.items.iter().filter_map(|i| i.metric).collect::<Vec<_>>(), [900, 120, 7]);
        assert_eq!(d.items[0].work.as_ref().map(|w| w.id.as_str()), Some("W4"));
        let d = detail(&conn, "P", ME, "citing_authors", t(NOW)).expect("detail");
        assert_eq!(d.total_items, 5);
        assert_eq!(d.items[0].label.as_deref(), Some("Xavier Alpha"), "the first work that brought the id; later names do not replace it");
        done(&dir);
    }

    #[test]
    fn highly_cited_tier_is_dated_by_the_first_work_that_reaches_it() {
        let (dir, conn) = reach_db("hc");
        citing(&conn, Row { id: "W1", article: "k1", date: "2024-01-01", cited_by: Some(60), authorships: other_author(), ..Row::default() });
        citing(&conn, Row { id: "W2", article: "k1", date: "2024-02-01", cited_by: Some(600), authorships: other_author(), ..Row::default() });
        citing(&conn, Row { id: "W3", article: "k1", date: "2024-03-01", cited_by: Some(3000), authorships: other_author(), ..Row::default() });
        citing(&conn, Row { id: "W4", article: "k1", date: "2024-04-01", cited_by: Some(700), authorships: other_author(), ..Row::default() });
        evaluate_and_record(&conn, "P", ME, t(NOW)).expect("evaluate");
        assert!(has(&conn, "highly_cited_citing", 500) && has(&conn, "highly_cited_citing", 2500) && !has(&conn, "highly_cited_citing", 10000));
        assert_eq!(evidence(&conn, "highly_cited_citing", 500), "2024-02-01");
        assert_eq!(evidence(&conn, "highly_cited_citing", 2500), "2024-03-01");
        done(&dir);
    }

    #[test]
    fn scholar_article_and_year_milestones() {
        let (dir, conn) = temp_db("scholar_more");
        let arts_before = [("k1", 40), ("k2", 30), ("k3", 26), ("k4", 40), ("k5", 25), ("k6", 5)];
        let hist = [(2018, 3), (2019, 4), (2020, 0), (2021, 10), (2022, 20), (2023, 60), (2024, 5), (2025, 7), (2026, 999)];
        snap_with(&conn, "2026-01-10T10:00:00Z", 100, &arts_before, &hist);
        let arts_now = [("k1", 300), ("k2", 30), ("k3", 26), ("k4", 40), ("k5", 25), ("k6", 5)];
        snap_with(&conn, "2026-02-10T10:00:00Z", 400, &arts_now, &hist);
        evaluate_and_record(&conn, "P", ME, t(NOW)).expect("evaluate");
        assert_eq!(value_of(&conn, "best_paper"), 300);
        assert!(has(&conn, "best_paper", 50) && has(&conn, "best_paper", 250) && !has(&conn, "best_paper", 1000));
        let obs: Option<String> = conn
            .query_row("SELECT observed_at FROM milestones WHERE key='best_paper' AND tier=250", [], |r| r.get(0))
            .expect("row");
        assert_eq!(obs.as_deref(), Some("2026-02-10T10:00:00Z"), "the first snapshot in which an article had 250");
        assert_eq!(value_of(&conn, "cited_articles"), 5, "k1 to k5 have at least 25");
        assert!(has(&conn, "cited_articles", 5) && !has(&conn, "cited_articles", 20));
        assert_eq!(value_of(&conn, "yearly_peak"), 60, "2026 is not completed (the clock of the test is 2026)");
        assert!(has(&conn, "yearly_peak", 50) && !has(&conn, "yearly_peak", 250));
        assert_eq!(value_of(&conn, "citation_streak"), 5, "2021 to 2025");
        assert!(has(&conn, "citation_streak", 5) && !has(&conn, "citation_streak", 10));
        // the detail lists
        let now = t(NOW);
        let d = detail(&conn, "P", ME, "yearly_peak", now).expect("detail");
        assert_eq!(d.items[0].label.as_deref(), Some("2023"));
        assert_eq!(d.items[0].metric, Some(60));
        assert_eq!(d.total_items, 8, "completed years only");
        let d = detail(&conn, "P", ME, "citation_streak", now).expect("detail");
        assert_eq!(d.items.last().and_then(|i| i.label.clone()).as_deref(), Some("2025"));
        let d = detail(&conn, "P", ME, "cited_articles", now).expect("detail");
        assert_eq!((d.total_items, d.items.len()), (5, 5));
        assert!(d.items.iter().all(|i| i.article.as_ref().and_then(|a| a.citations).is_some_and(|c| c >= 25)));
        done(&dir);
    }

    #[test]
    fn openalex_milestones_wait_for_a_running_scan_and_for_a_citing_work() {
        let (dir, conn) = reach_db("scan");
        evaluate_and_record(&conn, "P", ME, t(NOW)).expect("evaluate");
        assert!(db::get_state(&conn, "milestones_init_v2:P:openalex").expect("s").is_none(), "no citing work yet");
        conn.execute("INSERT INTO backfill_runs(started_at, status, total) VALUES ('2026-03-02T00:00:00Z','running',3)", []).expect("run");
        citing(&conn, Row { id: "W1", article: "k1", date: "2024-01-01", countries: "DE,FR,TR,US,BR,JP,IN,CN,KR,AU", authorships: other_author(), ..Row::default() });
        evaluate_and_record(&conn, "P", ME, t("2026-03-02T01:00:00Z")).expect("evaluate during a scan");
        assert!(db::get_state(&conn, "milestones_init_v2:P:openalex").expect("s").is_none(), "still scanning");
        conn.execute("UPDATE backfill_runs SET status='done', finished_at='2026-03-02T02:00:00Z'", []).expect("finish");
        let fresh = evaluate_and_record(&conn, "P", ME, t("2026-03-02T03:00:00Z")).expect("after the scan");
        assert!(fresh.is_empty(), "what the first scan found is silent");
        assert!(has(&conn, "countries", 10));
        done(&dir);
    }

    #[test]
    fn state_lists_the_highest_tier_and_the_unseen_ones_and_marking_works() {
        let (dir, conn) = temp_db("state");
        snap(&conn, "2026-03-01T10:00:00Z", 3, 1, 0);
        evaluate_and_record(&conn, "P", ME, t("2026-03-01T11:00:00Z")).expect("baseline");
        snap(&conn, "2026-04-01T10:00:00Z", 1200, 5, 1);
        let st = state(&conn, "P", ME, t("2026-04-01T11:00:00Z")).expect("state");
        let c = st.items.iter().find(|i| i.key == "citations").expect("citations");
        assert_eq!((c.tier, c.tiers.len(), c.source.as_str(), c.category.as_str()), (1000, 5, "scholar", "impact"));
        assert_eq!(st.items.iter().filter(|i| i.key == "citations").count(), 1);
        let pending_cit: Vec<i64> = st.pending.iter().filter(|i| i.key == "citations").map(|i| i.tier).collect();
        assert_eq!(pending_cit, [100, 1000]);
        assert!(st.pending.windows(2).all(|w| w[0].observed_at <= w[1].observed_at), "oldest first");
        mark_seen(&conn, "P", &[MilestoneRef { key: "citations".into(), tier: 100 }]).expect("mark");
        let st = state(&conn, "P", ME, t("2026-04-01T12:00:00Z")).expect("state");
        assert_eq!(st.pending.iter().filter(|i| i.key == "citations").map(|i| i.tier).collect::<Vec<_>>(), [1000]);
        assert!(!st.items.iter().find(|i| i.key == "citations").expect("c").seen);
        // another profile sees nothing of it
        assert!(state(&conn, "other", ME, t("2026-04-01T12:00:00Z")).expect("other").items.is_empty());
        done(&dir);
    }

    #[test]
    fn clear_all_removes_milestones_and_their_state() {
        let (dir, mut conn) = temp_db("clear");
        snap(&conn, "2026-03-01T10:00:00Z", 120, 3, 1);
        evaluate_and_record(&conn, "P", ME, t("2026-03-01T11:00:00Z")).expect("evaluate");
        assert!(!rows(&conn).is_empty());
        db::clear_all(&mut conn).expect("clear");
        assert!(rows(&conn).is_empty());
        assert!(db::get_state(&conn, "milestones_init_v2:P:scholar").expect("s").is_none());
        // the next evaluation of a new profile fills silently again
        snap(&conn, "2026-05-01T10:00:00Z", 120, 3, 1);
        assert!(evaluate_and_record(&conn, "P", ME, t("2026-05-01T11:00:00Z")).expect("again").is_empty());
        done(&dir);
    }

    /// A database as 2.1.x left it: old rows with dates, and the old "evaluated" markers.
    fn old_database(tag: &str) -> (std::path::PathBuf, Connection) {
        let (dir, conn) = temp_db(tag);
        for (key, tier, observed, date) in [
            ("citations", 10, Some("2026-01-02T00:00:00Z"), ""),
            ("citations", 100, Some("2026-02-02T00:00:00Z"), ""),
            ("citations", 250, Some("2026-02-20T00:00:00Z"), ""),
            ("h_index", 5, None, ""),
            ("h_index", 10, Some("2026-02-03T00:00:00Z"), ""),
            ("i10_index", 1, None, ""),
            ("countries", 10, None, "2024-06-01"),
            ("countries", 15, None, "2025-01-01"),
            ("continents", 2, None, "2024-02-01"),
            ("early_echo", 1, None, "2024-01-01"),
            ("first_citation", 1, None, ""),
        ] {
            conn.execute(
                "INSERT INTO milestones(profile_id, key, tier, observed_at, evidence_date, evidence_precision, before_tracking, seen)
                 VALUES ('P',?1,?2,?3,?4,?5,?6,1)",
                params![key, tier, observed, date, if date.is_empty() { "" } else { "day" }, i64::from(observed.is_none() && date.is_empty())],
            )
            .expect("old row");
        }
        db::set_state(&conn, "milestones_init:P:scholar", "2026-01-01T00:00:00Z").expect("s");
        db::set_state(&conn, "milestones_init:P:openalex", "2026-01-01T00:00:00Z").expect("s");
        (dir, conn)
    }

    #[test]
    fn the_renewal_keeps_valid_dated_rows_drops_the_rest_and_tells_it_once() {
        let (dir, conn) = old_database("renew");
        db::migrate(&conn).expect("migrate");
        let left: Vec<(String, i64)> = rows(&conn).into_iter().map(|(k, t, _, _)| (k, t)).collect();
        assert_eq!(
            left,
            [("citations".to_string(), 100), ("countries".to_string(), 10), ("first_citation".to_string(), 1), ("h_index".to_string(), 5)],
            "removed keys and tiers that do not exist any more are gone"
        );
        let kept: String = conn
            .query_row("SELECT observed_at FROM milestones WHERE key='citations' AND tier=100", [], |r| r.get(0))
            .expect("row");
        assert_eq!(kept, "2026-02-02T00:00:00Z", "dates of kept tiers stay");
        assert_eq!(evidence(&conn, "countries", 10), "2024-06-01");
        assert!(db::get_state(&conn, "milestones_init:P:scholar").expect("s").is_none(), "the old markers are gone");
        assert_eq!(db::get_state(&conn, "milestones_renew:P").expect("s").as_deref(), Some("openalex,scholar"));
        db::migrate(&conn).expect("second open changes nothing");
        assert_eq!(rows(&conn).len(), 4);

        // data of the profile: 300 citations, h 6, five countries, a work that already has everything
        snap(&conn, "2026-03-01T10:00:00Z", 300, 20, 5);
        citing(&conn, Row { id: "W1", article: "k1", date: "2024-05-01", countries: "DE,FR,TR,US,BR", authorships: other_author(), ..Row::default() });
        let fresh = evaluate_and_record(&conn, "P", ME, t("2026-03-02T00:00:00Z")).expect("first evaluation");
        assert!(fresh.is_empty(), "silent: no opening animations");
        assert!(rows(&conn).iter().all(|(_, _, seen, _)| *seen));
        assert!(has(&conn, "h_index", 15), "the new tier the data already reaches is filled in");
        assert!(has(&conn, "best_paper", 250), "k1 has 300 citations in this snapshot");
        let renewed: Vec<_> = db::list_events(&conn).expect("events").into_iter().filter(|e| e.kind == "milestones_renewed").collect();
        assert_eq!(renewed.len(), 1, "exactly one bell event");
        let total: i64 = conn.query_row("SELECT COUNT(*) FROM milestones WHERE profile_id='P'", [], |r| r.get(0)).expect("count");
        assert_eq!(renewed[0].data["count"], total);
        assert_eq!(event_kinds(&conn), ["milestones_renewed"], "no per-source summaries besides it");
        assert!(db::get_state(&conn, "milestones_renew:P").expect("s").is_none());
        assert!(db::get_state(&conn, "milestones_init_v2:P:scholar").expect("s").is_some());
        assert!(db::get_state(&conn, "milestones_init_v2:P:openalex").expect("s").is_some());

        // never again, and a tier reached later is an ordinary event
        assert!(evaluate_and_record(&conn, "P", ME, t("2026-03-03T00:00:00Z")).expect("again").is_empty());
        db::migrate(&conn).expect("migrate again");
        snap(&conn, "2026-04-01T10:00:00Z", 1100, 20, 5);
        let fresh = evaluate_and_record(&conn, "P", ME, t("2026-04-01T11:00:00Z")).expect("later");
        assert!(fresh.iter().any(|m| m.key == "citations" && m.tier == 1000));
        assert_eq!(db::list_events(&conn).expect("events").iter().filter(|e| e.kind == "milestones_renewed").count(), 1);
        done(&dir);
    }

    #[test]
    fn the_renewal_waits_for_openalex_and_stays_one_event() {
        let (dir, conn) = old_database("renew_wait");
        db::migrate(&conn).expect("migrate");
        snap(&conn, "2026-03-01T10:00:00Z", 300, 20, 5);
        // no citing work yet: only the Scholar part can be filled
        evaluate_and_record(&conn, "P", ME, t("2026-03-02T00:00:00Z")).expect("scholar part");
        assert!(event_kinds(&conn).is_empty(), "nothing is told until every source is filled");
        assert_eq!(db::get_state(&conn, "milestones_renew:P").expect("s").as_deref(), Some("openalex"));
        citing(&conn, Row { id: "W1", article: "k1", date: "2024-05-01", authorships: other_author(), ..Row::default() });
        evaluate_and_record(&conn, "P", ME, t("2026-03-03T00:00:00Z")).expect("openalex part");
        assert_eq!(event_kinds(&conn), ["milestones_renewed"]);
        done(&dir);
    }

    #[test]
    fn after_the_renewal_openalex_tiers_stay_silent_until_the_rows_were_read_again() {
        let (dir, conn) = old_database("renew_grace");
        db::migrate(&conn).expect("migrate");
        snap(&conn, "2026-03-01T10:00:00Z", 300, 20, 5);
        conn.execute("INSERT INTO article_matches(article_key, source, external_id, matched_at) VALUES ('k1','openalex','W9','2026-01-01T00:00:00Z')", [])
            .expect("match");
        citing(&conn, Row { id: "W1", article: "k1", date: "2024-05-01", countries: "DE,FR,TR,US,BR,JP,IN,CN", authorships: other_author(), ..Row::default() });
        conn.execute("UPDATE backfill_citations SET enriched=0", []).expect("old rows");
        assert!(evaluate_and_record(&conn, "P", ME, t("2026-03-02T00:00:00Z")).expect("renewal").is_empty());
        assert!(db::get_state(&conn, "milestones_enrich_grace:P").expect("s").is_some(), "rows still wait for their second read");
        // the refresh brings a country and the author ids: not news
        citing(&conn, Row { id: "W2", article: "k1", date: "2024-06-01", countries: "KR", authorships: r#"[{"n":"Xavier Alpha","o":"","a":"A1","i":[]}]"#, ..Row::default() });
        assert!(evaluate_and_record(&conn, "P", ME, t("2026-03-03T00:00:00Z")).expect("still reading").is_empty());
        assert!(rows(&conn).iter().all(|(_, _, seen, _)| *seen));
        conn.execute("UPDATE backfill_citations SET enriched=1", []).expect("read again");
        assert!(evaluate_and_record(&conn, "P", ME, t("2026-03-04T00:00:00Z")).expect("last silent pass").is_empty());
        assert!(db::get_state(&conn, "milestones_enrich_grace:P").expect("s").is_none(), "the silent window is over");
        // from now on a new tier is announced
        for (i, cc) in ["AU", "CA", "ES", "IT", "NL", "SE", "NO", "FI", "DK", "PL", "PT", "GR"].into_iter().enumerate() {
            citing(&conn, Row { id: &format!("X{i}"), article: "k1", date: "2025-01-01", countries: cc, authorships: other_author(), ..Row::default() });
        }
        let fresh = evaluate_and_record(&conn, "P", ME, t("2026-03-05T00:00:00Z")).expect("news");
        assert!(fresh.iter().any(|m| m.key == "paper_countries" && m.tier == 10), "{fresh:?}");
        done(&dir);
    }

    #[test]
    fn the_silent_window_ends_after_two_weeks_even_if_rows_are_stuck() {
        let (dir, conn) = old_database("renew_stuck");
        db::migrate(&conn).expect("migrate");
        snap(&conn, "2026-03-01T10:00:00Z", 300, 20, 5);
        conn.execute("INSERT INTO article_matches(article_key, source, external_id, matched_at) VALUES ('k1','openalex','W9','2026-01-01T00:00:00Z')", [])
            .expect("match");
        citing(&conn, Row { id: "W1", article: "k1", date: "2024-05-01", authorships: other_author(), ..Row::default() });
        conn.execute("UPDATE backfill_citations SET enriched=0", []).expect("old rows");
        let grace: String = db::get_state(&conn, "milestones_enrich_grace:P").expect("s").expect("set by the migration");
        let started = db::parse_ts(&grace).expect("ts");
        evaluate_and_record(&conn, "P", ME, started + Duration::days(1)).expect("first");
        assert!(db::get_state(&conn, "milestones_enrich_grace:P").expect("s").is_some());
        evaluate_and_record(&conn, "P", ME, started + Duration::days(15)).expect("late");
        assert!(db::get_state(&conn, "milestones_enrich_grace:P").expect("s").is_none());
        done(&dir);
    }

    #[test]
    fn a_new_profile_gets_the_two_summaries_and_no_renewal_notice() {
        let (dir, conn) = temp_db("fresh_install");
        snap(&conn, "2026-03-01T10:00:00Z", 120, 3, 1);
        citing(&conn, Row { id: "W1", article: "k1", date: "2024-05-01", authorships: other_author(), ..Row::default() });
        evaluate_and_record(&conn, "P", ME, t(NOW)).expect("evaluate");
        assert!(!event_kinds(&conn).contains(&"milestones_renewed".to_string()));
        assert!(db::get_state(&conn, "milestones_enrich_grace:P").expect("s").is_none());
        done(&dir);
    }

    #[test]
    fn detail_of_an_openalex_milestone() {
        let (dir, conn) = reach_db("detail_oa");
        for (i, (cc, date)) in [("DE", "2023-01-05"), ("FR", "2023-02-05"), ("TR,US", "2023-03-09"), ("DE", "2023-04-01"), ("BR", "2023-05-01"), ("JP", "2023-06-01"), ("IN", "2023-07-01"), ("CN", "2023-08-01"), ("KR", "2023-09-01"), ("AU", "2024-06-01")].into_iter().enumerate() {
            citing(&conn, Row { id: &format!("W{i}"), article: "k1", date, countries: cc, venue: "Journal A", authorships: other_author(), ..Row::default() });
        }
        citing(&conn, Row { id: "W2", article: "k2", date: "2023-03-09", countries: "TR,US", authorships: other_author(), ..Row::default() });
        evaluate_and_record(&conn, "P", ME, t(NOW)).expect("evaluate");
        let d = detail(&conn, "P", ME, "countries", t(NOW)).expect("detail");
        assert_eq!((d.key.as_str(), d.category.as_str(), d.source.as_str(), d.value), ("countries", "reach", "openalex", 10));
        assert_eq!(d.tiers.iter().map(|x| (x.tier, x.reached)).collect::<Vec<_>>(), [(10, true), (50, false), (120, false)]);
        let t5 = &d.tiers[0];
        let w = t5.work.as_ref().expect("the work that completed the tier");
        assert_eq!(w.id, "W9");
        assert_eq!((w.title.as_str(), w.venue.as_str(), w.year, w.date.as_str()), ("Citing work", "Journal A", 2024, "2024-06-01"));
        assert_eq!(w.countries, ["AU"]);
        assert_eq!(w.url, "https://openalex.org/W9", "no DOI and no landing page: the OpenAlex page");
        assert_eq!(w.articles.len(), 1);
        assert_eq!((w.articles[0].key.as_str(), w.articles[0].title.as_str(), w.articles[0].year), ("k1", "Article one", Some(2018)));
        assert_eq!(w.articles[0].citations, Some(3));
        assert_eq!(t5.date.as_deref(), Some("2024-06-01"));
        assert!(!t5.before_tracking);
        assert!(d.tiers[1].work.is_none() && d.tiers[1].date.is_none());
        assert_eq!(d.total_items, 10);
        assert_eq!(d.items.iter().filter_map(|i| i.label.as_deref()).collect::<Vec<_>>(), ["DE", "FR", "TR", "US", "BR", "JP", "IN", "CN", "KR", "AU"]);
        assert_eq!(d.items[2].work.as_ref().map(|w| (w.id.as_str(), w.articles.len())), Some(("W2", 2)), "W2 cites both articles");
        assert!(d.note.is_none());
        // the JSON the window gets
        let j = serde_json::to_value(&d).expect("json");
        for field in ["key", "category", "source", "value", "tiers", "items", "total_items", "note"] {
            assert!(j.get(field).is_some(), "{field}");
        }
        for field in ["tier", "reached", "date", "precision", "before_tracking", "work", "article"] {
            assert!(j["tiers"][0].get(field).is_some(), "{field}");
        }
        for field in ["id", "title", "venue", "year", "date", "doi", "url", "countries", "articles"] {
            assert!(j["tiers"][0]["work"].get(field).is_some(), "{field}");
        }
        for field in ["label", "work", "article", "metric"] {
            assert!(j["items"][0].get(field).is_some(), "{field}");
        }
        assert!(detail(&conn, "P", ME, "no_such_key", t(NOW)).is_err());
        done(&dir);
    }

    #[test]
    fn detail_of_a_scholar_milestone_and_the_first_citation() {
        let (dir, conn) = temp_db("detail_scholar");
        snap_with(&conn, "2026-01-10T10:00:00Z", 40, &[("k1", 40), ("k2", 0)], &[]);
        evaluate_and_record(&conn, "P", ME, t("2026-01-10T11:00:00Z")).expect("baseline");
        snap_with(&conn, "2026-02-10T10:00:00Z", 160, &[("k1", 100), ("k2", 60), ("k3", 0)], &[]);
        evaluate_and_record(&conn, "P", ME, t("2026-02-10T11:00:00Z")).expect("later");
        let d = detail(&conn, "P", ME, "citations", t(NOW)).expect("detail");
        assert_eq!((d.source.as_str(), d.value), ("scholar", 160));
        assert_eq!(d.note.as_deref(), Some("ms.note.scholar_no_citer"));
        assert!(d.tiers[0].reached && d.tiers[0].work.is_none());
        assert_eq!(d.tiers[0].date.as_deref(), Some("2026-02-10"), "the day the app first saw it");
        assert_eq!(d.tiers[0].precision.as_deref(), Some("day"));
        assert!(!d.tiers[1].reached);
        assert_eq!(d.total_items, 3);
        assert_eq!(d.items.iter().filter_map(|i| i.metric).collect::<Vec<_>>(), [100, 60, 0]);
        assert_eq!(d.items[0].article.as_ref().map(|a| a.title.as_str()), Some("Article k1"));
        let h = detail(&conn, "P", ME, "h_index", t(NOW)).expect("detail");
        assert_eq!(h.note.as_deref(), Some("ms.note.scholar_no_citer"));
        let b = detail(&conn, "P", ME, "best_paper", t(NOW)).expect("detail");
        assert!(b.note.is_none());
        assert_eq!(b.tiers[0].article.as_ref().map(|a| a.key.as_str()), Some("k1"), "the article that has the tier now");
        // the first citation: the first OpenAlex work of someone else, if the app has one
        let f = detail(&conn, "P", ME, "first_citation", t(NOW)).expect("detail");
        assert!(f.tiers[0].reached && f.tiers[0].work.is_none() && f.items.is_empty());
        citing(&conn, Row { id: "W1", article: "k1", date: "2025-05-05", authorships: other_author(), ..Row::default() });
        citing(&conn, Row { id: "W0", article: "k2", date: "2025-01-01", authorships: other_author(), ..Row::default() });
        let f = detail(&conn, "P", ME, "first_citation", t(NOW)).expect("detail");
        assert_eq!(f.tiers[0].work.as_ref().map(|w| w.id.as_str()), Some("W0"));
        assert_eq!(f.total_items, 1);
        done(&dir);
    }

    #[test]
    fn the_journey_tables_and_goals_are_removed_by_the_migration() {
        let dir = std::env::temp_dir().join(format!("sct-milestones-mig-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).expect("dir");
        let path = db::db_path_in(&dir);
        {
            let conn = Connection::open(&path).expect("raw");
            conn.execute_batch(
                "CREATE TABLE journey_profiles(profile_id TEXT PRIMARY KEY);
                 CREATE TABLE journey_unlocks(profile_id TEXT, threshold INTEGER, observed_at TEXT, seen INTEGER DEFAULT 0);
                 CREATE TABLE app_state(key TEXT PRIMARY KEY, value TEXT NOT NULL);
                 INSERT INTO app_state VALUES ('journey_goal:2026','60'),('journey_intro_seen:P','1'),('goal_citations','500');",
            )
            .expect("old tables");
        }
        let conn = db::open(&path).expect("open migrates");
        let tables: i64 = conn
            .query_row("SELECT COUNT(*) FROM sqlite_master WHERE name LIKE 'journey%'", [], |r| r.get(0))
            .expect("count");
        assert_eq!(tables, 0);
        assert!(db::get_state(&conn, "journey_goal:2026").expect("s").is_none());
        assert!(db::get_state(&conn, "journey_intro_seen:P").expect("s").is_none());
        assert_eq!(db::get_state(&conn, "goal_citations").expect("s").as_deref(), Some("500"), "the trend goal stays");
        let milestones: i64 = conn
            .query_row("SELECT COUNT(*) FROM sqlite_master WHERE name='milestones'", [], |r| r.get(0))
            .expect("count");
        assert_eq!(milestones, 1);
        drop(conn);
        let _ = std::fs::remove_dir_all(&dir);
    }
}
