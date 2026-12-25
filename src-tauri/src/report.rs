//! PDF citation report: the data (this file) and the printing (`pdf`). The report page
//! (`ui/report.html`) builds the document from the JSON made here, in a hidden window, and
//! WebView2 prints that window to an A4 PDF.

use std::collections::HashMap;
use std::sync::Mutex;

use chrono::{Duration, NaiveDate};
use rusqlite::Connection;
use serde::{Deserialize, Serialize};

use crate::db;

#[derive(Debug, Clone, Deserialize)]
pub struct ReportOptions {
    pub from: String,
    pub to: String,
    pub lang: String,
    pub include_citing: bool,
    /// Charts to print: "trend", "period", "article", "index", "calendar", "dist"; and the optional
    /// citing-works sections "citgeo" (countries and institutions), "citfields", "citself".
    #[serde(default)]
    pub charts: Vec<String>,
}

/// Chart ids the report knows.
pub const CHART_IDS: [&str; 10] = ["trend", "period", "article", "index", "calendar", "dist", "citgeo", "citfields", "citself", "citojp"];

/// The citing-works sections of the report (made with the report's own period, all articles, self-citations counted).
#[derive(Debug, Clone, Serialize, Default)]
pub struct CitersReport {
    pub countries: Option<crate::citers::EntityReport>,
    pub institutions: Option<crate::citers::EntityReport>,
    pub fields: Option<crate::citers::Fields>,
    pub who: Option<crate::citers::Who>,
    pub ojp: Option<crate::citers::OjpReport>,
}

#[derive(Debug)]
pub enum ReportError {
    /// Start after end, or an unreadable date.
    Range,
    /// No snapshot at or before the end of the range.
    NoData,
    Other(String),
}

impl From<anyhow::Error> for ReportError {
    fn from(e: anyhow::Error) -> Self {
        ReportError::Other(format!("{e:#}"))
    }
}

#[derive(Debug, Clone, Serialize, PartialEq)]
pub struct Summary {
    pub cit_all: i64,
    pub cit_since: i64,
    pub since_year: i64,
    pub h_all: i64,
    pub i10_all: i64,
    /// Changes between the baseline snapshot and the last snapshot of the range.
    pub change_all: i64,
    pub change_since: i64,
    pub change_h: i64,
    pub change_i10: i64,
    /// Time of the snapshot the figures belong to.
    pub end_at: String,
    /// Time of the baseline snapshot (`None` when there was none).
    pub start_at: Option<String>,
    /// No snapshot before the range: the first snapshot is the baseline and the change is partial.
    pub baseline_is_first: bool,
}

#[derive(Debug, Clone, Serialize, PartialEq)]
pub struct ReportArticle {
    pub title: String,
    pub year: Option<i64>,
    pub citations: i64,
    pub gain: i64,
}

#[derive(Debug, Clone, Serialize, PartialEq)]
pub struct ReportCiting {
    #[serde(skip)]
    pub id: String,
    pub date: String,
    pub title: String,
    pub venue: String,
    pub article: String,
    pub ojp: Option<u8>,
    pub ojp_state: crate::ojp::State,
    pub ojp_field: String,
    pub ojp_n: u32,
}

#[derive(Debug, Clone, Serialize)]
pub struct ReportData {
    /// "report" (the report window also prints the citation file, `kind: "citation_file"`).
    pub kind: &'static str,
    pub lang: String,
    pub profile_name: String,
    pub orcid: String,
    pub from: String,
    pub to: String,
    pub generated: String,
    pub include_citing: bool,
    /// The charts that were asked for, in the order of [`CHART_IDS`].
    pub charts: Vec<String>,
    pub summary: Summary,
    pub articles: Vec<ReportArticle>,
    /// (timestamp, total citations) of the snapshots inside the range, baseline first.
    pub series: Vec<(String, i64)>,
    pub yearly: Vec<(i32, i64)>,
    pub citing: Vec<ReportCiting>,
    /// Distinct citing works in the range (one per `citing_id`, however many articles they cite).
    pub citing_total: usize,
    /// Of those, the self-citations (they stay in the list).
    pub citing_self: usize,
    /// The data of the Analysis page (same builders), only when charts were asked for.
    pub analysis: Option<crate::insights::Analysis>,
    /// The data of the optional citing-works sections, only when one was asked for.
    pub citers: Option<CitersReport>,
    /// OJP constants (edition, window, thresholds, dataset version and DOI) for the report texts.
    pub ojp_meta: crate::ojp::Meta,
}

pub fn parse_day(s: &str) -> Option<NaiveDate> {
    NaiveDate::parse_from_str(s.trim(), "%Y-%m-%d").ok()
}

