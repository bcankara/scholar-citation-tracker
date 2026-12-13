//! Milestones: quiet markers of what the tracked profile has reached (citations, h-index, how many
//! countries cite it, ...). Each one is a (key, tier) pair that is recorded once: a value that
//! later falls back does not take it away, and it is never announced twice.
//!
//! Two sources feed the catalogue. The Scholar ones read the stored snapshots (and may include
//! self-citations). The OpenAlex ones read the stored citing works and leave self-citations out.
//! The first time a source is evaluated for a profile, what it already holds is stored silently
//! (seen, no animation, no notification); only tiers reached afterwards are new.

use std::collections::{BTreeSet, HashMap};

use anyhow::Result;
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

pub const CATALOG: [Def; 18] = [
    def("first_citation", "start", &[1], Source::Scholar),
    def("independent_first", "start", &[1], Source::OpenAlex),
    def("citations", "scholar", &[10, 50, 100, 250, 500, 1000, 2500, 5000, 10000], Source::Scholar),
    def("h_index", "scholar", &[5, 10, 20], Source::Scholar),
    def("i10_index", "scholar", &[1, 10, 25], Source::Scholar),
    def("cited_articles", "scholar", &[2, 5, 10], Source::Scholar),
    def("countries", "reach", &[5, 15, 30], Source::OpenAlex),
    def("continents", "reach", &[2, 4, 6], Source::OpenAlex),
    def("institutions", "reach", &[5, 25, 100], Source::OpenAlex),
    def("languages", "reach", &[2, 3, 4], Source::OpenAlex),
    def("fields", "fields", &[3, 6, 10], Source::OpenAlex),
    def("domains", "fields", &[4], Source::OpenAlex),
    def("cited_in_review", "fields", &[1], Source::OpenAlex),
    def("cited_in_book", "fields", &[1], Source::OpenAlex),
    def("cited_in_thesis", "fields", &[1], Source::OpenAlex),
    def("distinct_years", "time", &[3, 5, 10], Source::Scholar),
    def("long_lived", "time", &[5, 10, 15], Source::OpenAlex),
    def("early_echo", "time", &[1], Source::OpenAlex),
];

pub fn lookup(key: &str) -> Option<&'static Def> {
    CATALOG.iter().find(|d| d.key == key)
}

// ------------------------------------------------------------------ continents

/// Continent (AF, AS, EU, NA, SA, OC) of every ISO 3166-1 alpha-2 country code, by the usual
/// United Nations / conventional assignment. Transcontinental countries: Turkey, Russia, Cyprus,
/// Georgia, Armenia, Azerbaijan and Kazakhstan are Asia; Egypt is Africa; Mexico, Central America
/// and the Caribbean are North America. Antarctica is not counted.
const CONTINENTS: [(&str, &str); 6] = [
    (
        "AF",
        "DZ AO BJ BW BF BI CV CM CF TD KM CG CD CI DJ EG GQ ER SZ ET GA GM GH GN GW KE LS LR LY MG MW ML MR MU \
         YT MA MZ NA NE NG RE RW SH ST SN SC SL SO ZA SS SD TZ TG TN UG EH ZM ZW IO TF",
    ),
    (
        "AS",
        "AF AM AZ BH BD BT BN KH CN CY GE HK IN ID IR IQ IL JP JO KZ KW KG LA LB MO MY MV MN MM NP KP OM PK PS \
         PH QA SA SG KR LK SY TW TJ TH TL TR TM AE UZ VN YE RU",
    ),
    (
        "EU",
        "AL AD AT BY BE BA BG HR CZ DK EE FO FI FR DE GI GR GG HU IS IE IM IT JE LV LI LT LU MT MD MC ME NL MK \
         NO PL PT RO SM RS SK SI ES SJ SE CH UA GB VA AX",
    ),
    (
        "NA",
        "AG BS BB BZ CA CR CU DM DO SV GD GT HT HN JM MX NI PA KN LC VC TT US AI AW BM BQ VG KY CW GL GP MQ MS \
         PR BL MF PM SX TC VI UM",
    ),
    ("SA", "AR BO BR CL CO EC GY PY PE SR UY VE FK GF GS"),
    (
        "OC",
        "AU FJ KI MH FM NR NZ PW PG WS SB TO TV VU AS CK NU TK PF NC NF MP GU PN WF HM CX CC",
    ),
];

/// The continent of a country code (`None` for Antarctica and for anything that is not a code).
pub fn continent_of(code: &str) -> Option<&'static str> {
    let code = code.trim().to_ascii_uppercase();
    CONTINENTS
        .iter()
        .find(|(_, list)| list.split_whitespace().any(|c| c == code))
        .map(|(k, _)| *k)
}

fn valid_country(raw: &str) -> Option<String> {
    let t = raw.trim();
    (t.len() == 2 && t.bytes().all(|b| b.is_ascii_alphabetic())).then(|| t.to_ascii_uppercase())
}

// ------------------------------------------------------------------ measuring

