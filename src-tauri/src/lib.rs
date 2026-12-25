//! Scholar Citation Tracker: personal Google Scholar citation tracker (Tauri 2).

mod backfill;
mod block_notice;
mod citation_file;
mod citers;
mod db;
mod events;
mod export;
mod i18n;
mod insights;
mod milestones;
mod ojp;
mod pdf;
#[cfg(test)]
mod regressions;
mod report;
mod scheduler;
mod scholar;
mod secrets;
mod settings;
mod updater;
mod upkeep;

use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};

use chrono::{Datelike, Local, Timelike, Utc};
use rusqlite::Connection;
use serde::Serialize;
use settings::Settings;
use tauri::menu::{Menu, MenuItem, PredefinedMenuItem};
use tauri::Wry;
use tauri::tray::TrayIconBuilder;
// Only the Windows build maps a left click on the tray icon to "open the dashboard".
#[cfg(not(target_os = "macos"))]
use tauri::tray::{MouseButton, MouseButtonState, TrayIconEvent};
use tauri::{AppHandle, Emitter, Manager, State, WindowEvent};
use tauri_plugin_autostart::{MacosLauncher, ManagerExt};
use tauri_plugin_dialog::DialogExt;
use tauri_plugin_opener::OpenerExt;

use scheduler::lock;

/// True when the translucent window backdrop was applied: Mica on Windows 11, the
/// "under window" vibrancy on macOS. The page background must then be transparent.
static BACKDROP_ACTIVE: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);

/// Kept under its original name so the UI keeps working unchanged; see `BACKDROP_ACTIVE`.
#[tauri::command]
fn backdrop_mica() -> bool {
    BACKDROP_ACTIVE.load(std::sync::atomic::Ordering::SeqCst)
}

/// First Windows build with Mica (Windows 11 21H2). Windows 10 builds are all below it.
#[cfg_attr(not(windows), allow(dead_code))]
const MICA_MIN_BUILD: u32 = 22000;

/// Pure decision: does this Windows build have a Mica backdrop?
#[cfg_attr(not(windows), allow(dead_code))]
fn mica_supported_build(build: u32) -> bool {
    build >= MICA_MIN_BUILD
}

/// The real Windows build number. `RtlGetVersion` is not subject to the manifest shim that
/// makes `GetVersionEx` report an older version. None when the call fails.
#[cfg(windows)]
fn windows_build() -> Option<u32> {
    #[repr(C)]
    struct OsVersionInfo {
        size: u32,
        major: u32,
        minor: u32,
        build: u32,
        platform: u32,
        csd: [u16; 128],
    }
    #[link(name = "ntdll")]
    extern "system" {
        fn RtlGetVersion(info: *mut OsVersionInfo) -> i32;
    }
    let mut info = OsVersionInfo { size: std::mem::size_of::<OsVersionInfo>() as u32, major: 0, minor: 0, build: 0, platform: 0, csd: [0; 128] };
    // SAFETY: `info` is a correctly sized, initialised OSVERSIONINFOW and outlives the call.
    let status = unsafe { RtlGetVersion(&mut info) };
    (status == 0).then_some(info.build)
}

/// True where the window can really have a translucent backdrop: Windows 11, and macOS.
/// tauri's `set_effects` reports success on Windows 10 although nothing is applied, so the
/// system is checked here instead of trusting its result.
fn backdrop_supported_here() -> bool {
    #[cfg(windows)]
    {
        windows_build().is_some_and(mica_supported_build)
    }
    #[cfg(target_os = "macos")]
    {
        true
    }
    #[cfg(not(any(windows, target_os = "macos")))]
    {
        false
    }
}

/// Whether Settings should offer the translucent-background switch.
#[tauri::command]
fn backdrop_supported() -> bool {
    backdrop_supported_here()
}

/// Applies (`enabled`) or clears the translucent backdrop and returns whether it is active now.
/// The window theme is set before the effect, so Mica takes the dark or light tint of the chosen
/// theme.
fn apply_backdrop(app: &AppHandle, enabled: bool, theme: &str) -> bool {
    use tauri::window::{Effect, EffectsBuilder};
    let Some(w) = app.get_webview_window("main") else { return false };
    apply_theme(app, theme);
    let on = enabled && backdrop_supported_here();
    let result = if on {
        #[cfg(target_os = "macos")]
        let effects = EffectsBuilder::new()
            .effect(Effect::UnderWindowBackground)
            .state(tauri::window::EffectState::FollowsWindowActiveState)
            .build();
        #[cfg(not(target_os = "macos"))]
        let effects = EffectsBuilder::new().effect(Effect::Mica).build();
        w.set_effects(effects)
    } else {
        w.set_effects(None)
    };
    let active = match result {
        Ok(()) => on,
        Err(e) => {
            eprintln!("window backdrop unavailable: {e}");
            false
        }
    };
    BACKDROP_ACTIVE.store(active, std::sync::atomic::Ordering::SeqCst);
    active
}

/// Switches the translucent window background from Settings; saved at once. Returns whether the
/// backdrop is active now (false when switched off or unsupported).
#[tauri::command]
fn set_backdrop(app: AppHandle, state: State<'_, AppState>, enabled: bool) -> CmdResult<bool> {
    let snapshot = {
        let mut s = lock(&state.settings);
        s.backdrop = enabled;
        s.clone()
    };
    settings::save(&state.config_path, &snapshot).map_err(|e| format!("{e:#}"))?;
    Ok(apply_backdrop(&app, enabled, &snapshot.theme))
}

/// The host platform, so the UI can name the right thing ("Keychain" or "Credential Manager",
/// "at login" or "when Windows starts"). Anything but Windows and macOS gets the neutral wording.
#[tauri::command]
fn platform() -> &'static str {
    if cfg!(target_os = "macos") {
        "macos"
    } else if cfg!(windows) {
        "windows"
    } else {
        "other"
    }
}

#[derive(Clone)]
struct AppState {
    settings: Arc<Mutex<Settings>>,
    config_path: Arc<PathBuf>,
    default_dir: Arc<PathBuf>,
    sched: Arc<scheduler::Shared>,
}

/// Tray menu items kept so their texts can be updated when the language changes.
struct TrayItems {
    open: MenuItem<Wry>,
    refresh: MenuItem<Wry>,
    folder: MenuItem<Wry>,
    quit: MenuItem<Wry>,
}

type CmdResult<T> = Result<T, String>;

fn lang_of(state: &AppState) -> String {
    lock(&state.settings).language.clone()
}

/// Gives the native window frame (title bar, and the Mica or vibrancy backdrop with it) the
/// chosen theme; "system" hands the choice back to the OS.
fn apply_theme(app: &AppHandle, theme: &str) {
    let t = match settings::normalize_theme(theme) {
        "light" => Some(tauri::Theme::Light),
        "dark" => Some(tauri::Theme::Dark),
        _ => None,
    };
    if let Some(w) = app.get_webview_window("main") {
        if let Err(e) = w.set_theme(t) {
            eprintln!("window theme update failed: {e}");
        }
    }
}

/// Saves the theme chosen in Settings right away (no Save button needed) and applies it to the
/// native window. Returns the normalized value.
#[tauri::command]
fn set_theme(app: AppHandle, state: State<'_, AppState>, theme: String) -> CmdResult<String> {
    let theme = settings::normalize_theme(&theme).to_string();
    let snapshot = {
        let mut s = lock(&state.settings);
        s.theme = theme.clone();
        s.clone()
    };
    settings::save(&state.config_path, &snapshot).map_err(|e| format!("{e:#}"))?;
    apply_theme(&app, &theme);
    Ok(theme)
}

/// Updates everything native that shows text: tray menu, tooltip and window title.
fn apply_language(app: &AppHandle, state: &AppState) {
    let (lang, has_profile) = {
        let s = lock(&state.settings);
        (s.language.clone(), !s.profile_id.is_empty())
    };
    if let Some(items) = app.try_state::<TrayItems>() {
        let results = [
            items.open.set_text(i18n::tr(&lang, "tray.open")),
            items.refresh.set_text(i18n::tr(&lang, "tray.refresh")),
            items.folder.set_text(i18n::tr(&lang, "tray.folder")),
            items.quit.set_text(i18n::tr(&lang, "tray.quit")),
            items.refresh.set_enabled(has_profile),
        ];
        for r in results {
            if let Err(e) = r {
                eprintln!("tray menu update failed: {e}");
            }
        }
    }
    if let Some(w) = app.get_webview_window("main") {
        if let Err(e) = w.set_title(i18n::product_name(&lang)) {
            eprintln!("window title update failed: {e}");
        }
    }
    refresh_tooltip(app, state);
}