/// A citing work belongs to the range when the period its date names overlaps it
/// (a work dated only by month or year counts when that month / year touches the range).
pub fn in_range(date: &str, precision: &str, from: NaiveDate, to: NaiveDate) -> bool {
    let (from_s, to_s) = (from.format("%Y-%m-%d").to_string(), to.format("%Y-%m-%d").to_string());
    match precision {
        "day" => date >= from_s.as_str() && date <= to_s.as_str(),
        "month" => date >= &from_s[..7] && date <= &to_s[..7],
        _ => date >= &from_s[..4] && date <= &to_s[..4],
    }
}

/// One entry per citing work: a work that cites several articles is a single row listing them all.
fn merge_citing(rows: &[db::CitingRow], from: NaiveDate, to: NaiveDate) -> Vec<ReportCiting> {
    let mut out: Vec<ReportCiting> = Vec::new();
    let mut at: HashMap<&str, usize> = HashMap::new();
    for c in rows.iter().filter(|c| in_range(&c.date, &c.precision, from, to)) {
        match at.get(c.citing_id.as_str()) {
            Some(&i) => {
                let r = &mut out[i];
                if !c.article_title.is_empty() && !r.article.split("; ").any(|a| a == c.article_title) {
                    if !r.article.is_empty() {
                        r.article.push_str("; ");
                    }
                    r.article.push_str(&c.article_title);
                }
            }
            None => {
                at.insert(c.citing_id.as_str(), out.len());
                out.push(ReportCiting {
                    id: c.citing_id.clone(),
                    date: c.date.clone(),
                    title: c.title.clone(),
                    venue: c.venue.clone(),
                    article: c.article_title.clone(),
                    ojp: c.ojp,
                    ojp_state: c.ojp_state,
                    ojp_field: c.ojp_field.clone(),
                    ojp_n: c.ojp_n,
                });
            }
        }
    }
    out
}

pub fn build(
    conn: &Connection,
    opts: &ReportOptions,
    orcid: &str,
    generated: &str,
) -> Result<ReportData, ReportError> {
    let (Some(from), Some(to)) = (parse_day(&opts.from), parse_day(&opts.to)) else {
        return Err(ReportError::Range);
    };
    if from > to {
        return Err(ReportError::Range);
    }
    let start = db::local_day_start_utc(from);
    let end = db::local_day_start_utc(to + Duration::days(1));
    // Last snapshot of the range; a snapshot taken exactly at the next midnight is not part of it.
    let end_snap = db::snapshot_at_or_before(conn, end - Duration::seconds(1))?.ok_or(ReportError::NoData)?;
    let before = db::snapshot_at_or_before(conn, start - Duration::seconds(1))?;
    let (base, baseline_is_first) = match before {
        Some(s) => (Some(s), false),
        None => {
            let first = db::earliest_snapshot(conn)?.filter(|f| f.id != end_snap.id);
            (first, true)
        }
    };
    let base_map: HashMap<String, i64> = match &base {
        Some(b) => db::article_map_at(conn, b.id)?,
        None => HashMap::new(),
    };
    let articles = db::article_citations_in(conn, end_snap.id)?;
    let years: HashMap<String, Option<i64>> = {
        let mut st = conn.prepare("SELECT article_key, year FROM articles").map_err(anyhow::Error::from)?;
        let rows = st
            .query_map([], |r| Ok((r.get::<_, String>(0)?, r.get::<_, Option<i64>>(1)?)))
            .map_err(anyhow::Error::from)?;
        rows.collect::<rusqlite::Result<HashMap<_, _>>>().map_err(anyhow::Error::from)?
    };
    let report_articles: Vec<ReportArticle> = articles
        .iter()
        .map(|(k, t, c)| ReportArticle {
            title: t.clone(),
            year: years.get(k).copied().flatten(),
            citations: *c,
            gain: if base.is_some() { c - base_map.get(k).copied().unwrap_or(0) } else { 0 },
        })
        .collect();

    let (start_s, end_s) = (db::ts(start), db::ts(end));
    let mut series: Vec<(String, i64)> = Vec::new();
    if let Some(b) = &base {
        series.push((b.fetched_at.clone(), b.cit_all));
    }
    for p in db::time_series(conn)? {
        if p.t >= start_s && p.t < end_s && base.as_ref().is_none_or(|b| p.t > b.fetched_at) {
            series.push((p.t, p.cit_all));
        }
    }
    let b = base.as_ref();
    let summary = Summary {
        cit_all: end_snap.cit_all,
        cit_since: end_snap.cit_since,
        since_year: end_snap.since_year,
        h_all: end_snap.h_all,
        i10_all: end_snap.i10_all,
        change_all: b.map_or(0, |b| end_snap.cit_all - b.cit_all),
        change_since: b.map_or(0, |b| end_snap.cit_since - b.cit_since),
        change_h: b.map_or(0, |b| end_snap.h_all - b.h_all),
        change_i10: b.map_or(0, |b| end_snap.i10_all - b.i10_all),
        end_at: end_snap.fetched_at.clone(),
        start_at: b.map(|b| b.fetched_at.clone()),
        baseline_is_first,
    };

    let mut citing: Vec<ReportCiting> = Vec::new();
    let mut citing_total = 0usize;
    let mut citing_self = 0usize;
    if opts.include_citing {
        use chrono::Datelike;
        let rows = db::citing_works(conn)?;
        citing = merge_citing(&rows, from, to);
        citing_total = citing.len();
        // Self-citations stay in the list (it is a log of every work that cites); only their count is told.
        let flags = crate::citers::flags(conn, orcid, chrono::Local::now().year())?;
        citing_self = citing.iter().filter(|c| flags.get(&c.id).is_some_and(|f| f.0)).count();
    }
    let charts: Vec<String> =
        CHART_IDS.iter().filter(|id| opts.charts.iter().any(|c| c == **id)).map(|id| id.to_string()).collect();
    let wants = |id: &str| charts.iter().any(|c| c == id);
    let citers = if wants("citgeo") || wants("citfields") || wants("citself") || wants("citojp") {
        use chrono::Datelike;
        let year = chrono::Local::now().year();
        let f = || crate::citers::Filter { from: opts.from.trim().to_string(), to: opts.to.trim().to_string(), article: String::new(), exclude_self: true };
        Some(CitersReport {
            countries: if wants("citgeo") { Some(crate::citers::build_countries(conn, orcid, year, f())?) } else { None },
            institutions: if wants("citgeo") { Some(crate::citers::build_institutions(conn, orcid, year, f())?) } else { None },
            fields: if wants("citfields") { Some(crate::citers::build_fields(conn, orcid, year, f())?) } else { None },
            who: if wants("citself") { Some(crate::citers::build_who(conn, orcid, year, f())?) } else { None },
            ojp: if wants("citojp") { Some(crate::citers::build_ojp(conn, orcid, year, f())?) } else { None },
        })
    } else {
        None
    };
    let analysis = if charts.iter().all(|c| c.starts_with("cit")) {
        None
    } else {
        Some(crate::insights::build_analysis(conn, chrono::Utc::now(), chrono::Local::now().date_naive(), Some((from, to)))?)
    };
    Ok(ReportData {
        kind: "report",
        lang: opts.lang.clone(),
        profile_name: end_snap.name.clone(),
        orcid: orcid.to_string(),
        from: opts.from.trim().to_string(),
        to: opts.to.trim().to_string(),
        generated: generated.to_string(),
        include_citing: opts.include_citing,
        charts,
        summary,
        articles: report_articles,
        series,
        yearly: db::yearly_for(conn, end_snap.id)?,
        citing,
        citing_total,
        citing_self,
        analysis,
        citers,
        ojp_meta: crate::ojp::meta(),
    })
}

