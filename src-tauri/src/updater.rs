//! In-app updates through the Tauri updater plugin.
//!
//! The app checks the GitHub release feed (`latest.json`) about a minute after start and then
//! every six hours (when "check automatically" is on). Background failures are silent; only the
//! manual check from Settings reports its result. When a background check finds a version the
//! user has not postponed, a small separate window (`update.html`) opens, so the news reaches
//! the user while the main window is hidden in the tray. "Later" and closing that window
//! postpone the version for 24 hours (kept in `app_state`). Installing downloads the signed installer,
//! verifies the signature with the public key in `tauri.conf.json` and starts it in passive
//! mode, which closes the app and restarts it when done.

use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use serde::Serialize;
use tauri::{AppHandle, Emitter, Manager, State, WebviewUrl, WebviewWindowBuilder};
use tauri_plugin_updater::{Update, UpdaterExt};

use crate::db;
use crate::events;
use crate::scheduler::lock;
use crate::settings::Settings;

/// First automatic check after start.
const FIRST_CHECK_DELAY: Duration = Duration::from_secs(60);
/// Period of the automatic checks.
const CHECK_EVERY: Duration = Duration::from_secs(6 * 60 * 60);
/// How long "Later" (or closing the window) silences the prompt for that version.
const SNOOZE_SECS: u64 = 24 * 60 * 60;
/// `app_state` key of the postponed version: "{version}|{unix seconds}".
const STATE_UPDATE_SNOOZE: &str = "update_snooze";
/// Label of the update window.
pub const WINDOW_LABEL: &str = "update";

/// First check delay; debug builds can shorten it with `SCT_UPDATE_FIRST_DELAY_SECS` for testing.
fn first_check_delay() -> Duration {
    #[cfg(debug_assertions)]
    if let Some(secs) = std::env::var("SCT_UPDATE_FIRST_DELAY_SECS")
        .ok()
        .and_then(|v| v.trim().parse::<u64>().ok())
    {
        return Duration::from_secs(secs);
    }
    FIRST_CHECK_DELAY
}

fn now_secs() -> u64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0)
}

/// "{version}|{unix seconds}" back into its parts.
fn parse_snooze(s: &str) -> Option<(String, u64)> {
    let (v, t) = s.rsplit_once('|')?;
    if v.is_empty() {
        return None;
    }
    Some((v.to_string(), t.trim().parse().ok()?))
}

fn format_snooze(version: &str, at: u64) -> String {
    format!("{version}|{at}")
}

/// Whether the window should open for `version`: yes unless that very version was postponed less
/// than 24 hours ago. A newer version is never held back by an older postponement, and a
/// postponement dated far in the future (the clock was set back) counts for nothing.
fn should_prompt(version: &str, snooze: Option<(String, u64)>, now: u64) -> bool {
    match snooze {
        Some((v, at)) if v == version => {
            if at > now.saturating_add(SNOOZE_SECS) {
                return true;
            }
            now.saturating_sub(at) >= SNOOZE_SECS
        }
        _ => true,
    }
}

/// Update found by the last check, waiting for the user to install it.
#[derive(Default)]
pub struct Pending {
    update: Mutex<Option<Update>>,
    installing: AtomicBool,
    /// Postponement kept in memory too: without a profile there is no database to hold it.
    snooze: Mutex<Option<(String, u64)>>,
}

impl Pending {
    pub fn is_installing(&self) -> bool {
        self.installing.load(Ordering::SeqCst)
    }
}

#[derive(Debug, Clone, Serialize, PartialEq)]
pub struct UpdateInfo {
    pub version: String,
    pub current: String,
    /// Release notes (the release body), if any.
    pub notes: Option<String>,
    pub date: Option<String>,
}

fn info_of(u: &Update) -> UpdateInfo {
    UpdateInfo {
        version: u.version.clone(),
        current: u.current_version.clone(),
        notes: u.body.clone().filter(|b| !b.trim().is_empty()),
        date: u.date.map(|d| d.to_string()),
    }
}

/// Result of a check, as the UI needs it.
#[derive(Debug, Clone, Serialize, PartialEq)]
pub struct CheckResult {
    /// "available" | "current" | "not_found" | "error"
    pub status: &'static str,
    pub info: Option<UpdateInfo>,
    pub error: Option<String>,
}

/// Maps a failed check to a result. A missing release feed (no release published yet, HTTP 404)
/// is not an error worth alarming about.
fn failure(e: &tauri_plugin_updater::Error) -> CheckResult {
    let status = if matches!(e, tauri_plugin_updater::Error::ReleaseNotFound) {
        "not_found"
    } else {
        "error"
    };
    CheckResult {
        status,
        info: None,
        error: Some(e.to_string()),
    }
}