fn data_dir(state: &AppState) -> PathBuf {
    lock(&state.settings).data_path()
}

/// Runs a blocking DB closure off the async runtime.
async fn with_db<T, F>(state: &AppState, f: F) -> CmdResult<T>
where
    T: Send + 'static,
    F: FnOnce(&mut Connection) -> anyhow::Result<T> + Send + 'static,
{
    let path = db::db_path_in(&data_dir(state));
    tauri::async_runtime::spawn_blocking(move || -> anyhow::Result<T> {
        let mut conn = db::open(&path)?;
        f(&mut conn)
    })
    .await
    .map_err(|e| e.to_string())?
    .map_err(|e| format!("{e:#}"))
}

/// Remembers when the window was last seen: when it is shown (the time it was last hidden becomes the
/// baseline of the "since your last visit" summary) and when it is hidden.
fn record_visit(app: &AppHandle, begin: bool) {
    let Some(state) = app.try_state::<AppState>() else {
        return;
    };
    if lock(&state.settings).profile_id.is_empty() {
        return;
    }
    let path = db::db_path_in(&data_dir(&state));
    let result = db::open(&path).and_then(|conn| {
        if begin {
            insights::begin_visit(&conn, Utc::now())
        } else {
            insights::end_visit(&conn, Utc::now())
        }
    });
    if let Err(e) = result {
        eprintln!("visit record failed: {e:#}");
    }
}

fn show_main(app: &AppHandle) {
    // The window is hidden, not closed, so on macOS the app itself may still be in the
    // background; without this the shown window stays behind the frontmost app.
    #[cfg(target_os = "macos")]
    let _ = app.show();
    if let Some(w) = app.get_webview_window("main") {
        // a window that is already on screen is not a new visit
        let seen = w.is_visible().unwrap_or(false) && !w.is_minimized().unwrap_or(false);
        if !seen {
            record_visit(app, true);
        }
        let _ = w.unminimize();
        let _ = w.show();
        let _ = w.set_focus();
        let _ = app.emit("window-shown", ());
    }
}

#[tauri::command]
fn window_visible(app: AppHandle) -> bool {
    app.get_webview_window("main")
        .map(|w| w.is_visible().unwrap_or(false) && !w.is_minimized().unwrap_or(false))
        .unwrap_or(false)
}

fn open_folder(app: &AppHandle, dir: &Path) -> CmdResult<()> {
    std::fs::create_dir_all(dir).map_err(|e| e.to_string())?;
    app.opener()
        .open_path(dir.to_string_lossy().to_string(), None::<&str>)
        .map_err(|e| e.to_string())
}

fn apply_autostart(app: &AppHandle, enable: bool) {
    let mgr = app.autolaunch();
    let result = if enable {
        mgr.enable()
    } else if mgr.is_enabled().unwrap_or(false) {
        mgr.disable()
    } else {
        Ok(())
    };
    if let Err(e) = result {
        eprintln!("autostart update failed: {e}");
    }
}

// ------------------------------------------------------------------ commands

#[derive(Serialize)]
struct Overview {
    snapshot: Option<db::Snapshot>,
    deltas: Option<db::Deltas>,
    yearly: Vec<(i32, i64)>,
    snapshot_count: i64,
}

#[tauri::command]
async fn get_overview(state: State<'_, AppState>) -> CmdResult<Overview> {
    with_db(&state, |conn| {
        let now = Utc::now();
        let today = db::local_midnight_utc(Local::now());
        let snapshot = db::latest_snapshot(conn)?;
        let yearly = match &snapshot {
            Some(s) => db::yearly_for(conn, s.id)?,
            None => Vec::new(),
        };
        Ok(Overview {
            deltas: db::deltas(conn, today, now)?,
            yearly,
            snapshot_count: db::snapshot_count(conn)?,
            snapshot,
        })
    })
    .await
}

#[tauri::command]
async fn get_series(state: State<'_, AppState>) -> CmdResult<Vec<db::SeriesPoint>> {
    with_db(&state, |conn| db::time_series(conn)).await
}

#[tauri::command]
async fn get_articles(state: State<'_, AppState>) -> CmdResult<Vec<db::ArticleRow>> {
    with_db(&state, |conn| {
        db::articles_overview(conn, db::local_midnight_utc(Local::now()), Utc::now())
    })
    .await
}

#[tauri::command]
async fn get_article_history(
    state: State<'_, AppState>,
    key: String,
) -> CmdResult<Vec<(String, i64)>> {
    with_db(&state, move |conn| db::article_history(conn, &key)).await
}

#[tauri::command]
async fn get_article_changes(state: State<'_, AppState>, key: String) -> CmdResult<db::ArticleChanges> {
    with_db(&state, move |conn| db::article_changes(conn, &key, Utc::now())).await
}

#[tauri::command]
async fn get_recent_citations(state: State<'_, AppState>, limit: Option<usize>) -> CmdResult<Vec<insights::RecentItem>> {
    let limit = limit.unwrap_or(10).clamp(1, 100);
    with_db(&state, move |conn| insights::build_recent(conn, limit)).await
}

#[tauri::command]
async fn get_log(state: State<'_, AppState>) -> CmdResult<Vec<db::LogRow>> {
    with_db(&state, |conn| db::recent_log(conn, 200)).await
}

/// The notification centre: events newest first and how many are unread.
#[derive(Serialize)]
struct EventList {
    events: Vec<db::EventRow>,
    unread: i64,
}

#[tauri::command]
async fn get_events(state: State<'_, AppState>) -> CmdResult<EventList> {
    with_db(&state, |conn| {
        Ok(EventList {
            events: db::list_events(conn)?,
            unread: db::unread_events(conn)?,
        })
    })
    .await
}

#[tauri::command]
async fn mark_events_read(state: State<'_, AppState>) -> CmdResult<()> {
    with_db(&state, |conn| db::mark_events_read(conn)).await
}

#[tauri::command]
async fn clear_events(state: State<'_, AppState>) -> CmdResult<()> {
    with_db(&state, |conn| db::clear_events(conn)).await
}

#[tauri::command]
fn get_status(state: State<'_, AppState>) -> scheduler::StatusInfo {
    state.sched.status()
}

#[tauri::command]
fn get_settings(state: State<'_, AppState>) -> Settings {
    lock(&state.settings).clone()
}

#[tauri::command]
fn refresh_now(state: State<'_, AppState>) -> bool {
    state.sched.trigger_now()
}

// ------------------------------------------------------- historical backfill

type BackfillState<'a> = State<'a, Arc<backfill::Shared>>;

#[derive(Serialize)]
struct BackfillInfo {
    enabled: bool,
    orcid_set: bool,
    summary: db::BackfillSummary,
    progress: backfill::Progress,
}

#[tauri::command]
async fn get_backfill_info(state: State<'_, AppState>, bf: BackfillState<'_>) -> CmdResult<BackfillInfo> {
    let (enabled, orcid_set) = {
        let s = lock(&state.settings);
        (s.backfill_enabled, !s.orcid.is_empty())
    };
    let summary = with_db(&state, |conn| db::backfill_summary(conn)).await?;
    Ok(BackfillInfo {
        enabled,
        orcid_set,
        summary,
        progress: bf.progress(),
    })
}

/// Asks the running scan to stop after the current request.
#[tauri::command]
fn cancel_backfill(bf: BackfillState<'_>) -> bool {
    bf.cancel()
}

/// Everything the scan panel needs to rebuild itself (after a reload or when it is reopened).
#[tauri::command]
fn get_scan_state(bf: BackfillState<'_>) -> backfill::ScanState {
    bf.scan_state()
}

/// Debug builds only: plays a scripted scan with invented articles (no network).
#[tauri::command]
async fn debug_scan_demo(app: AppHandle, bf: BackfillState<'_>) -> CmdResult<bool> {
    if !cfg!(debug_assertions) {
        return Err("debug builds only".into());
    }
    Ok(backfill::demo(app, bf.inner().clone()))
}

fn start_status(result: backfill::Start) -> &'static str {
    match result {
        backfill::Start::Started => "started",
        backfill::Start::AlreadyRunning => "running",
        backfill::Start::NoOrcid => "no_orcid",
    }
}

/// Manual run over every article. Answers "started", "running", "no_orcid" or "no_data".
#[tauri::command]
async fn backfill_run_now(app: AppHandle, state: State<'_, AppState>, bf: BackfillState<'_>) -> CmdResult<String> {
    let has_snapshot = with_db(&state, |conn| Ok(db::latest_snapshot(conn)?.is_some())).await?;
    if !has_snapshot {
        return Ok("no_data".into());
    }
    Ok(start_status(backfill::start_as(&app, &bf, backfill::Mode::All, true)).into())
}

