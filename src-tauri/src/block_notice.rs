//! The pop-up shown when Google Scholar refuses the profile page (CAPTCHA, 403, 429). It only
//! tells the user; nothing here tries to get around the block or changes when it is retried.

use std::sync::Arc;

use chrono::{DateTime, Duration, Utc};
use serde::Serialize;
use tauri::{AppHandle, Manager, State, WebviewUrl, WebviewWindowBuilder};

use crate::scheduler::{self, lock};
use crate::{db, AppState};

pub const WINDOW_LABEL: &str = "blocked";
/// `app_state`: when the window was last opened.
pub const STATE_SHOWN: &str = "block_notice_shown";
/// Least time between two windows the user did not ask for.
const REPEAT_HOURS: i64 = 24;

/// What is known after a failed attempt, or at the end of a cycle.
#[derive(Debug, Clone, Copy, Default)]
pub struct Situation {
    /// The latest attempt was refused by Google.
    pub blocked: bool,
    /// The user asked for this check, or there is no snapshot yet (first setup).
    pub user_asked: bool,
    /// All attempts of the cycle have failed and no more will follow.
    pub cycle_failed: bool,
    pub shown_this_cycle: bool,
    pub notify_enabled: bool,
    pub last_shown: Option<DateTime<Utc>>,
}

pub fn should_show(now: DateTime<Utc>, s: &Situation) -> bool {
    if !s.blocked || s.shown_this_cycle {
        return false;
    }
    if s.user_asked {
        return true;
    }
    // `abs`: a time from a clock that was ahead must not silence the window for ever
    s.cycle_failed && s.notify_enabled && s.last_shown.is_none_or(|t| (now - t).abs() >= Duration::hours(REPEAT_HOURS))
}

/// Opens the window, or brings the open one to the front. Not for the main thread's event
/// handlers (window creation waits for it).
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
    let built = WebviewWindowBuilder::new(app, WINDOW_LABEL, WebviewUrl::App("blocked.html".into()))
        .title("Scholar Citation Tracker")
        .inner_size(480.0, 430.0)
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
        Err(e) => eprintln!("block window failed: {e}"),
    }
}

#[derive(Debug, Clone, Serialize)]
pub struct BlockInfo {
    /// Localized technical reason of the last refused attempt.
    pub detail: String,
    pub has_data: bool,
    pub next_run: Option<String>,
    pub retry_at: Option<String>,
}

#[tauri::command]
pub async fn get_block_info(state: State<'_, AppState>) -> Result<BlockInfo, String> {
    let sched: Arc<scheduler::Shared> = state.sched.clone();
    let path = db::db_path_in(&lock(&state.settings).data_path());
    let has_data = tauri::async_runtime::spawn_blocking(move || {
        db::open(&path).and_then(|c| db::latest_snapshot(&c)).map(|s| s.is_some())
    })
    .await
    .map_err(|e| e.to_string())?
    .map_err(|e| format!("{e:#}"))?;
    let status = sched.status();
    Ok(BlockInfo { detail: sched.block_detail(), has_data, next_run: status.next_run, retry_at: status.retry_at })
}

#[tauri::command]
pub async fn close_block_window(app: AppHandle) -> Result<(), String> {
    if let Some(w) = app.get_webview_window(WINDOW_LABEL) {
        w.destroy().map_err(|e| e.to_string())?;
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn now() -> DateTime<Utc> {
        db::parse_ts("2026-12-25T10:00:00Z").expect("ts")
    }

    #[test]
    fn a_user_check_shows_it_after_the_first_blocked_attempt_once() {
        let s = Situation { blocked: true, user_asked: true, ..Situation::default() };
        // no matter whether notifications are on or one was shown a minute ago
        assert!(should_show(now(), &s));
        assert!(should_show(now(), &Situation { last_shown: Some(now()), ..s }));
        assert!(!should_show(now(), &Situation { shown_this_cycle: true, ..s }));
        assert!(!should_show(now(), &Situation { shown_this_cycle: true, cycle_failed: true, ..s }));
    }

    #[test]
    fn other_errors_never_show_it() {
        let s = Situation { user_asked: true, cycle_failed: true, notify_enabled: true, ..Situation::default() };
        assert!(!should_show(now(), &s));
    }

    #[test]
    fn a_background_cycle_waits_for_the_last_attempt_and_shows_it_once_a_day() {
        let s = Situation { blocked: true, cycle_failed: true, notify_enabled: true, ..Situation::default() };
        assert!(should_show(now(), &s));
        assert!(!should_show(now(), &Situation { cycle_failed: false, ..s }), "not before the cycle is over");
        assert!(!should_show(now(), &Situation { notify_enabled: false, ..s }));
        let ago = |h| Some(now() - Duration::hours(h));
        assert!(!should_show(now(), &Situation { last_shown: ago(23), ..s }));
        assert!(should_show(now(), &Situation { last_shown: ago(24), ..s }));
        assert!(!should_show(now(), &Situation { last_shown: ago(-1), ..s }));
        assert!(should_show(now(), &Situation { last_shown: ago(-400), ..s }));
    }
}
