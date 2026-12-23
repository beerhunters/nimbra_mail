//! Persistent preferences for the built-in macOS Calendar drawer and meeting alerts
//! (stored in `calendar.json` inside Nimbra's data folder, mirroring `tray.rs`).

use serde::{Deserialize, Serialize};

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct CalendarPrefs {
    /// Minutes before a meeting to pop up the Join alert (1, 2, 5, or 10).
    pub lead_mins: u32,
    /// macOS calendar identifiers hidden from the drawer and meeting alerts.
    pub hidden_calendars: Vec<String>,
    /// macOS system sound name played when the meeting countdown reaches 00:00 (empty = silent).
    pub meeting_sound: String,
    /// Whether the right-side Calendar drawer was left open on the previous run.
    pub drawer_open: bool,
}

impl Default for CalendarPrefs {
    fn default() -> Self {
        Self {
            lead_mins: 2,
            hidden_calendars: Vec::new(),
            meeting_sound: "Glass".to_string(),
            drawer_open: false,
        }
    }
}

fn path() -> Option<std::path::PathBuf> {
    crate::folders::data_file("calendar.json")
}

pub fn load() -> CalendarPrefs {
    crate::window_frame::kept()
        .then(path)
        .flatten()
        .and_then(|p| std::fs::read(p).ok())
        .and_then(|bytes| serde_json::from_slice(&bytes).ok())
        .unwrap_or_default()
}

pub fn save(prefs: &CalendarPrefs) {
    let Some(path) = path().filter(|_| crate::window_frame::kept()) else {
        return;
    };
    let Ok(json) = serde_json::to_vec_pretty(prefs) else {
        return;
    };
    std::thread::spawn(move || {
        let partial = path.with_extension("json.partial");
        let _ = path
            .parent()
            .map_or(Ok(()), std::fs::create_dir_all)
            .and_then(|()| std::fs::write(&partial, json))
            .and_then(|()| std::fs::rename(&partial, &path));
    });
}