/// Notes the found update in the notification centre (once per version).
fn record_event(app: &AppHandle, info: &UpdateInfo) {
    let Some(state) = app.try_state::<crate::AppState>() else {
        return;
    };
    let (path, has_profile) = {
        let s = lock(&state.settings);
        (db::db_path_in(&s.data_path()), !s.profile_id.is_empty())
    };
    if !has_profile {
        return;
    }
    let data = serde_json::json!({
        "version": info.version,
        "notes": info.notes.as_deref().map(events::notes_excerpt),
    });
    let (app, version) = (app.clone(), info.version.clone());
    tauri::async_runtime::spawn_blocking(move || events::record(&app, &path, "update", &version, &data));
}

/// Asks the feed for a newer version. A found update is kept for `install_update` and announced
/// with the `update-available` event.
pub async fn check(app: &AppHandle) -> CheckResult {
    let updater = match app.updater() {
        Ok(u) => u,
        Err(e) => return failure(&e),
    };
    let pending = app.state::<Arc<Pending>>();
    match updater.check().await {
        Ok(Some(update)) => {
            let info = info_of(&update);
            *lock(&pending.update) = Some(update);
            record_event(app, &info);
            if let Err(e) = app.emit("update-available", &info) {
                eprintln!("update-available event failed: {e}");
            }
            CheckResult {
                status: "available",
                info: Some(info),
                error: None,
            }
        }
        Ok(None) => {
            *lock(&pending.update) = None;
            CheckResult {
                status: "current",
                info: None,
                error: None,
            }
        }
        Err(e) => failure(&e),
    }
}

/// Database that holds the postponement, when a profile (hence a database) exists.
fn snooze_db(app: &AppHandle) -> Option<std::path::PathBuf> {
    let state = app.try_state::<crate::AppState>()?;
    let s = lock(&state.settings);
    (!s.profile_id.is_empty()).then(|| db::db_path_in(&s.data_path()))
}

fn read_snooze(app: &AppHandle) -> Option<(String, u64)> {
    if let Some(path) = snooze_db(app) {
        let stored = db::open(&path)
            .and_then(|c| db::get_state(&c, STATE_UPDATE_SNOOZE))
            .ok()
            .flatten()
            .and_then(|v| parse_snooze(&v));
        if stored.is_some() {
            return stored;
        }
    }
    lock(&app.state::<Arc<Pending>>().snooze).clone()
}

fn write_snooze(app: &AppHandle, version: &str, at: u64) {
    *lock(&app.state::<Arc<Pending>>().snooze) = Some((version.to_string(), at));
    if let Some(path) = snooze_db(app) {
        let r = db::open(&path).and_then(|c| db::set_state(&c, STATE_UPDATE_SNOOZE, &format_snooze(version, at)));
        if let Err(e) = r {
            eprintln!("update snooze save failed: {e:#}");
        }
    }
}

/// Postpones the pending version for 24 hours.
pub fn snooze_pending(app: &AppHandle) {
    let version = lock(&app.state::<Arc<Pending>>().update).as_ref().map(|u| u.version.clone());
    if let Some(v) = version {
        write_snooze(app, &v, now_secs());
    }
}

/// Opens the update window, or brings the open one to the front. Call it from an async task or a
/// thread of its own, not from the main thread's event handlers (window creation waits for it).
pub fn open_window(app: &AppHandle) {
    // The app may be in the background on macOS while its windows are hidden.
    #[cfg(target_os = "macos")]
    let _ = app.show();
    if let Some(w) = app.get_webview_window(WINDOW_LABEL) {
        let _ = w.unminimize();
        let _ = w.show();
        let _ = w.set_focus();
        return;
    }
    // room for the list of changes; without one the window only holds the version and the buttons
    let has_notes = lock(&app.state::<Arc<Pending>>().update).as_ref().is_some_and(|u| info_of(u).notes.is_some());
    let height = if has_notes { 500.0 } else { 260.0 };
    let built = WebviewWindowBuilder::new(app, WINDOW_LABEL, WebviewUrl::App("update.html".into()))
        .title("Scholar Citation Tracker")
        .inner_size(500.0, height)
        .center()
        .resizable(false)
        .maximizable(false)
        .always_on_top(true)
        .skip_taskbar(false)
        .focused(true)
        .build();
    match built {
        Ok(w) => {
            let _ = w.set_focus();
        }
        Err(e) => eprintln!("update window failed: {e}"),
    }
}

/// Opens the window for a background find, unless the version is postponed or an install runs.
fn prompt_if_due(app: &AppHandle, info: &UpdateInfo) {
    if app.state::<Arc<Pending>>().is_installing() {
        return;
    }
    if should_prompt(&info.version, read_snooze(app), now_secs()) {
        open_window(app);
    }
}