/// One tier that the data reaches, with what is known about when.
#[derive(Debug, Clone, Default)]
struct Reach {
    tier: i64,
    /// OpenAlex: date and precision of the work that completed the tier.
    evidence: Option<(String, String)>,
    /// Scholar, silent fill only: when the stored snapshots first showed the tier.
    snapshot_at: Option<String>,
    /// Scholar, silent fill only: the profile's first snapshot already had it.
    before_tracking: bool,
}

#[derive(Debug, Clone, Default)]
struct Measured {
    value: i64,
    reached: Vec<Reach>,
}

struct ScholarFacts {
    snapshot_id: i64,
    first_fetched: String,
    n_snapshots: i64,
    cit_all: i64,
    h_all: i64,
    i10_all: i64,
}

fn scholar_facts(conn: &Connection, profile_id: &str) -> Result<Option<ScholarFacts>> {
    let latest = conn
        .query_row(
            "SELECT id, cit_all, h_all, i10_all FROM snapshots WHERE profile_id=?1
             ORDER BY fetched_at DESC, id DESC LIMIT 1",
            [profile_id],
            |r| Ok((r.get::<_, i64>(0)?, r.get::<_, i64>(1)?, r.get::<_, i64>(2)?, r.get::<_, i64>(3)?)),
        )
        .optional()?;
    let Some((snapshot_id, cit_all, h_all, i10_all)) = latest else {
        return Ok(None);
    };
    let (first_fetched, n_snapshots): (String, i64) = conn.query_row(
        "SELECT MIN(fetched_at), COUNT(*) FROM snapshots WHERE profile_id=?1",
        [profile_id],
        |r| Ok((r.get(0)?, r.get(1)?)),
    )?;
    Ok(Some(ScholarFacts { snapshot_id, first_fetched, n_snapshots, cit_all, h_all, i10_all }))
}

/// Tiers of a Scholar counter, dated by the first stored snapshot that held them.
fn dated_scholar(conn: &Connection, profile_id: &str, f: &ScholarFacts, col: &str, value: i64, tiers: &[i64]) -> Result<Measured> {
    // `col` is one of the literals below, never user input
    debug_assert!(matches!(col, "cit_all" | "h_all" | "i10_all"));
    let mut reached = Vec::new();
    for &tier in tiers.iter().filter(|&&t| t <= value) {
        let first: Option<String> = conn.query_row(
            &format!("SELECT MIN(fetched_at) FROM snapshots WHERE profile_id=?1 AND {col}>=?2"),
            params![profile_id, tier],
            |r| r.get(0),
        )?;
        let before = first.as_deref() == Some(f.first_fetched.as_str());
        reached.push(Reach { tier, snapshot_at: if before { None } else { first }, before_tracking: before, ..Reach::default() });
    }
    Ok(Measured { value, reached })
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
    }
}

fn measure_scholar(conn: &Connection, profile_id: &str, f: &ScholarFacts, d: &Def) -> Result<Measured> {
    Ok(match d.key {
        "first_citation" => dated_scholar(conn, profile_id, f, "cit_all", f.cit_all, d.tiers)?,
        "citations" => dated_scholar(conn, profile_id, f, "cit_all", f.cit_all, d.tiers)?,
        "h_index" => dated_scholar(conn, profile_id, f, "h_all", f.h_all, d.tiers)?,
        "i10_index" => dated_scholar(conn, profile_id, f, "i10_all", f.i10_all, d.tiers)?,
        "cited_articles" => {
            let n: i64 = conn.query_row(
                "SELECT COUNT(*) FROM article_citations WHERE snapshot_id=?1 AND citations>=1",
                [f.snapshot_id],
                |r| r.get(0),
            )?;
            undated_scholar(f, n, d.tiers)
        }
        "distinct_years" => {
            let n: i64 = conn.query_row(
                "SELECT COUNT(*) FROM yearly_citations WHERE snapshot_id=?1 AND count>0",
                [f.snapshot_id],
                |r| r.get(0),
            )?;
            undated_scholar(f, n, d.tiers)
        }
        _ => Measured::default(),
    })
}

fn evidence_of(w: &Work) -> Option<(String, String)> {
    Some((w.date.clone(), w.precision.clone()))
}

/// Counts distinct items over the works in date order. A tier is reached by the work that makes the
/// count touch it; that work's date is the evidence.
fn count_reach(works: &[&Work], tiers: &[i64], items: impl Fn(&Work) -> Vec<String>) -> Measured {
    let mut set: BTreeSet<String> = BTreeSet::new();
    let mut reached = Vec::new();
    let mut next = 0;
    for w in works {
        set.extend(items(w));
        while next < tiers.len() && set.len() as i64 >= tiers[next] {
            reached.push(Reach { tier: tiers[next], evidence: evidence_of(w), ..Reach::default() });
            next += 1;
        }
    }
    Measured { value: set.len() as i64, reached }
}