/// The report job: the JSON the report window asks for and the signal that it has rendered.
#[derive(Default)]
pub struct Job {
    pub payload: Mutex<Option<String>>,
    pub ready: Mutex<Option<tokio::sync::oneshot::Sender<()>>>,
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::scholar::{Article, ProfileData, Stats};
    use chrono::{DateTime, Utc};

    fn day(s: &str) -> NaiveDate {
        parse_day(s).expect("day")
    }

    #[test]
    fn citing_dates_overlap_the_range_by_their_precision() {
        let (a, b) = (day("2026-03-15"), day("2026-06-10"));
        assert!(in_range("2026-03-15", "day", a, b));
        assert!(in_range("2026-06-10", "day", a, b));
        assert!(!in_range("2026-03-14", "day", a, b));
        assert!(!in_range("2026-06-11", "day", a, b));
        // months and years that touch the range count
        assert!(in_range("2026-03", "month", a, b));
        assert!(in_range("2026-06", "month", a, b));
        assert!(!in_range("2026-02", "month", a, b));
        assert!(!in_range("2026-07", "month", a, b));
        assert!(in_range("2026", "year", a, b));
        assert!(!in_range("2025", "year", a, b));
    }

    fn art(key: &str, title: &str, c: i64) -> Article {
        Article {
            key: key.into(),
            title: title.into(),
            authors: "A. Author".into(),
            venue: "Journal".into(),
            year: Some(2020),
            citations: c,
            url: String::new(),
            cites_ids: String::new(),
        }
    }

    fn data(total_a: i64, total_b: i64, h: i64) -> ProfileData {
        let total = total_a + total_b;
        ProfileData {
            name: "Test Person".into(),
            stats: Stats { cit_all: total, cit_since: total, h_all: h, h_since: h, i10_all: 1, i10_since: 1, since_year: 2021 },
            articles: vec![art("a", "Alpha study", total_a), art("b", "Beta study", total_b)],
            yearly: vec![(2025, 3), (2026, total - 3)],
        }
    }