#[derive(Serialize)]
struct EnabledResult {
    settings: Settings,
    /// "idle", "started", "running" or "no_orcid"
    status: String,
}

/// Switches the backfill option and saves it right away. Turning it on looks up the articles
/// that have no match yet (all of them the first time) when a snapshot already exists.
#[tauri::command]
async fn set_backfill_enabled(
    app: AppHandle,
    state: State<'_, AppState>,
    bf: BackfillState<'_>,
    enabled: bool,
) -> CmdResult<EnabledResult> {
    let new = {
        let mut s = lock(&state.settings);
        s.backfill_enabled = enabled;
        s.clone()
    };
    settings::save(&state.config_path, &new).map_err(|e| format!("{e:#}"))?;
    let mut status = "idle";
    if enabled {
        let has_snapshot = with_db(&state, |conn| Ok(db::latest_snapshot(conn)?.is_some())).await?;
        if new.orcid.is_empty() {
            status = "no_orcid";
        } else if has_snapshot {
            status = start_status(backfill::start_as(&app, &bf, backfill::Mode::Missing, true));
        }
    }
    Ok(EnabledResult {
        settings: new,
        status: status.into(),
    })
}

#[tauri::command]
async fn clear_backfill_data(app: AppHandle, state: State<'_, AppState>, bf: BackfillState<'_>) -> CmdResult<()> {
    if bf.is_running() {
        return Err(i18n::tr(&lang_of(&state), "bf.err_running").into());
    }
    with_db(&state, db::clear_backfill).await?;
    let _ = app.emit("backfill-updated", ());
    let _ = app.emit("data-updated", ());
    Ok(())
}

#[tauri::command]
async fn get_article_backfill(state: State<'_, AppState>, key: String) -> CmdResult<db::ArticleBackfill> {
    with_db(&state, move |conn| db::article_backfill(conn, &key)).await
}

// ------------------------------------------------- manual DOI / "not this one"

/// Answer of the override commands: "started", "running" or "no_orcid" (the single-article
/// lookup only starts with an ORCID iD and when no other lookup is active).
fn override_refuse_if_running(state: &AppState, bf: &backfill::Shared) -> CmdResult<()> {
    if bf.is_running() {
        return Err(i18n::tr(&lang_of(state), "bf.err_running").into());
    }
    Ok(())
}

/// Sets a manual DOI for one article and looks that article up again right away.
#[tauri::command]
async fn set_article_doi(
    app: AppHandle,
    state: State<'_, AppState>,
    bf: BackfillState<'_>,
    key: String,
    doi: String,
) -> CmdResult<String> {
    let Some(doi) = backfill::normalize_doi(&doi) else {
        return Err(i18n::tr(&lang_of(&state), "art.err_doi").into());
    };
    override_refuse_if_running(&state, &bf)?;
    let k = key.clone();
    with_db(&state, move |conn| db::set_override_doi(conn, &k, Some(&doi), Utc::now())).await?;
    let _ = app.emit("backfill-updated", ());
    Ok(start_status(backfill::start_as(&app, &bf, backfill::Mode::Article(key), true)).into())
}

/// "Not this one": rules the current match out for this article and looks it up again.
#[tauri::command]
async fn reject_article_match(
    app: AppHandle,
    state: State<'_, AppState>,
    bf: BackfillState<'_>,
    key: String,
) -> CmdResult<String> {
    override_refuse_if_running(&state, &bf)?;
    let k = key.clone();
    with_db(&state, move |conn| {
        let Some(m) = db::article_backfill(conn, &k)?.match_info else {
            return Ok(());
        };
        let ids: Vec<String> = [m.external_id, m.openalex_id].into_iter().flatten().collect();
        db::add_rejected(conn, &k, &ids, Utc::now())
    })
    .await?;
    let _ = app.emit("backfill-updated", ());
    Ok(start_status(backfill::start_as(&app, &bf, backfill::Mode::Article(key), true)).into())
}

/// Removes the manual DOI and the rejected matches of one article and matches it automatically again.
#[tauri::command]
async fn reset_article_override(
    app: AppHandle,
    state: State<'_, AppState>,
    bf: BackfillState<'_>,
    key: String,
) -> CmdResult<String> {
    override_refuse_if_running(&state, &bf)?;
    let k = key.clone();
    with_db(&state, move |conn| db::reset_override(conn, &k)).await?;
    let _ = app.emit("backfill-updated", ());
    Ok(start_status(backfill::start_as(&app, &bf, backfill::Mode::Article(key), true)).into())
}

#[tauri::command]
async fn get_health(state: State<'_, AppState>) -> CmdResult<scheduler::HealthInfo> {
    with_db(&state, |conn| scheduler::current_health(conn)).await
}

#[derive(Serialize)]
struct SaveResult {
    settings: Settings,
    message: String,
}

#[tauri::command]
async fn save_settings(
    app: AppHandle,
    state: State<'_, AppState>,
    bf: BackfillState<'_>,
    settings: Settings,
    clear_data: Option<bool>,
) -> CmdResult<SaveResult> {
    let mut new = settings;
    new.normalize(&state.default_dir);
    let old = lock(&state.settings).clone();
    // Messages use the language being saved, so the reply matches what the UI shows next.
    let lang = new.language.clone();
    let m = |key: &str| i18n::tr(&lang, key).to_string();

    if new.profile_id.is_empty() {
        if !old.profile_id.is_empty() {
            return Err(m("save.err_profile_empty"));
        }
    } else if !settings::valid_profile_id(&new.profile_id) {
        return Err(m("save.err_profile_chars"));
    }
    if !new.orcid.is_empty() && !settings::valid_orcid(&new.orcid) {
        return Err(m("save.err_orcid_invalid"));
    }
    let profile_changed = new.profile_id != old.profile_id;
    // The ORCID is required next to a profile: when one is set or changed, and once one is stored.
    // Settings files from before the field existed may stay without it until the user adds it.
    if !new.profile_id.is_empty() && new.orcid.is_empty() && (profile_changed || !old.orcid.is_empty()) {
        return Err(m("save.err_orcid_empty"));
    }
    // Setting the first profile (from empty) needs no confirmation: there is nothing to delete.
    let needs_clear = profile_changed && !old.profile_id.is_empty();
    if needs_clear {
        if !clear_data.unwrap_or(false) {
            return Err(m("save.err_confirm"));
        }
        if state.sched.status().state == "running" {
            return Err(m("save.err_running"));
        }
    }
    let orcid_changed = !needs_clear && !old.orcid.is_empty() && new.orcid != old.orcid;
    if (needs_clear || orcid_changed) && bf.is_running() {
        return Err(m("save.err_bf_running"));
    }
    if needs_clear {
        // The user chooses again (in the dialog that follows) whether to look up the history.
        new.backfill_enabled = false;
    }
    // Profile and folder changed together: the target folder may already hold a database. Data
    // that belongs to the new profile is kept (clearing it would destroy it without a warning);
    // data of another profile stops the save before anything is touched.
    let mut needs_clear = needs_clear;
    if needs_clear && new.data_dir != old.data_dir {
        let (dir, pid) = (new.data_path(), new.profile_id.clone());
        let found = tauri::async_runtime::spawn_blocking(move || db::target_dir_data(&dir, &pid))
            .await
            .map_err(|e| e.to_string())?
            .map_err(|e| i18n::trf(&lang, "save.err_dir", &[&format!("{e:#}")]))?;
        match found {
            db::TargetData::OtherProfile => return Err(m("save.err_dir_other_profile")),
            db::TargetData::OnlyProfile => needs_clear = false,
            db::TargetData::Empty => {}
        }
    }
    let mut notes: Vec<String> = Vec::new();

    if new.data_dir != old.data_dir {
        let (o, n) = (old.data_path(), new.data_path());
        let outcome = tauri::async_runtime::spawn_blocking(move || db::switch_data_dir(&o, &n))
            .await
            .map_err(|e| e.to_string())?
            .map_err(|e| i18n::trf(&lang, "save.err_dir", &[&format!("{e:#}")]))?;
        notes.push(match outcome {
            db::SwitchOutcome::Copied => m("save.dir_copied"),
            db::SwitchOutcome::UsedExisting => m("save.dir_existing"),
            db::SwitchOutcome::EmptyStart => m("save.dir_empty"),
            db::SwitchOutcome::Unchanged => String::new(),
        });
    }
    if needs_clear {
        let path = db::db_path_in(&new.data_path());
        tauri::async_runtime::spawn_blocking(move || db::open(&path).and_then(|mut c| db::clear_all(&mut c)))
            .await
            .map_err(|e| e.to_string())?
            .map_err(|e| i18n::trf(&lang, "save.err_clear", &[&format!("{e:#}")]))?;
        notes.push(m("save.profile_changed"));
    }
    if orcid_changed {
        // Matches were made through the old ORCID works; they would be wrong now.
        let path = db::db_path_in(&new.data_path());
        tauri::async_runtime::spawn_blocking(move || db::open(&path).and_then(|mut c| db::clear_backfill(&mut c)))
            .await
            .map_err(|e| e.to_string())?
            .map_err(|e| i18n::trf(&lang, "save.err_clear", &[&format!("{e:#}")]))?;
        notes.push(m("save.orcid_changed"));
    }

    settings::save(&state.config_path, &new).map_err(|e| format!("{e:#}"))?;
    // Autostart is only registered once a profile exists (see setup()).
    apply_autostart(&app, new.autostart && !new.profile_id.is_empty());
    *lock(&state.settings) = new.clone();
    state.sched.reschedule();
    if new.backfill_enabled && !new.orcid.is_empty() && (!old.backfill_enabled || old.orcid != new.orcid) {
        backfill::start(&app, &bf, backfill::Mode::Missing);
    }
    apply_language(&app, &state);
    apply_backdrop(&app, new.backdrop, &new.theme);
    if let Err(e) = app.emit("data-updated", ()) {
        eprintln!("data-updated event failed: {e}");
    }
    let mut message = m("save.saved");
    for n in notes.into_iter().filter(|n| !n.is_empty()) {
        message.push(' ');
        message.push_str(&n);
    }
    Ok(SaveResult {
        settings: new,
        message,
    })
}