fn measure_openalex(d: &Def, own: &[&Work], independent: &[&Work], years: &HashMap<String, i32>) -> Measured {
    let countries = |w: &Work| -> Vec<String> { w.countries.iter().filter_map(|c| valid_country(c)).collect() };
    match d.key {
        "independent_first" => count_reach(independent, d.tiers, |w| vec![w.id.clone()]),
        "countries" => count_reach(own, d.tiers, countries),
        "continents" => count_reach(own, d.tiers, |w| {
            countries(w).iter().filter_map(|c| continent_of(c)).map(str::to_string).collect()
        }),
        "institutions" => count_reach(own, d.tiers, |w| {
            w.insts.iter().filter(|i| !i.key.is_empty()).map(|i| i.key.clone()).collect()
        }),
        "languages" => count_reach(own, d.tiers, |w| {
            let l = w.language.trim().to_ascii_lowercase();
            if l.is_empty() { Vec::new() } else { vec![l] }
        }),
        "fields" => count_reach(own, d.tiers, |w| {
            let f = w.field.trim();
            if f.is_empty() { Vec::new() } else { vec![f.to_string()] }
        }),
        "domains" => count_reach(own, d.tiers, |w| {
            let f = w.domain.trim();
            if f.is_empty() { Vec::new() } else { vec![f.to_string()] }
        }),
        "cited_in_review" => count_reach(own, d.tiers, |w| if w.work_type == "review" { vec![w.id.clone()] } else { Vec::new() }),
        "cited_in_book" => count_reach(own, d.tiers, |w| {
            if matches!(w.work_type.as_str(), "book" | "book-chapter") { vec![w.id.clone()] } else { Vec::new() }
        }),
        "cited_in_thesis" => count_reach(own, d.tiers, |w| if w.work_type == "dissertation" { vec![w.id.clone()] } else { Vec::new() }),
        "long_lived" => {
            // years between one of your articles and the (not self-citing) work that cites it
            let gap = |w: &Work| -> i64 {
                w.articles
                    .iter()
                    .filter_map(|(key, _)| years.get(key))
                    .map(|&a| i64::from(w.year) - i64::from(a))
                    .max()
                    .unwrap_or(i64::MIN)
            };
            let value = own.iter().map(|w| gap(w)).max().filter(|&g| g > i64::MIN).unwrap_or(0).max(0);
            let reached = d
                .tiers
                .iter()
                .filter_map(|&tier| {
                    own.iter().find(|w| gap(w) >= tier).map(|w| Reach { tier, evidence: evidence_of(w), ..Reach::default() })
                })
                .collect();
            Measured { value, reached }
        }
        "early_echo" => count_reach(independent, d.tiers, |w| {
            let early = w.articles.iter().filter_map(|(key, _)| years.get(key)).any(|&a| w.year <= a + 1);
            if early { vec![w.id.clone()] } else { Vec::new() }
        }),
        _ => Measured::default(),
    }
}

fn sort_by_date(works: &mut [&Work]) {
    works.sort_by(|a, b| a.start.cmp(&b.start).then_with(|| a.id.cmp(&b.id)));
}

// ------------------------------------------------------------------ recording

#[derive(Debug, Clone, Serialize, PartialEq, Eq)]
pub struct NewMilestone {
    pub key: String,
    pub tier: i64,
}

fn init_key(profile_id: &str, source: Source) -> String {
    format!("milestones_init:{profile_id}:{}", source.as_str())
}