    #[test]
    fn report_uses_snapshots_inside_and_before_the_range() {
        let dir = std::env::temp_dir().join(format!("sct-report-test-{}", std::process::id()));
        std::fs::create_dir_all(&dir).expect("dir");
        let mut conn = db::open(&dir.join("r.db")).expect("db");
        let at = |s: &str| -> DateTime<Utc> { db::parse_ts(s).expect("ts") };
        db::insert_snapshot(&mut conn, "P", at("2026-01-10T12:00:00Z"), &data(10, 5, 2)).expect("s1");
        db::insert_snapshot(&mut conn, "P", at("2026-03-10T12:00:00Z"), &data(14, 6, 3)).expect("second");
        db::insert_snapshot(&mut conn, "P", at("2026-05-10T12:00:00Z"), &data(20, 6, 3)).expect("s3");
        db::insert_snapshot(&mut conn, "P", at("2026-09-10T12:00:00Z"), &data(99, 6, 4)).expect("s4");
        let opts = ReportOptions {
            from: "2026-02-01".into(),
            to: "2026-06-30".into(),
            lang: "en".into(),
            include_citing: true,
            charts: vec!["trend".into(), "bogus".into(), "dist".into()],
        };
        let r = build(&conn, &opts, "0000-0002-1825-0097", "2026-11-22 10:00").expect("report");
        // the range ends before snapshot 4; the baseline is snapshot 1 (before the range)
        assert_eq!(r.summary.cit_all, 26);
        assert_eq!(r.summary.change_all, 26 - 15);
        assert_eq!(r.summary.change_h, 1);
        assert!(!r.summary.baseline_is_first);
        let alpha = r.articles.iter().find(|a| a.title == "Alpha study").expect("alpha");
        assert_eq!((alpha.citations, alpha.gain), (20, 10));
        // baseline + the two snapshots inside the range
        assert_eq!(r.series.len(), 3);
        assert_eq!(r.series[0].1, 15);
        // only known charts are kept, in the order of the report; the analysis data comes with them
        assert_eq!(r.charts, vec!["trend".to_string(), "dist".to_string()]);
        assert!(r.analysis.as_ref().is_some_and(|a| a.trend.has_data));

        // the citing-works sections need no analysis data and come with their own block
        let only_cit = ReportOptions { charts: vec!["citself".into(), "citgeo".into()], ..opts.clone() };
        let rc = build(&conn, &only_cit, "0000-0002-1825-0097", "x").expect("report");
        assert_eq!(rc.charts, vec!["citgeo".to_string(), "citself".to_string()]);
        assert!(rc.analysis.is_none());
        let cit = rc.citers.expect("citers");
        assert!(cit.countries.is_some() && cit.institutions.is_some() && cit.who.is_some() && cit.fields.is_none());

        // a range that starts before every snapshot: the first snapshot is the baseline
        let early = ReportOptions { from: "2025-01-01".into(), to: "2026-04-01".into(), charts: Vec::new(), ..opts.clone() };
        let r2 = build(&conn, &early, "", "x").expect("report");
        assert!(r2.analysis.is_none() && r2.charts.is_empty() && r2.citers.is_none());
        assert!(r2.summary.baseline_is_first);
        assert_eq!(r2.summary.cit_all, 20);
        assert_eq!(r2.summary.change_all, 20 - 15);

        // nothing at or before the end
        let none = ReportOptions { from: "2024-01-01".into(), to: "2024-02-01".into(), ..opts.clone() };
        assert!(matches!(build(&conn, &none, "", "x"), Err(ReportError::NoData)));
        // reversed range
        let rev = ReportOptions { from: "2026-06-30".into(), to: "2026-02-01".into(), ..opts };
        assert!(matches!(build(&conn, &rev, "", "x"), Err(ReportError::Range)));
        drop(conn);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn a_work_citing_two_articles_is_counted_once() {
        let (from, to) = (day("2026-01-01"), day("2026-12-31"));
        let row = |id: &str, art: &str, date: &str| db::CitingRow {
            citing_id: id.into(),
            title: format!("Work {id}"),
            article_title: art.into(),
            date: date.into(),
            precision: "day".into(),
            ..db::CitingRow::default()
        };
        let rows = vec![
            row("W1", "Alpha study", "2026-05-01"),
            row("W1", "Beta study", "2026-05-01"),
            row("W1", "Alpha study", "2026-05-01"),
            row("W2", "Alpha study", "2026-06-01"),
            row("W3", "Beta study", "2025-06-01"),
        ];
        let merged = merge_citing(&rows, from, to);
        assert_eq!(merged.len(), 2);
        assert_eq!(merged[0].article, "Alpha study; Beta study");
        assert_eq!(merged[1].article, "Alpha study");
    }
}