fn refresh_tooltip(app: &AppHandle, state: &AppState) {
    let path = db::db_path_in(&data_dir(state));
    let total = if path.exists() {
        db::open(&path)
            .and_then(|c| db::latest_snapshot(&c))
            .ok()
            .flatten()
            .map(|s| s.cit_all)
    } else {
        None
    };
    scheduler::set_tray_tooltip(app, &lang_of(state), total);
}

#[tauri::command]
async fn pick_folder(app: AppHandle) -> Option<String> {
    let (tx, rx) = tokio::sync::oneshot::channel();
    app.dialog().file().pick_folder(move |p| {
        let _ = tx.send(p);
    });
    rx.await
        .ok()
        .flatten()
        .and_then(|p| p.into_path().ok())
        .map(|p| p.to_string_lossy().to_string())
}

#[tauri::command]
fn open_data_folder(app: AppHandle, state: State<'_, AppState>) -> CmdResult<()> {
    open_folder(&app, &data_dir(&state))
}

/// Pages the app may open in the default browser. The app itself never fetches any of them;
/// in particular Scholar's cited-by search is only opened for the user.
fn url_allowed(url: &str) -> bool {
    const ALLOWED: [&str; 12] = [
        "https://github.com/bcankara/scholar-citation-tracker",
        "https://scholar.google.com/citations",
        "https://scholar.google.com/scholar",
        "https://openalex.org/",
        "https://doi.org/",
        "https://orcid.org/",
        "https://docs.openalex.org/",
        "https://creativecommons.org/licenses/by/4.0/",
        "https://www.sqlite.org/copyright.html",
        // Repositories of the Rust libraries listed on the Credits page.
        "https://github.com/",
        "https://gitlab.com/",
        "https://codeberg.org/",
    ];
    // Windows' Installed apps page, for the "Uninstall..." button (the app never uninstalls itself).
    const EXACT: [&str; 1] = ["ms-settings:appsfeatures"];
    ALLOWED.iter().any(|p| url.starts_with(p)) || EXACT.contains(&url)
}

#[tauri::command]
fn open_url(app: AppHandle, state: State<'_, AppState>, url: String) -> CmdResult<()> {
    if !url_allowed(&url) {
        return Err(i18n::tr(&lang_of(&state), "cmd.err_open_url").into());
    }
    app.opener()
        .open_url(url, None::<&str>)
        .map_err(|e| e.to_string())
}

#[tauri::command]
async fn export_csv(
    app: AppHandle,
    state: State<'_, AppState>,
    kind: String,
) -> CmdResult<Option<String>> {
    let lang = lang_of(&state);
    let snapshots = match kind.as_str() {
        "snapshots" => true,
        "articles" => false,
        _ => return Err(i18n::tr(&lang, "cmd.err_export_kind").into()),
    };
    let default_name = i18n::tr(&lang, if snapshots { "cmd.csv_snapshots" } else { "cmd.csv_articles" });
    let (tx, rx) = tokio::sync::oneshot::channel();
    app.dialog()
        .file()
        .add_filter("CSV", &["csv"])
        .set_file_name(default_name)
        .save_file(move |p| {
            let _ = tx.send(p);
        });
    let Some(path) = rx.await.ok().flatten().and_then(|p| p.into_path().ok()) else {
        return Ok(None);
    };
    let target = path.clone();
    with_db(&state, move |conn| {
        let file = std::io::BufWriter::new(std::fs::File::create(&target)?);
        if snapshots {
            db::write_snapshots_csv(conn, file, &lang)
        } else {
            db::write_articles_csv(conn, file, &lang)
        }
    })
    .await?;
    Ok(Some(path.to_string_lossy().to_string()))
}


// ------------------------------------------------- citing works and insights

/// All citing works for the list page; `self_cite` / `coauthor_cite` follow the user's ORCID iD and profile name.
#[tauri::command]
async fn get_citing_works(state: State<'_, AppState>) -> CmdResult<Vec<db::CitingRow>> {
    let orcid = lock(&state.settings).orcid.clone();
    with_db(&state, move |conn| {
        let mut rows = db::citing_works(conn)?;
        let flags = citers::flags(conn, &orcid, Local::now().year())?;
        for r in &mut rows {
            r.url = db::work_url(&r.doi, &r.citing_id);
            if let Some((s, c)) = flags.get(&r.citing_id) {
                r.self_cite = *s;
                r.coauthor_cite = *c;
            }
        }
        Ok(rows)
    })
    .await
}

#[tauri::command]
async fn get_panel_countries(state: State<'_, AppState>) -> CmdResult<db::PanelCountries> {
    let year = Local::now().year();
    let orcid = lock(&state.settings).orcid.clone();
    with_db(&state, move |conn| db::panel_countries(conn, &orcid, year)).await
}

#[tauri::command]
async fn mark_countries_seen(state: State<'_, AppState>, codes: Vec<String>) -> CmdResult<()> {
    with_db(&state, move |conn| db::mark_countries_seen(conn, &codes)).await
}

/// The milestones reached (evaluated first, so a tier reached since the last look is included).
#[tauri::command]
async fn get_milestones(app: AppHandle, state: State<'_, AppState>) -> CmdResult<milestones::State> {
    let (profile_id, orcid) = {
        let s = lock(&state.settings);
        (s.profile_id.clone(), s.orcid.clone())
    };
    let out = with_db(&state, move |conn| milestones::state(conn, &profile_id, &orcid, Utc::now())).await?;
    if out.fresh > 0 {
        events::announce(&app);
    }
    Ok(out)
}

/// What one milestone is built from: for every tier the citing work or article that completed it,
/// and the list of what it counts (see `milestones::detail`).
#[tauri::command]
async fn get_milestone_detail(state: State<'_, AppState>, key: String) -> CmdResult<milestones::Detail> {
    let (profile_id, orcid) = {
        let s = lock(&state.settings);
        (s.profile_id.clone(), s.orcid.clone())
    };
    with_db(&state, move |conn| milestones::detail(conn, &profile_id, &orcid, &key, Utc::now())).await
}

/// The opening animation of these milestones was played (or skipped): they are not shown again.
#[tauri::command]
async fn mark_milestones_seen(state: State<'_, AppState>, profile_id: String, items: Vec<milestones::MilestoneRef>) -> CmdResult<()> {
    if lock(&state.settings).profile_id != profile_id {
        return Ok(());
    }
    with_db(&state, move |conn| milestones::mark_seen(conn, &profile_id, &items)).await
}

/// The period / article filter of the "Citing works" tab of the Analysis page: `from` / `to` are
/// local days (`YYYY-MM-DD`, inclusive, empty = open), `article` an article key or empty.
fn citers_filter(from: String, to: String, article: String, exclude_self: bool) -> Result<citers::Filter, String> {
    for d in [&from, &to] {
        if !d.is_empty() && !valid_day(d) {
            return Err("invalid date".into());
        }
    }
    Ok(citers::Filter { from, to, article, exclude_self })
}