/// A stored milestone is only dated by the Scholar snapshot when the tier was already there before the app saw it.
fn evaluate(conn: &Connection, profile_id: &str, orcid: &str, now: DateTime<Utc>) -> Result<(Vec<NewMilestone>, HashMap<&'static str, i64>)> {
    use chrono::Datelike;
    let tx = conn.unchecked_transaction()?;
    let mut measured: Vec<(&'static Def, Measured)> = Vec::new();

    let scholar = scholar_facts(&tx, profile_id)?;
    if let Some(f) = &scholar {
        for d in CATALOG.iter().filter(|d| d.source == Source::Scholar) {
            measured.push((d, measure_scholar(&tx, profile_id, f, d)?));
        }
    }

    // A running scan is still adding citing works: wait for it to finish before reading them
    let scanning: bool = tx.query_row("SELECT EXISTS(SELECT 1 FROM backfill_runs WHERE status='running')", [], |r| r.get(0))?;
    let mut openalex_present = false;
    if !scanning {
        let ctx = citers::Ctx::load(&tx, orcid, Local::now().year())?;
        let all = citers::build_works(&citers::load_raws(&tx)?, "", &ctx);
        openalex_present = !all.is_empty();
        let mut years: HashMap<String, i32> = HashMap::new();
        {
            let mut st = tx.prepare("SELECT article_key, year FROM articles WHERE year IS NOT NULL AND year > 0")?;
            let rows = st.query_map([], |r| Ok((r.get::<_, String>(0)?, r.get::<_, i64>(1)?)))?;
            for row in rows {
                let (k, y) = row?;
                years.insert(k, i32::try_from(y).unwrap_or(0));
            }
        }
        let mut own: Vec<&Work> = all.iter().filter(|w| !w.kind.is_self()).collect();
        let mut independent: Vec<&Work> = all.iter().filter(|w| w.kind == Kind::External).collect();
        sort_by_date(&mut own);
        sort_by_date(&mut independent);
        for d in CATALOG.iter().filter(|d| d.source == Source::OpenAlex) {
            measured.push((d, measure_openalex(d, &own, &independent, &years)));
        }
    }

    let mut values: HashMap<&'static str, i64> = HashMap::new();
    let mut fresh: Vec<NewMilestone> = Vec::new();
    // distinct milestones (cards), not tiers, per source
    let mut silent_n: HashMap<&'static str, std::collections::HashSet<&'static str>> = HashMap::new();
    let initialized = |s: Source| -> Result<bool> { Ok(db::get_state(&tx, &init_key(profile_id, s))?.is_some()) };
    let scholar_ready = initialized(Source::Scholar)?;
    let openalex_ready = initialized(Source::OpenAlex)?;
    let when = db::ts(now);

    for (d, m) in &measured {
        values.insert(d.key, m.value);
        let silent = !(if d.source == Source::Scholar { scholar_ready } else { openalex_ready });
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

    // the silent fill is done once per source; OpenAlex waits until there is at least one citing work
    for (source, ready, can) in [
        (Source::Scholar, scholar_ready, scholar.is_some()),
        (Source::OpenAlex, openalex_ready, !scanning && openalex_present),
    ] {
        if ready || !can {
            continue;
        }
        db::set_state(&tx, &init_key(profile_id, source), &db::ts(now))?;
        let n = silent_n.get(source.as_str()).map_or(0, |k| k.len());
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
    tx.commit()?;
    Ok((fresh, values))
}

/// Measures every milestone and stores the tiers reached. Returns the ones that are new (not the
/// silently filled past). Idempotent: a second call with the same data returns nothing.
pub fn evaluate_and_record(conn: &Connection, profile_id: &str, orcid: &str, now: DateTime<Utc>) -> Result<Vec<NewMilestone>> {
    evaluate(conn, profile_id, orcid, now).map(|(fresh, _)| fresh)
}

/// Runs `evaluate_and_record` where a failure must not stop anything.
pub fn evaluate_quietly(conn: &Connection, profile_id: &str, orcid: &str) -> usize {
    match evaluate_and_record(conn, profile_id, orcid, Utc::now()) {
        Ok(fresh) => fresh.len(),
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
    /// New tiers this call recorded (their events are stored); not sent to the window.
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
        Ok(done) => (done.0.len(), done.1),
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
    fn snap(conn: &Connection, at: &str, cit: i64, h: i64, i10: i64) {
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
        domain: &'a str,
        work_type: &'a str,
        language: &'a str,
    }

    fn citing(conn: &Connection, r: Row) {
        conn.execute(
            "INSERT INTO backfill_citations(article_key, source, citing_id, citing_title, citing_date, date_precision,
                countries, institutions, authorships, topic_field, topic_domain, work_type, language, enriched)
             VALUES (?1,'openalex',?2,'Citing work',?3,?4,?5,?6,?7,?8,?9,?10,?11,1)",
            params![
                r.article,
                r.id,
                r.date,
                if r.precision.is_empty() { "day" } else { r.precision },
                r.countries,
                r.institutions,
                r.authorships,
                r.field,
                r.domain,
                r.work_type,
                r.language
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

    #[test]
    fn catalogue_is_consistent() {
        assert_eq!(CATALOG.len(), 18);
        for d in &CATALOG {
            assert!(!d.tiers.is_empty() && d.tiers.windows(2).all(|w| w[0] < w[1]), "{}", d.key);
        }
        let mut keys: Vec<&str> = CATALOG.iter().map(|d| d.key).collect();
        keys.sort_unstable();
        keys.dedup();
        assert_eq!(keys.len(), 18);
    }

    #[test]
    fn continents_follow_the_usual_assignment() {
        for (code, continent) in [
            ("TR", "AS"), ("RU", "AS"), ("CY", "AS"), ("GE", "AS"), ("KZ", "AS"), ("JP", "AS"), ("IN", "AS"),
            ("EG", "AF"), ("ZA", "AF"), ("NG", "AF"),
            ("DE", "EU"), ("GB", "EU"), ("UA", "EU"), ("IS", "EU"),
            ("MX", "NA"), ("US", "NA"), ("CA", "NA"), ("GT", "NA"), ("CU", "NA"), ("JM", "NA"), ("PA", "NA"),
            ("BR", "SA"), ("AR", "SA"), ("CO", "SA"),
            ("AU", "OC"), ("NZ", "OC"), ("FJ", "OC"),
        ] {
            assert_eq!(continent_of(code), Some(continent), "{code}");
        }
        assert_eq!(continent_of("tr"), Some("AS"), "case does not matter");
        assert_eq!(continent_of("AQ"), None, "Antarctica is not counted");
        assert_eq!(continent_of("XX"), None);
        assert_eq!(continent_of(""), None);
    }

    #[test]
    fn every_country_code_has_one_continent() {
        let mut seen: HashMap<&str, &str> = HashMap::new();
        for (continent, list) in CONTINENTS {
            for code in list.split_whitespace() {
                assert_eq!(code.len(), 2, "{code}");
                assert!(seen.insert(code, continent).is_none(), "{code} is listed twice");
            }
        }
        // a sample of every ISO code that matters for the reach milestones is present
        assert!(seen.len() > 230, "{}", seen.len());
    }

    #[test]
    fn the_first_evaluation_fills_the_past_silently() {
        let (dir, conn) = temp_db("silent");
        snap(&conn, "2026-03-01T10:00:00Z", 12, 3, 1);
        citing(&conn, Row { id: "W1", article: "k1", date: "2024-05-01", countries: "DE,FR,TR,US,BR", authorships: other_author(), ..Row::default() });
        let fresh = evaluate_and_record(&conn, "P", ME, t("2026-03-02T00:00:00Z")).expect("evaluate");
        assert!(fresh.is_empty(), "the past is not announced");
        assert!(has(&conn, "citations", 10) && has(&conn, "first_citation", 1) && has(&conn, "countries", 5));
        assert!(rows(&conn).iter().all(|(_, _, seen, _)| *seen), "everything is seen");
        assert_eq!(db::unread_events(&conn).expect("n"), 2, "one summary per source");
        assert_eq!(event_kinds(&conn), ["milestone_initial", "milestone_initial"]);
        let n: i64 = conn
            .query_row("SELECT COUNT(*) FROM milestones WHERE before_tracking=1", [], |r| r.get(0))
            .expect("count");
        assert!(n >= 3, "citations, first_citation and i10 were there from the first snapshot: {n}");
        assert!(db::get_state(&conn, "milestones_init:P:scholar").expect("s").is_some());
        assert!(db::get_state(&conn, "milestones_init:P:openalex").expect("s").is_some());
        drop(conn);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn a_later_tier_is_one_event_and_a_second_run_adds_nothing() {
        let (dir, conn) = temp_db("later");
        snap(&conn, "2026-03-01T10:00:00Z", 8, 3, 0);
        assert!(evaluate_and_record(&conn, "P", ME, t("2026-03-01T11:00:00Z")).expect("first").is_empty());
        assert!(rows(&conn).iter().all(|(k, _, _, _)| k == "first_citation" || k == "cited_articles" || k == "distinct_years"));

        snap(&conn, "2026-04-01T10:00:00Z", 55, 6, 2);
        let now = t("2026-04-01T10:05:00Z");
        let fresh = evaluate_and_record(&conn, "P", ME, now).expect("second");
        let got: Vec<(String, i64)> = fresh.iter().map(|m| (m.key.clone(), m.tier)).collect();
        for want in [("citations", 10), ("citations", 50), ("h_index", 5), ("i10_index", 1)] {
            assert!(got.contains(&(want.0.to_string(), want.1)), "{want:?} in {got:?}");
        }
        let (seen, observed): (i64, String) = conn
            .query_row("SELECT seen, observed_at FROM milestones WHERE key='citations' AND tier=50", [], |r| Ok((r.get(0)?, r.get(1)?)))
            .expect("row");
        assert_eq!((seen, observed.as_str()), (0, "2026-04-01T10:05:00Z"));
        assert_eq!(db::list_events(&conn).expect("events").iter().filter(|e| e.kind == "milestone").count(), fresh.len());
        let ev = db::list_events(&conn).expect("events").into_iter().find(|e| e.kind == "milestone" && e.data["key"] == "citations").expect("event");
        assert!(ev.data["tier"] == 10 || ev.data["tier"] == 50);

        let again = evaluate_and_record(&conn, "P", ME, now + Duration::minutes(5)).expect("third");
        assert!(again.is_empty(), "idempotent");
        assert_eq!(db::list_events(&conn).expect("events").iter().filter(|e| e.kind == "milestone").count(), fresh.len());
        drop(conn);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn scholar_tiers_found_in_older_snapshots_take_their_date() {
        let (dir, conn) = temp_db("dates");
        snap(&conn, "2026-01-01T10:00:00Z", 4, 2, 0);
        snap(&conn, "2026-02-01T10:00:00Z", 11, 3, 1);
        snap(&conn, "2026-03-01T10:00:00Z", 14, 3, 1);
        evaluate_and_record(&conn, "P", ME, t("2026-03-02T00:00:00Z")).expect("evaluate");
        let (obs, before, seen): (Option<String>, i64, i64) = conn
            .query_row("SELECT observed_at, before_tracking, seen FROM milestones WHERE key='citations' AND tier=10", [], |r| {
                Ok((r.get(0)?, r.get(1)?, r.get(2)?))
            })
            .expect("row");
        assert_eq!((obs.as_deref(), before, seen), (Some("2026-02-01T10:00:00Z"), 0, 1));
        let (obs, before): (Option<String>, i64) = conn
            .query_row("SELECT observed_at, before_tracking FROM milestones WHERE key='first_citation'", [], |r| Ok((r.get(0)?, r.get(1)?)))
            .expect("row");
        assert_eq!((obs, before), (None, 1), "the first snapshot already had it");
        drop(conn);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn a_value_that_falls_back_takes_nothing_away_and_announces_nothing() {
        let (dir, conn) = temp_db("noundo");
        snap(&conn, "2026-03-01T10:00:00Z", 3, 1, 0);
        evaluate_and_record(&conn, "P", ME, t("2026-03-01T11:00:00Z")).expect("baseline");
        snap(&conn, "2026-04-01T10:00:00Z", 60, 5, 1);
        assert!(!evaluate_and_record(&conn, "P", ME, t("2026-04-01T11:00:00Z")).expect("up").is_empty());
        snap(&conn, "2026-05-01T10:00:00Z", 40, 4, 1);
        assert!(evaluate_and_record(&conn, "P", ME, t("2026-05-01T11:00:00Z")).expect("down").is_empty());
        assert!(has(&conn, "citations", 50) && has(&conn, "h_index", 5));
        snap(&conn, "2026-06-01T10:00:00Z", 70, 5, 1);
        assert!(evaluate_and_record(&conn, "P", ME, t("2026-06-01T11:00:00Z")).expect("up again").is_empty(), "no re-announcement");
        let st = state(&conn, "P", ME, t("2026-06-01T12:00:00Z")).expect("state");
        let c = st.items.iter().find(|i| i.key == "citations").expect("citations");
        assert_eq!((c.tier, c.value), (50, 70));
        drop(conn);
        let _ = std::fs::remove_dir_all(&dir);
    }

    fn reach_db(tag: &str) -> (std::path::PathBuf, Connection) {
        let (dir, conn) = temp_db(tag);
        snap(&conn, "2026-03-01T10:00:00Z", 3, 1, 0);
        (dir, conn)
    }

    fn value_of(conn: &Connection, key: &str) -> i64 {
        let (_, values) = evaluate(conn, "P", ME, t("2026-12-01T00:00:00Z")).expect("evaluate");
        values.get(key).copied().unwrap_or(-1)
    }

    #[test]
    fn self_citations_are_left_out_of_countries_and_institutions() {
        let (dir, conn) = reach_db("self");
        let me = format!(r#"[{{"n":"Ada Example","o":"{ME}","i":["I9"]}}]"#);
        citing(&conn, Row { id: "W1", article: "k1", date: "2024-01-10", countries: "DE,FR", institutions: r#"[{"i":"I1","n":"Uni one","c":"DE"}]"#, authorships: other_author(), ..Row::default() });
        citing(&conn, Row { id: "W2", article: "k1", date: "2024-02-10", countries: "JP,IN,CN", institutions: r#"[{"i":"I9","n":"My uni","c":"JP"}]"#, authorships: &me, ..Row::default() });
        // same name, no ORCID: a self-citation by name
        citing(&conn, Row { id: "W3", article: "k1", date: "2024-03-10", countries: "BR", institutions: r#"[{"i":"I8","n":"Name uni","c":"BR"}]"#, authorships: r#"[{"n":"Ada Example","o":"","i":[]}]"#, ..Row::default() });
        evaluate_and_record(&conn, "P", ME, t("2026-03-02T00:00:00Z")).expect("evaluate");
        assert_eq!(value_of(&conn, "countries"), 2, "DE and FR only");
        assert_eq!(value_of(&conn, "institutions"), 1);
        assert_eq!(value_of(&conn, "continents"), 1);
        assert_eq!(value_of(&conn, "independent_first"), 1);
        drop(conn);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn evidence_is_the_work_that_completes_the_tier() {
        let (dir, conn) = reach_db("evidence");
        evaluate_and_record(&conn, "P", ME, t("2026-03-02T00:00:00Z")).expect("baseline without citing works");
        // five countries, one more work each; the fifth (in date order) completes the tier
        for (i, (cc, date, precision)) in [("DE", "2023-01-05", "day"), ("FR", "2023-02", "month"), ("TR", "2023-03-09", "day"), ("US", "2024", "year"), ("BR", "2024-06-01", "month")].into_iter().enumerate() {
            citing(&conn, Row { id: &format!("W{i}"), article: "k1", date, precision, countries: cc, authorships: other_author(), field: "Physics", domain: "Physical Sciences", language: "en", ..Row::default() });
        }
        let fresh = evaluate_and_record(&conn, "P", ME, t("2026-03-03T00:00:00Z")).expect("evaluate");
        assert!(fresh.is_empty(), "the first OpenAlex evaluation is silent even though the Scholar one ran before");
        let (date, precision): (String, String) = conn
            .query_row("SELECT evidence_date, evidence_precision FROM milestones WHERE key='countries' AND tier=5", [], |r| Ok((r.get(0)?, r.get(1)?)))
            .expect("row");
        assert_eq!((date.as_str(), precision.as_str()), ("2024-06-01", "month"));
        let (date, precision): (String, String) = conn
            .query_row("SELECT evidence_date, evidence_precision FROM milestones WHERE key='independent_first'", [], |r| Ok((r.get(0)?, r.get(1)?)))
            .expect("row");
        assert_eq!((date.as_str(), precision.as_str()), ("2023-01-05", "day"), "a single-tier milestone: the first fitting work");
        for (key, tier, want) in [("continents", 2, "2023-03-09"), ("continents", 4, "2024-06-01")] {
            let date: String = conn
                .query_row("SELECT evidence_date FROM milestones WHERE key=?1 AND tier=?2", params![key, tier], |r| r.get(0))
                .expect("row");
            assert_eq!(date, want, "{key} {tier}");
        }
        drop(conn);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn continents_count_distinct_continents_of_the_countries() {
        let (dir, conn) = reach_db("continents");
        citing(&conn, Row { id: "W1", article: "k1", date: "2023-01-05", countries: "DE,FR", authorships: other_author(), ..Row::default() });
        citing(&conn, Row { id: "W2", article: "k1", date: "2023-02-05", countries: "TR,RU", authorships: other_author(), ..Row::default() });
        citing(&conn, Row { id: "W3", article: "k1", date: "2023-03-05", countries: "EG,MX,AQ", authorships: other_author(), ..Row::default() });
        evaluate_and_record(&conn, "P", ME, t("2026-03-02T00:00:00Z")).expect("evaluate");
        assert_eq!(value_of(&conn, "continents"), 4, "EU, AS, AF, NA");
        assert!(has(&conn, "continents", 2) && has(&conn, "continents", 4) && !has(&conn, "continents", 6));
        let date: String = conn
            .query_row("SELECT evidence_date FROM milestones WHERE key='continents' AND tier=4", [], |r| r.get(0))
            .expect("row");
        assert_eq!(date, "2023-03-05");
        drop(conn);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn long_lived_and_early_echo() {
        let (dir, conn) = reach_db("time");
        // k1 is from 2018, k2 from 2020
        citing(&conn, Row { id: "W1", article: "k1", date: "2019-06-01", authorships: other_author(), ..Row::default() });
        citing(&conn, Row { id: "W2", article: "k1", date: "2024-02-01", authorships: other_author(), ..Row::default() });
        citing(&conn, Row { id: "W3", article: "k2", date: "2021-03-01", authorships: other_author(), ..Row::default() });
        let me = format!(r#"[{{"n":"Ada Example","o":"{ME}","i":[]}}]"#);
        // a self-citation 12 years later must not count
        citing(&conn, Row { id: "W4", article: "k1", date: "2030-01-01", authorships: &me, ..Row::default() });
        evaluate_and_record(&conn, "P", ME, t("2026-03-02T00:00:00Z")).expect("evaluate");
        assert_eq!(value_of(&conn, "long_lived"), 6, "2024 - 2018");
        assert!(has(&conn, "long_lived", 5) && !has(&conn, "long_lived", 10));
        let date: String = conn
            .query_row("SELECT evidence_date FROM milestones WHERE key='long_lived' AND tier=5", [], |r| r.get(0))
            .expect("row");
        assert_eq!(date, "2024-02-01");
        // W1 (2019 cites a 2018 article) and W3 (2021 cites a 2020 article) are early echoes
        assert!(has(&conn, "early_echo", 1));
        assert_eq!(value_of(&conn, "early_echo"), 2);
        let date: String = conn
            .query_row("SELECT evidence_date FROM milestones WHERE key='early_echo'", [], |r| r.get(0))
            .expect("row");
        assert_eq!(date, "2019-06-01");

        // a coauthor's work is not an early echo (independent only) but it counts for long_lived
        let (dir2, conn2) = reach_db("time2");
        citing(&conn2, Row { id: "W5", article: "k1", date: "2019-01-01", authorships: r#"[{"n":"C Sample","o":"","i":[]}]"#, ..Row::default() });
        citing(&conn2, Row { id: "W6", article: "k1", date: "2034-01-01", authorships: r#"[{"n":"C Sample","o":"","i":[]}]"#, ..Row::default() });
        evaluate_and_record(&conn2, "P", ME, t("2026-03-02T00:00:00Z")).expect("evaluate");
        assert!(!has(&conn2, "early_echo", 1));
        assert!(has(&conn2, "long_lived", 15));
        drop((conn, conn2));
        let _ = std::fs::remove_dir_all(&dir);
        let _ = std::fs::remove_dir_all(&dir2);
    }

    #[test]
    fn work_types_languages_fields_and_domains() {
        let (dir, conn) = reach_db("types");
        let kinds = [
            ("W1", "review", "en", "Physics", "Physical Sciences"),
            ("W2", "book-chapter", "de", "Chemistry", "Physical Sciences"),
            ("W3", "dissertation", "tr", "Medicine", "Health Sciences"),
            ("W4", "article", "en", "Economics", "Social Sciences"),
            ("W5", "article", "", "Ecology", "Life Sciences"),
        ];
        for (i, (id, wt, lang, field, domain)) in kinds.into_iter().enumerate() {
            citing(&conn, Row { id, article: "k1", date: &format!("2024-0{}-01", i + 1), authorships: other_author(), work_type: wt, language: lang, field, domain, ..Row::default() });
        }
        evaluate_and_record(&conn, "P", ME, t("2026-03-02T00:00:00Z")).expect("evaluate");
        for key in ["cited_in_review", "cited_in_book", "cited_in_thesis"] {
            assert!(has(&conn, key, 1), "{key}");
        }
        assert_eq!(value_of(&conn, "languages"), 3);
        assert!(has(&conn, "languages", 3) && !has(&conn, "languages", 4));
        assert_eq!(value_of(&conn, "fields"), 5);
        assert!(has(&conn, "fields", 3) && !has(&conn, "fields", 6));
        assert!(has(&conn, "domains", 4), "four domains");
        drop(conn);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn openalex_milestones_wait_for_a_running_scan_and_for_a_citing_work() {
        let (dir, conn) = reach_db("scan");
        evaluate_and_record(&conn, "P", ME, t("2026-03-02T00:00:00Z")).expect("evaluate");
        assert!(db::get_state(&conn, "milestones_init:P:openalex").expect("s").is_none(), "no citing work yet");
        conn.execute("INSERT INTO backfill_runs(started_at, status, total) VALUES ('2026-03-02T00:00:00Z','running',3)", []).expect("run");
        citing(&conn, Row { id: "W1", article: "k1", date: "2024-01-01", countries: "DE,FR,TR,US,BR", authorships: other_author(), ..Row::default() });
        evaluate_and_record(&conn, "P", ME, t("2026-03-02T01:00:00Z")).expect("evaluate during a scan");
        assert!(db::get_state(&conn, "milestones_init:P:openalex").expect("s").is_none(), "still scanning");
        conn.execute("UPDATE backfill_runs SET status='done', finished_at='2026-03-02T02:00:00Z'", []).expect("finish");
        let fresh = evaluate_and_record(&conn, "P", ME, t("2026-03-02T03:00:00Z")).expect("after the scan");
        assert!(fresh.is_empty(), "what the first scan found is silent");
        assert!(has(&conn, "countries", 5));
        drop(conn);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn state_lists_the_highest_tier_and_the_unseen_ones_and_marking_works() {
        let (dir, conn) = temp_db("state");
        snap(&conn, "2026-03-01T10:00:00Z", 3, 1, 0);
        evaluate_and_record(&conn, "P", ME, t("2026-03-01T11:00:00Z")).expect("baseline");
        snap(&conn, "2026-04-01T10:00:00Z", 120, 5, 1);
        let st = state(&conn, "P", ME, t("2026-04-01T11:00:00Z")).expect("state");
        let c = st.items.iter().find(|i| i.key == "citations").expect("citations");
        assert_eq!((c.tier, c.tiers.len(), c.source.as_str(), c.category.as_str()), (100, 9, "scholar", "scholar"));
        assert_eq!(st.items.iter().filter(|i| i.key == "citations").count(), 1);
        let pending_cit: Vec<i64> = st.pending.iter().filter(|i| i.key == "citations").map(|i| i.tier).collect();
        assert_eq!(pending_cit, [10, 50, 100]);
        assert!(st.pending.windows(2).all(|w| w[0].observed_at <= w[1].observed_at), "oldest first");
        mark_seen(&conn, "P", &[MilestoneRef { key: "citations".into(), tier: 10 }, MilestoneRef { key: "citations".into(), tier: 50 }]).expect("mark");
        let st = state(&conn, "P", ME, t("2026-04-01T12:00:00Z")).expect("state");
        assert_eq!(st.pending.iter().filter(|i| i.key == "citations").map(|i| i.tier).collect::<Vec<_>>(), [100]);
        assert!(!st.items.iter().find(|i| i.key == "citations").expect("c").seen);
        // another profile sees nothing of it
        assert!(state(&conn, "other", ME, t("2026-04-01T12:00:00Z")).expect("other").items.is_empty());
        drop(conn);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn clear_all_removes_milestones_and_their_state() {
        let (dir, mut conn) = temp_db("clear");
        snap(&conn, "2026-03-01T10:00:00Z", 12, 3, 1);
        evaluate_and_record(&conn, "P", ME, t("2026-03-01T11:00:00Z")).expect("evaluate");
        assert!(!rows(&conn).is_empty());
        db::clear_all(&mut conn).expect("clear");
        assert!(rows(&conn).is_empty());
        assert!(db::get_state(&conn, "milestones_init:P:scholar").expect("s").is_none());
        // the next evaluation of a new profile fills silently again
        snap(&conn, "2026-05-01T10:00:00Z", 12, 3, 1);
        assert!(evaluate_and_record(&conn, "P", ME, t("2026-05-01T11:00:00Z")).expect("again").is_empty());
        drop(conn);
        let _ = std::fs::remove_dir_all(&dir);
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