/// Background loop: first check after a minute, then every six hours. Never reports failures.
pub async fn run_auto(app: AppHandle, settings: Arc<Mutex<Settings>>) {
    tokio::time::sleep(first_check_delay()).await;
    loop {
        if lock(&settings).auto_update {
            let r = check(&app).await;
            match (r.status, r.info) {
                ("available", Some(info)) => {
                    let app2 = app.clone();
                    let _ = tauri::async_runtime::spawn_blocking(move || prompt_if_due(&app2, &info)).await;
                }
                ("error", _) => eprintln!("automatic update check failed: {}", r.error.unwrap_or_default()),
                _ => {}
            }
        }
        tokio::time::sleep(CHECK_EVERY).await;
    }
}

/// "Later" in the update window: postpones the version and closes the window.
#[tauri::command]
pub async fn update_later(app: AppHandle) -> Result<(), String> {
    if app.state::<Arc<Pending>>().is_installing() {
        return Err("update already in progress".to_string());
    }
    snooze_pending(&app);
    if let Some(w) = app.get_webview_window(WINDOW_LABEL) {
        let _ = w.destroy();
    }
    Ok(())
}

#[tauri::command]
pub async fn check_for_updates(app: AppHandle) -> CheckResult {
    check(&app).await
}

#[tauri::command]
pub fn get_pending_update(pending: State<'_, Arc<Pending>>) -> Option<UpdateInfo> {
    lock(&pending.update).as_ref().map(info_of)
}

#[derive(Clone, Serialize)]
struct Progress {
    downloaded: u64,
    total: Option<u64>,
    /// True once the download finished and the installer is about to start.
    done: bool,
}

/// Downloads and installs the pending update, emitting `update-progress`. On Windows the
/// installer takes over and ends this process, so this normally does not return on success.
#[tauri::command]
pub async fn install_update(app: AppHandle, pending: State<'_, Arc<Pending>>) -> Result<(), String> {
    let Some(update) = lock(&pending.update).clone() else {
        return Err("no update pending".to_string());
    };
    if pending.installing.swap(true, Ordering::SeqCst) {
        return Err("update already in progress".to_string());
    }
    let mut downloaded: u64 = 0;
    let progress_app = app.clone();
    let done_app = app.clone();
    let result = update
        .download_and_install(
            move |chunk, total| {
                downloaded += chunk as u64;
                let _ = progress_app.emit(
                    "update-progress",
                    Progress {
                        downloaded,
                        total,
                        done: false,
                    },
                );
            },
            move || {
                let _ = done_app.emit(
                    "update-progress",
                    Progress {
                        downloaded: 0,
                        total: None,
                        done: true,
                    },
                );
            },
        )
        .await;
    pending.installing.store(false, Ordering::SeqCst);
    result.map_err(|e| e.to_string())
}

#[tauri::command]
pub fn app_version(app: AppHandle) -> String {
    app.package_info().version.to_string()
}

#[cfg(test)]
mod tests {
    use super::*;

    const DAY: u64 = SNOOZE_SECS;

    #[test]
    fn prompts_without_a_snooze() {
        assert!(should_prompt("2.1.1", None, 1_000_000));
    }

    #[test]
    fn silent_for_a_day_after_postponing_the_same_version() {
        let s = Some(("2.1.1".to_string(), 1_000_000));
        assert!(!should_prompt("2.1.1", s.clone(), 1_000_000));
        assert!(!should_prompt("2.1.1", s.clone(), 1_000_000 + DAY - 1));
        assert!(should_prompt("2.1.1", s.clone(), 1_000_000 + DAY));
        assert!(should_prompt("2.1.1", s, 1_000_000 + 3 * DAY));
    }

    #[test]
    fn a_newer_version_ignores_an_older_postponement() {
        let s = Some(("2.1.1".to_string(), 1_000_000));
        assert!(should_prompt("2.1.2", s.clone(), 1_000_100));
        assert!(should_prompt("2.2.0", s, 1_000_100));
    }

    #[test]
    fn a_postponement_from_the_far_future_is_void() {
        let s = Some(("2.1.1".to_string(), 1_000_000 + 10 * DAY));
        assert!(should_prompt("2.1.1", s, 1_000_000));
    }

    #[test]
    fn snooze_text_round_trips() {
        assert_eq!(parse_snooze(&format_snooze("2.1.1", 1_700_000_000)), Some(("2.1.1".into(), 1_700_000_000)));
        assert_eq!(parse_snooze("2.1.1-beta|5"), Some(("2.1.1-beta".into(), 5)));
        assert_eq!(parse_snooze("garbage"), None);
        assert_eq!(parse_snooze("2.1.1|x"), None);
        assert_eq!(parse_snooze("|5"), None);
    }
}