macro_rules! citers_command {
    ($(#[$m:meta])* $name:ident, $build:path, $ret:ty) => {
        $(#[$m])*
        #[tauri::command]
        async fn $name(state: State<'_, AppState>, from: String, to: String, article: String, exclude_self: bool) -> CmdResult<$ret> {
            let filter = citers_filter(from, to, article, exclude_self)?;
            let orcid = lock(&state.settings).orcid.clone();
            with_db(&state, move |conn| $build(conn, &orcid, Local::now().year(), filter)).await
        }
    };
}

citers_command!(
    /// Filter bar of the tab: filtered count, article dropdown, ORCID / enrichment state.
    get_citers_meta, citers::build_meta, citers::Meta
);
citers_command!(
    /// Countries: all countries with counts, the year-by-year first-time series, the new ones.
    get_citers_countries, citers::build_countries, citers::EntityReport
);
citers_command!(
    /// Institutions: all institutions with counts and country, the new ones, the year-by-year series.
    get_citers_institutions, citers::build_institutions, citers::EntityReport
);
citers_command!(
    /// Venues, publishers (with source types) and the source-type split.
    get_citers_venues, citers::build_venues, citers::Venues
);
citers_command!(
    /// Domain > field > topics tree and the article x field matrix.
    get_citers_fields, citers::build_fields, citers::Fields
);
citers_command!(
    /// Work types, languages and open-access status.
    get_citers_types, citers::build_types, citers::Types
);
citers_command!(
    /// Self / co-author / external split and the top citing authors.
    get_citers_who, citers::build_who, citers::Who
);
citers_command!(
    /// The most cited citing works.
    get_citers_influential, citers::build_influential, citers::Influential
);

citers_command!(
    /// Citing works by the OJP of their journal: histogram, coverage and the top 8 journals.
    get_citers_ojp, citers::build_ojp, citers::OjpReport
);

/// Constants of the OJP indicator (edition, window, thresholds, counts, dataset version and DOI).
#[tauri::command]
fn get_ojp_meta() -> ojp::Meta {
    ojp::meta()
}

/// Attribution and statement of changes of the OJP data (CC BY 4.0), plain text.
#[tauri::command]
fn get_ojp_notice() -> &'static str {
    ojp::NOTICE
}

/// The merged trend line (history scaled to the first snapshot, snapshots, forecast).
#[tauri::command]
async fn get_trend(state: State<'_, AppState>) -> CmdResult<insights::Trend> {
    with_db(&state, |conn| insights::build_trend(conn, Utc::now(), Local::now().date_naive())).await
}

/// Everything the Analysis page draws, from one place.
#[tauri::command]
async fn get_analysis(state: State<'_, AppState>) -> CmdResult<insights::Analysis> {
    with_db(&state, |conn| insights::build_analysis(conn, Utc::now(), Local::now().date_naive(), None)).await
}

fn valid_day(s: &str) -> bool {
    chrono::NaiveDate::parse_from_str(s, "%Y-%m-%d").is_ok()
}

/// Per-day aggregates of both sources for the calendar (`from` .. `to` inclusive, local days).
#[tauri::command]
async fn get_calendar_days(state: State<'_, AppState>, from: String, to: String, source: String, article: String) -> CmdResult<insights::CalendarDays> {
    if !valid_day(&from) || !valid_day(&to) {
        return Err("invalid date".into());
    }
    with_db(&state, move |conn| insights::build_calendar_days(conn, &from, &to, &source, &article)).await
}

/// Everything of a day or a range: Scholar changes (with probable OpenAlex works) and citing works.
#[tauri::command]
async fn get_day_detail(state: State<'_, AppState>, from: String, to: String, source: String, article: String) -> CmdResult<Vec<insights::DayDetail>> {
    if !valid_day(&from) || !valid_day(&to) {
        return Err("invalid date".into());
    }
    with_db(&state, move |conn| insights::build_day_detail(conn, &from, &to, &source, &article)).await
}

/// The active OpenAlex daily-budget pause (resume time still ahead), if any; `has_key` follows the key stored now.
#[tauri::command]
async fn get_budget_pause(state: State<'_, AppState>) -> CmdResult<Option<backfill::BudgetPause>> {
    let has_key = tauri::async_runtime::spawn_blocking(secrets::load_keys).await.map(|k| k.openalex.is_some()).unwrap_or(false);
    with_db(&state, move |conn| {
        Ok(backfill::pause_active(conn, Utc::now())?.map(|mut p| {
            p.has_key = has_key;
            p
        }))
    })
    .await
}

/// "Since your last visit": the facts of the one-sentence summary on the Panel.
#[tauri::command]
async fn get_visit_summary(state: State<'_, AppState>) -> CmdResult<Option<insights::VisitSummary>> {
    with_db(&state, |conn| insights::build_visit_summary(conn)).await
}

/// Stores the citation goal (`None` or a non-positive number removes it).
#[tauri::command]
async fn set_goal(state: State<'_, AppState>, goal: Option<i64>) -> CmdResult<()> {
    let lang = lang_of(&state);
    if goal.is_some_and(|g| g > 1_000_000_000) {
        return Err(i18n::tr(&lang, "cmd.err_goal").into());
    }
    with_db(&state, move |conn| match goal.filter(|g| *g > 0) {
        Some(g) => db::set_state(conn, db::STATE_GOAL, &g.to_string()),
        None => db::delete_state(conn, db::STATE_GOAL),
    })
    .await
}

#[tauri::command]
async fn get_risers(state: State<'_, AppState>, days: i64) -> CmdResult<insights::Risers> {
    let days = if days >= 90 { 90 } else { 30 };
    with_db(&state, move |conn| insights::build_risers(conn, Utc::now(), days)).await
}

#[tauri::command]
async fn get_next_steps(state: State<'_, AppState>) -> CmdResult<Option<insights::NextSteps>> {
    with_db(&state, |conn| insights::build_next_steps(conn)).await
}

#[tauri::command]
async fn get_distribution(state: State<'_, AppState>) -> CmdResult<insights::Distribution> {
    with_db(&state, |conn| insights::build_distribution(conn)).await
}

// ----------------------------------------------------------- weekly summary

/// Monday summary: once per ISO week, on the first check at or after 09:00 local time.
async fn weekly_check(app: &AppHandle, state: &AppState) {
    use chrono::Weekday;
    let (enabled, lang, path) = {
        let s = lock(&state.settings);
        (
            s.notify && s.weekly_summary && !s.profile_id.is_empty(),
            s.language.clone(),
            db::db_path_in(&s.data_path()),
        )
    };
    let now_local = Local::now().naive_local();
    // Cheap exit before touching the database: the rule only ever fires on Mondays from 09:00.
    if !enabled || now_local.weekday() != Weekday::Mon || now_local.hour() < 9 || !path.exists() {
        return;
    }
    let found = tauri::async_runtime::spawn_blocking(move || -> anyhow::Result<Option<insights::WeekSummary>> {
        let conn = db::open(&path)?;
        let last = db::get_state(&conn, db::STATE_WEEKLY)?;
        let summary = insights::build_week_summary(&conn, Utc::now())?;
        Ok(match insights::weekly_decision(now_local, last.as_deref(), true, summary) {
            insights::Weekly::Show { week, summary } => {
                db::set_state(&conn, db::STATE_WEEKLY, &week)?;
                Some(summary)
            }
            insights::Weekly::Skip(_) => None,
        })
    })
    .await;
    match found {
        Ok(Ok(Some(sum))) => {
            use tauri_plugin_notification::NotificationExt;
            let body = match &sum.top {
                Some((title, gain)) => i18n::trf(
                    &lang,
                    "notif.weekly",
                    &[&sum.gain.to_string(), &db::shorten(title, 60), &gain.to_string()],
                ),
                None => i18n::trf(&lang, "notif.weekly_plain", &[&sum.gain.to_string()]),
            };
            if let Err(e) = app.notification().builder().title(i18n::product_name(&lang)).body(body).show() {
                eprintln!("notification failed: {e}");
            }
        }
        Ok(Ok(None)) => {}
        Ok(Err(e)) => eprintln!("weekly summary failed: {e:#}"),
        Err(e) => eprintln!("weekly summary task failed: {e}"),
    }
}

async fn weekly_loop(app: AppHandle, state: AppState) {
    tokio::time::sleep(std::time::Duration::from_secs(45)).await;
    loop {
        weekly_check(&app, &state).await;
        tokio::time::sleep(std::time::Duration::from_secs(600)).await;
    }
}

// ------------------------------------------------------------------ API keys

fn key_kind(state: &AppState, which: &str) -> CmdResult<secrets::KeyKind> {
    secrets::KeyKind::parse(which).ok_or_else(|| i18n::tr(&lang_of(state), "key.err_name").to_string())
}

#[tauri::command]
async fn api_key_status() -> CmdResult<secrets::KeyStatus> {
    tauri::async_runtime::spawn_blocking(secrets::status)
        .await
        .map_err(|e| e.to_string())
}

#[tauri::command]
async fn save_api_key(state: State<'_, AppState>, which: String, key: String) -> CmdResult<secrets::KeyStatus> {
    let kind = key_kind(&state, &which)?;
    let lang = lang_of(&state);
    if !secrets::plausible_key(&key) {
        return Err(i18n::tr(&lang, "key.err_format").into());
    }
    let status = tauri::async_runtime::spawn_blocking(move || {
        secrets::store(kind, &key).map_err(|e| i18n::trf(&lang, "key.err_store", &[&e]))?;
        Ok::<_, String>(secrets::status())
    })
    .await
    .map_err(|e| e.to_string())??;
    // a new key has a budget of its own: a pause caused by the old (keyless) budget ends
    let _ = with_db(&state, |conn| backfill::clear_pause(conn)).await;
    Ok(status)
}

#[tauri::command]
async fn delete_api_key(state: State<'_, AppState>, which: String) -> CmdResult<secrets::KeyStatus> {
    let kind = key_kind(&state, &which)?;
    let lang = lang_of(&state);
    tauri::async_runtime::spawn_blocking(move || {
        secrets::delete(kind).map_err(|e| i18n::trf(&lang, "key.err_store", &[&e]))?;
        Ok(secrets::status())
    })
    .await
    .map_err(|e| e.to_string())?
}

/// One cheap request with the typed key, or with the stored key when `key` is empty.
#[tauri::command]
async fn test_api_key(state: State<'_, AppState>, which: String, key: Option<String>) -> CmdResult<secrets::TestResult> {
    let kind = key_kind(&state, &which)?;
    let lang = lang_of(&state);
    let typed = key.map(|k| k.trim().to_string()).filter(|k| !k.is_empty());
    let key = match typed {
        Some(k) => k,
        None => tauri::async_runtime::spawn_blocking(move || secrets::load(kind))
            .await
            .map_err(|e| e.to_string())?
            .ok_or_else(|| i18n::tr(&lang, "key.err_nokey").to_string())?,
    };
    if !secrets::plausible_key(&key) {
        return Ok(secrets::TestResult { status: "invalid", detail: String::new() });
    }
    Ok(secrets::test_key(kind, &key).await)
}

/// Asks OpenAlex for a free key by e-mail. The address is sent once, to OpenAlex, and not kept.
#[tauri::command]
async fn request_openalex_key(state: State<'_, AppState>, email: String) -> CmdResult<String> {
    let lang = lang_of(&state);
    if !secrets::plausible_email(&email) {
        return Err(i18n::tr(&lang, "key.err_email").into());
    }
    secrets::request_openalex_key(&email)
        .await
        .map_err(|e| i18n::trf(&lang, "key.err_request", &[&e]))
}

// ------------------------------------------------------- Excel and PDF export

async fn pick_save_path(app: &AppHandle, filter: (&str, &[&str]), default_name: &str) -> Option<PathBuf> {
    // Debug builds only: lets a scripted UI test save into a folder without the native dialog.
    #[cfg(debug_assertions)]
    if let Ok(dir) = std::env::var("SCT_TEST_SAVE_DIR") {
        return Some(PathBuf::from(dir).join(default_name));
    }
    let (tx, rx) = tokio::sync::oneshot::channel();
    app.dialog()
        .file()
        .add_filter(filter.0, filter.1)
        .set_file_name(default_name)
        .save_file(move |p| {
            let _ = tx.send(p);
        });
    rx.await.ok().flatten().and_then(|p| p.into_path().ok())
}

#[tauri::command]
async fn export_xlsx(app: AppHandle, state: State<'_, AppState>) -> CmdResult<Option<String>> {
    let lang = lang_of(&state);
    let Some(path) = pick_save_path(&app, ("Excel", &["xlsx"]), i18n::tr(&lang, "cmd.xlsx_name")).await else {
        return Ok(None);
    };
    let target = path.clone();
    let orcid = lock(&state.settings).orcid.clone();
    with_db(&state, move |conn| export::write_xlsx(conn, &target, &lang, &orcid)).await?;
    Ok(Some(path.to_string_lossy().to_string()))
}

#[tauri::command]
fn report_payload(job: State<'_, Arc<report::Job>>) -> Option<String> {
    lock(&job.payload).clone()
}

#[tauri::command]
fn report_ready(job: State<'_, Arc<report::Job>>) {
    if let Some(tx) = lock(&job.ready).take() {
        let _ = tx.send(());
    }
}

/// Builds the report data, asks where to save, and prints the report page to a PDF.
#[tauri::command]
async fn create_report_pdf(
    app: AppHandle,
    state: State<'_, AppState>,
    job: State<'_, Arc<report::Job>>,
    options: report::ReportOptions,
) -> CmdResult<Option<String>> {
    let ui_lang = lang_of(&state);
    let lang = i18n::normalize_lang(&options.lang).to_string();
    let orcid = lock(&state.settings).orcid.clone();
    let generated = Local::now().format("%Y-%m-%d %H:%M").to_string();
    let opts = options.clone();
    let built = with_db(&state, move |conn| Ok(report::build(conn, &opts, &orcid, &generated))).await?;
    let data = match built {
        Ok(d) => d,
        Err(report::ReportError::Range) => return Err(i18n::tr(&ui_lang, "cmd.err_report_range").into()),
        Err(report::ReportError::NoData) => return Err(i18n::tr(&ui_lang, "cmd.err_report_nodata").into()),
        Err(report::ReportError::Other(e)) => return Err(e),
    };
    let json = serde_json::to_string(&data).map_err(|e| e.to_string())?;
    // Debug builds only (UI tests cannot drive the native save dialog): SCT_TEST_PDF_PATH names the file.
    #[cfg(debug_assertions)]
    let forced = std::env::var("SCT_TEST_PDF_PATH").ok().filter(|p| !p.is_empty()).map(PathBuf::from);
    #[cfg(not(debug_assertions))]
    let forced: Option<PathBuf> = None;
    let path = match forced {
        Some(p) => p,
        None => match pick_save_path(&app, ("PDF", &["pdf"]), i18n::tr(&lang, "cmd.pdf_name")).await {
            Some(p) => p,
            None => return Ok(None),
        },
    };
    pdf::print_report(&app, job.inner(), json, &path)
        .await
        .map_err(|e| i18n::trf(&ui_lang, "cmd.err_report_print", &[&secrets::redact(&e, &[])]))?;
    Ok(Some(path.to_string_lossy().to_string()))
}

// ---------------------------------------------------------------- citation file

type CfResult<T> = Result<T, citation_file::CfError>;

/// A database step of a citation-file command; a failure becomes `cf.err_save`.
async fn cf_db<T, F>(state: &State<'_, AppState>, f: F) -> CfResult<T>
where
    T: Send + 'static,
    F: FnOnce(&mut rusqlite::Connection) -> anyhow::Result<T> + Send + 'static,
{
    with_db(state, f).await.map_err(|e| citation_file::CfError { key: "cf.err_save".into(), message: e })
}

/// What a change to the citation file also has to renew.
fn data_changed(app: &AppHandle) {
    if let Err(e) = app.emit("data-updated", ()) {
        eprintln!("data-updated event failed: {e}");
    }
}

#[tauri::command]
async fn get_citation_file(state: State<'_, AppState>, filter: citation_file::Filter) -> CmdResult<citation_file::CitationFile> {
    let orcid = lock(&state.settings).orcid.clone();
    with_db(&state, move |conn| {
        citation_file::remember_types(conn, &filter)?;
        citation_file::build(conn, &orcid, &filter)
    })
    .await
}

#[tauri::command(rename_all = "snake_case")]
async fn set_citation_mark(
    app: AppHandle,
    state: State<'_, AppState>,
    article_key: String,
    citing_id: String,
    patch: serde_json::Value,
) -> CfResult<()> {
    let lang = lang_of(&state);
    let everywhere = patch.get("self_override").is_some();
    if !cf_db(&state, move |c| citation_file::set_mark(c, &article_key, &citing_id, &patch)).await? {
        return Err(citation_file::CfError::new(&lang, "cf.err_bad_value"));
    }
    if everywhere {
        data_changed(&app);
    }
    Ok(())
}

#[tauri::command(rename_all = "snake_case")]
async fn set_venue_index(state: State<'_, AppState>, venue_id: String, venue_name: String, idx: String) -> CfResult<()> {
    let lang = lang_of(&state);
    if !cf_db(&state, move |c| citation_file::set_venue_index(c, &venue_id, &venue_name, &idx)).await? {
        return Err(citation_file::CfError::new(&lang, "cf.err_bad_value"));
    }
    Ok(())
}

/// Lets the milestones take in a work that was added or removed by hand (no OS notification).
async fn recount(app: &AppHandle, state: &State<'_, AppState>) -> CfResult<()> {
    let (profile, orcid) = {
        let s = lock(&state.settings);
        (s.profile_id.clone(), s.orcid.clone())
    };
    let reached = cf_db(state, move |c| Ok(milestones::evaluate_quietly(c, &profile, &orcid))).await?;
    if reached > 0 {
        events::announce(app);
    }
    data_changed(app);
    Ok(())
}

#[tauri::command(rename_all = "snake_case")]
async fn add_citation_by_doi(
    app: AppHandle,
    state: State<'_, AppState>,
    article_key: String,
    doi: String,
) -> CfResult<citation_file::Added> {
    let lang = lang_of(&state);
    let data_dir = lock(&state.settings).data_path();
    // the key lives in the system keyring
    let keys = tauri::async_runtime::spawn_blocking(secrets::load_keys).await.unwrap_or_default();
    let http = backfill::Http::new(keys)
        .map_err(|_| citation_file::CfError::new(&lang, "cf.err_network"))?;
    let added = citation_file::add_by_doi(&db::db_path_in(&data_dir), &http, &article_key, &doi, &lang).await?;
    recount(&app, &state).await?;
    Ok(added)
}

#[tauri::command(rename_all = "snake_case")]
async fn remove_manual_citation(app: AppHandle, state: State<'_, AppState>, article_key: String, citing_id: String) -> CfResult<()> {
    let lang = lang_of(&state);
    if !cf_db(&state, move |c| db::remove_manual_citing(c, &article_key, &citing_id)).await? {
        return Err(citation_file::CfError::new(&lang, "cf.err_not_manual"));
    }
    recount(&app, &state).await
}

/// The file of a filter, for an export: an error when it has no row at all.
async fn cf_for_export(state: &State<'_, AppState>, filter: citation_file::Filter, lang: &str) -> CfResult<citation_file::CitationFile> {
    let orcid = lock(&state.settings).orcid.clone();
    let file = cf_db(state, move |c| citation_file::build(c, &orcid, &filter)).await?;
    if file.rows.is_empty() {
        return Err(citation_file::CfError::new(lang, "cf.err_nothing"));
    }
    Ok(file)
}

#[tauri::command]
async fn export_citation_file_xlsx(
    app: AppHandle,
    state: State<'_, AppState>,
    filter: citation_file::Filter,
    lang: String,
) -> CfResult<Option<String>> {
    let ui_lang = lang_of(&state);
    let lang = i18n::normalize_lang(&lang).to_string();
    let file = cf_for_export(&state, filter, &ui_lang).await?;
    let Some(path) = pick_save_path(&app, ("Excel", &["xlsx"]), i18n::tr(&lang, "cmd.cf_xlsx_name")).await else {
        return Ok(None);
    };
    let target = path.clone();
    cf_db(&state, move |_| citation_file::write_xlsx(&file, &target, &lang)).await?;
    Ok(Some(path.to_string_lossy().to_string()))
}

#[tauri::command]
async fn create_citation_file_pdf(
    app: AppHandle,
    state: State<'_, AppState>,
    job: State<'_, Arc<report::Job>>,
    filter: citation_file::Filter,
    lang: String,
) -> CfResult<Option<String>> {
    let ui_lang = lang_of(&state);
    let lang = i18n::normalize_lang(&lang).to_string();
    let file = cf_for_export(&state, filter, &ui_lang).await?;
    let orcid = lock(&state.settings).orcid.clone();
    let generated = Local::now().format("%Y-%m-%d %H:%M").to_string();
    let l = lang.clone();
    let data = cf_db(&state, move |c| citation_file::payload(c, &orcid, &l, &generated, file)).await?;
    let failed = |message: String| citation_file::CfError { key: "cf.err_save".into(), message };
    let json = serde_json::to_string(&data).map_err(|e| failed(e.to_string()))?;
    // Debug builds only (UI tests cannot drive the native save dialog): SCT_TEST_PDF_PATH names the file.
    #[cfg(debug_assertions)]
    let forced = std::env::var("SCT_TEST_PDF_PATH").ok().filter(|p| !p.is_empty()).map(PathBuf::from);
    #[cfg(not(debug_assertions))]
    let forced: Option<PathBuf> = None;
    let path = match forced {
        Some(p) => p,
        None => match pick_save_path(&app, ("PDF", &["pdf"]), i18n::tr(&lang, "cmd.cf_pdf_name")).await {
            Some(p) => p,
            None => return Ok(None),
        },
    };
    pdf::print_report(&app, job.inner(), json, &path)
        .await
        .map_err(|e| failed(i18n::trf(&ui_lang, "cmd.err_report_print", &[&secrets::redact(&e, &[])])))?;
    Ok(Some(path.to_string_lossy().to_string()))
}

// --------------------------------------------------------------- entry point

/// `--once PROFILE_ID_OR_URL`: one live fetch that prints parsed totals (smoke test).
fn run_once() {
    let arg = std::env::args()
        .skip_while(|a| a != "--once")
        .nth(1)
        .filter(|a| !a.starts_with("--"));
    let Some(arg) = arg else {
        eprintln!("usage: scholar-citation-tracker --once <profile id or profile URL>");
        return;
    };
    let profile_id = settings::extract_profile_id(&arg);
    if !settings::valid_profile_id(&profile_id) {
        eprintln!("invalid profile id: {profile_id}");
        return;
    }
    let rt = match tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
    {
        Ok(rt) => rt,
        Err(e) => {
            eprintln!("runtime error: {e}");
            return;
        }
    };
    match rt.block_on(scholar::fetch_profile(&profile_id)) {
        Ok(p) => {
            println!("name: {}", p.name);
            println!(
                "citations: {} / {} (since {})",
                p.stats.cit_all, p.stats.cit_since, p.stats.since_year
            );
            println!("h-index: {} / {}", p.stats.h_all, p.stats.h_since);
            println!("i10-index: {} / {}", p.stats.i10_all, p.stats.i10_since);
            println!("articles: {}", p.articles.len());
            println!("yearly: {:?}", p.yearly);
        }
        Err(e) => eprintln!("fetch failed [{}]: {}", e.status(), e.message(i18n::EN)),
    }
}

pub fn run() {
    if std::env::args().any(|a| a == "--once") {
        run_once();
        return;
    }
    let hidden = std::env::args().any(|a| a == "--hidden");

    let app = tauri::Builder::default()
        .plugin(tauri_plugin_single_instance::init(|app, _args, _cwd| {
            show_main(app);
        }))
        .plugin(tauri_plugin_autostart::init(
            MacosLauncher::LaunchAgent,
            Some(vec!["--hidden"]),
        ))
        .plugin(tauri_plugin_dialog::init())
        .plugin(tauri_plugin_opener::init())
        .plugin(tauri_plugin_notification::init())
        .plugin(tauri_plugin_updater::Builder::new().build())
        .plugin(tauri_plugin_process::init())
        .setup(move |app| {
            let handle = app.handle().clone();
            let config_dir = app.path().app_config_dir()?;
            let docs = app
                .path()
                .document_dir()
                .or_else(|_| app.path().home_dir())?;
            let default_dir = docs.join("ScholarTakip");
            let config_path = config_dir.join("settings.json");

            let loaded = settings::load(&config_path, &default_dir);
            if !config_path.exists() {
                if let Err(e) = settings::save(&config_path, &loaded) {
                    eprintln!("settings save failed: {e:#}");
                }
            }
            // Do not register autostart before the user has chosen a profile.
            if !loaded.profile_id.is_empty() {
                apply_autostart(&handle, loaded.autostart);
            }
            let lang = loaded.language.clone();
            let no_profile = loaded.profile_id.is_empty();

            let shared_settings = Arc::new(Mutex::new(loaded));
            let sched = scheduler::Shared::new(shared_settings.clone());
            let bf_shared = backfill::Shared::new(shared_settings.clone());
            let data_path = lock(&shared_settings).data_path();
            backfill::recover_stale_runs(&db::db_path_in(&data_path), &lang);
            backfill::drop_legacy_source(&db::db_path_in(&data_path));
            app.manage(bf_shared);
            app.manage(Arc::new(report::Job::default()));
            app.manage(Arc::new(updater::Pending::default()));
            let state = AppState {
                settings: shared_settings,
                config_path: Arc::new(config_path),
                default_dir: Arc::new(default_dir),
                sched: sched.clone(),
            };
            app.manage(state.clone());

            // Tray
            let open_i = MenuItem::with_id(app, "open", i18n::tr(&lang, "tray.open"), true, None::<&str>)?;
            let refresh_i = MenuItem::with_id(
                app,
                "refresh",
                i18n::tr(&lang, "tray.refresh"),
                !no_profile,
                None::<&str>,
            )?;
            let folder_i =
                MenuItem::with_id(app, "folder", i18n::tr(&lang, "tray.folder"), true, None::<&str>)?;
            let quit_i = MenuItem::with_id(app, "quit", i18n::tr(&lang, "tray.quit"), true, None::<&str>)?;
            let sep = PredefinedMenuItem::separator(app)?;
            let menu = Menu::with_items(app, &[&open_i, &refresh_i, &folder_i, &sep, &quit_i])?;
            app.manage(TrayItems {
                open: open_i,
                refresh: refresh_i,
                folder: folder_i,
                quit: quit_i,
            });
            let icon = app
                .default_window_icon()
                .cloned()
                .ok_or("application icon not found")?;
            let menu_state = state.clone();
            let tray = TrayIconBuilder::with_id("main")
                .icon(icon)
                .tooltip(i18n::product_name(&lang))
                .menu(&menu)
                // Every other macOS menu-bar item opens its menu on a left click; on Windows a
                // left click opens the dashboard and the menu belongs to the right button.
                .show_menu_on_left_click(cfg!(target_os = "macos"))
                .on_menu_event(move |app, event| match event.id.as_ref() {
                    "open" => show_main(app),
                    "refresh" => {
                        menu_state.sched.trigger_now();
                    }
                    "folder" => {
                        if let Err(e) = open_folder(app, &data_dir(&menu_state)) {
                            eprintln!("open folder failed: {e}");
                        }
                    }
                    "quit" => app.exit(0),
                    _ => {}
                });
            // On macOS the left click already opened the menu, so it must not also open a window.
            #[cfg(not(target_os = "macos"))]
            let tray = tray.on_tray_icon_event(|tray, event| {
                if let TrayIconEvent::Click {
                    button: MouseButton::Left,
                    button_state: MouseButtonState::Up,
                    ..
                } = event
                {
                    show_main(tray.app_handle());
                }
            });
            tray.build(app)?;
            apply_language(&handle, &state);

            {
                // Window theme first, then the backdrop (see apply_backdrop). When the effect is
                // unsupported or switched off the flag stays false and the page draws its own
                // opaque background.
                let (theme, backdrop) = {
                    let s = lock(&state.settings);
                    (s.theme.clone(), s.backdrop)
                };
                apply_backdrop(&handle, backdrop, &theme);
            }

            // Without a profile the window always opens, even for an autostart (--hidden) launch.
            if !hidden || no_profile {
                show_main(&handle);
            }

            // Resume articles an earlier session left unmatched (no-op when backfill is off).
            let kick_app = handle.clone();
            tauri::async_runtime::spawn(async move {
                tokio::time::sleep(std::time::Duration::from_secs(20)).await;
                backfill::kick_after_snapshot(&kick_app);
            });
            tauri::async_runtime::spawn(updater::run_auto(handle.clone(), state.settings.clone()));
            tauri::async_runtime::spawn(backfill::refresh_loop(handle.clone()));
            tauri::async_runtime::spawn(backfill::budget_resume_loop(handle.clone()));
            tauri::async_runtime::spawn(weekly_loop(handle.clone(), state.clone()));
            tauri::async_runtime::spawn(scheduler::run(handle, sched));
            Ok(())
        })
        .on_window_event(|window, event| {
            if let WindowEvent::CloseRequested { api, .. } = event {
                if window.label() == updater::WINDOW_LABEL {
                    // Closing the update window postpones the version. While the installer is being
                    // downloaded the window stays (it shows the progress; it can still be minimised).
                    if window.app_handle().state::<Arc<updater::Pending>>().is_installing() {
                        api.prevent_close();
                    } else {
                        updater::snooze_pending(window.app_handle());
                    }
                    return;
                }
                if window.label() == block_notice::WINDOW_LABEL {
                    return; // really closes
                }
                api.prevent_close();
                let _ = window.hide();
                record_visit(window.app_handle(), false);
            }
        })
        .invoke_handler(tauri::generate_handler![
            backdrop_mica,
            backdrop_supported,
            set_backdrop,
            set_theme,
            platform,
            window_visible,
            get_overview,
            get_series,
            get_articles,
            get_article_history,
            get_article_changes,
            get_recent_citations,
            cancel_backfill,
            get_scan_state,
            debug_scan_demo,
            get_log,
            get_events,
            mark_events_read,
            clear_events,
            get_status,
            get_settings,
            save_settings,
            refresh_now,
            get_citation_file,
            set_citation_mark,
            set_venue_index,
            add_citation_by_doi,
            remove_manual_citation,
            export_citation_file_xlsx,
            create_citation_file_pdf,
            block_notice::get_block_info,
            block_notice::close_block_window,
            get_backfill_info,
            backfill_run_now,
            set_backfill_enabled,
            clear_backfill_data,
            get_article_backfill,
            pick_folder,
            open_data_folder,
            open_url,
            export_csv,
            set_article_doi,
            reject_article_match,
            reset_article_override,
            get_health,
            get_citing_works,
            get_panel_countries,
            mark_countries_seen,
            get_citers_meta,
            get_citers_countries,
            get_citers_institutions,
            get_citers_venues,
            get_citers_fields,
            get_citers_types,
            get_citers_who,
            get_citers_influential,
            get_citers_ojp,
            get_ojp_meta,
            get_ojp_notice,
            get_trend,
            get_analysis,
            get_visit_summary,
            get_calendar_days,
            get_budget_pause,
            get_day_detail,
            set_goal,
            get_milestones,
            get_milestone_detail,
            mark_milestones_seen,
            get_risers,
            get_next_steps,
            get_distribution,
            export_xlsx,
            create_report_pdf,
            report_payload,
            report_ready,
            api_key_status,
            save_api_key,
            delete_api_key,
            test_api_key,
            request_openalex_key,
            updater::check_for_updates,
            updater::get_pending_update,
            updater::last_update_check,
            updater::install_update,
            updater::update_later,
            updater::app_version,
        ])
        .build(tauri::generate_context!());

    match app {
        // The event handler only exists for macOS: clicking the Dock icon of an app whose
        // windows are all hidden must bring the dashboard back, as there is nothing else to click.
        Ok(app) => app.run(|_app, event| {
            #[cfg(target_os = "macos")]
            if let tauri::RunEvent::Reopen { .. } = event {
                show_main(_app);
            }
            #[cfg(not(target_os = "macos"))]
            let _ = event;
        }),
        Err(e) => eprintln!("application failed to start: {e}"),
    }
}

#[cfg(test)]
mod tests {
    use super::{mica_supported_build, url_allowed};

    #[test]
    fn mica_needs_windows_11() {
        assert!(!mica_supported_build(0));
        assert!(!mica_supported_build(19045)); // Windows 10 22H2
        assert!(!mica_supported_build(21996));
        assert!(mica_supported_build(22000)); // Windows 11 21H2
        assert!(mica_supported_build(26100));
    }

    #[test]
    fn open_url_allow_list() {
        assert!(url_allowed("https://scholar.google.com/scholar?oi=bibs&hl=en&cites=1,2&scisbd=1"));
        assert!(url_allowed("https://scholar.google.com/citations?view_op=view_citation&user=x"));
        assert!(url_allowed("https://doi.org/10.1234/abc"));
        assert!(url_allowed("https://creativecommons.org/licenses/by/4.0/"));
        assert!(url_allowed("https://www.sqlite.org/copyright.html"));
        assert!(url_allowed("https://github.com/serde-rs/serde"));
        assert!(url_allowed("https://codeberg.org/some/repo"));
        assert!(!url_allowed("https://codeberg.org.evil.example/"));
        assert!(!url_allowed("https://creativecommons.org/"));
        assert!(!url_allowed("https://scholar.google.com/"));
        assert!(!url_allowed("http://scholar.google.com/scholar?x=1"));
        assert!(!url_allowed("javascript:alert(1)"));
        assert!(url_allowed("ms-settings:appsfeatures"));
        assert!(!url_allowed("ms-settings:privacy"));
        assert!(!url_allowed("ms-settings:appsfeatures?x=1"));
    }
}
