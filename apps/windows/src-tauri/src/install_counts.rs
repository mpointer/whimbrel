//! Install counts on the update check, as the Mac's `InstallCounts` and `WeeklyClientId`: a
//! random id that changes every ISO week, and for a new install three facts (the week it was
//! installed, roughly how long ago, whether it has recorded a meeting). No content. Only an
//! install whose first launch was on a build with this file is counted, only after the notice
//! with the switch was answered, and not while the switch is off.

use std::sync::Mutex;

use chrono::{DateTime, Datelike, Utc};

use crate::settings::SettingsFile;

/// Unix seconds of the first launch; 0 for an install that already existed (never counted).
const INSTALLED: &str = "telemetry.installedAt";
const ENABLED: &str = "telemetry.installCountsEnabled";
const NOTICE_SEEN: &str = "telemetry.installCountsNoticeSeen";
const RECORDED: &str = "telemetry.hasRecordedMeeting";
const CLIENT_ID: &str = "telemetry.weeklyClientId";
const CLIENT_WEEK: &str = "telemetry.weeklyClientIdWeek";

fn save(settings: &SettingsFile) {
    if let Err(e) = settings.save() {
        tracing::warn!(error = %e, "could not save the install count settings");
    }
}

fn iso_week(at: DateTime<Utc>) -> String {
    let week = at.iso_week();
    format!("{:04}-W{:02}", week.year(), week.week())
}

/// Call at every launch, before anything creates the database or the settings file. Only the
/// first call decides.
pub fn establish(settings: &mut SettingsFile, existing_install: bool, now: DateTime<Utc>) {
    if settings.get::<i64>(INSTALLED).is_some() {
        return;
    }
    settings.set(INSTALLED, Some(if existing_install { 0 } else { now.timestamp() }));
    save(settings);
}

fn is_counted(settings: &SettingsFile) -> bool {
    settings.get::<i64>(INSTALLED).is_some_and(|at| at > 0)
}

/// On unless turned off.
pub fn is_enabled(settings: &SettingsFile) -> bool {
    settings.get::<bool>(ENABLED).unwrap_or(true)
}

/// The first-run notice still has to be shown.
pub fn needs_notice(settings: &SettingsFile) -> bool {
    is_counted(settings) && !settings.get::<bool>(NOTICE_SEEN).unwrap_or(false)
}

pub fn set_enabled(settings: &mut SettingsFile, on: bool) {
    settings.set(ENABLED, Some(on));
    save(settings);
}

pub fn mark_notice_seen(settings: &mut SettingsFile) {
    settings.set(NOTICE_SEEN, Some(true));
    save(settings);
}

pub fn mark_recorded(settings: &Mutex<SettingsFile>) {
    let mut settings = settings.lock().unwrap_or_else(|e| e.into_inner());
    if settings.get::<bool>(RECORDED) != Some(true) {
        settings.set(RECORDED, Some(true));
        save(&settings);
    }
}

/// The headers one update check carries.
pub fn headers(settings: &mut SettingsFile, version: &str, now: DateTime<Utc>) -> Vec<(&'static str, String)> {
    let week = iso_week(now);
    let kept = settings.get::<String>(CLIENT_ID).filter(|_| settings.get::<String>(CLIENT_WEEK).as_deref() == Some(week.as_str()));
    let id = kept.unwrap_or_else(|| {
        let id: String = rand::random::<[u8; 16]>().iter().map(|b| format!("{b:02x}")).collect();
        settings.set(CLIENT_ID, Some(id.clone()));
        settings.set(CLIENT_WEEK, Some(week.clone()));
        save(settings);
        id
    });
    let mut headers = vec![("X-Whimbrel-Client", id), ("X-Whimbrel-Platform", "windows".to_string()), ("X-Whimbrel-Version", version.to_string())];
    if is_counted(settings) && is_enabled(settings) && !needs_notice(settings) {
        let installed = settings.get::<i64>(INSTALLED).unwrap_or_default();
        let days = now.timestamp() / 86_400 - installed / 86_400;
        let age = if days >= 14 { "14+" } else if days >= 7 { "7-13" } else { "0-6" };
        let recorded = if settings.get::<bool>(RECORDED) == Some(true) { "yes" } else { "no" };
        headers.push(("X-Whimbrel-Install-Week", iso_week(DateTime::from_timestamp(installed, 0).unwrap_or(now))));
        headers.push(("X-Whimbrel-Install-Age", age.to_string()));
        headers.push(("X-Whimbrel-Recorded", recorded.to_string()));
    }
    headers
}

#[cfg(test)]
mod tests {
    use super::*;

    fn at(rfc3339: &str) -> DateTime<Utc> {
        DateTime::parse_from_rfc3339(rfc3339).unwrap().with_timezone(&Utc)
    }

    fn fresh(name: &str) -> SettingsFile {
        let dir = std::env::temp_dir().join(format!("whimbrel-counts-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        SettingsFile::load(&dir.join("settings.json"))
    }

    fn value(headers: &[(&str, String)], name: &str) -> Option<String> {
        headers.iter().find(|(n, _)| *n == name).map(|(_, v)| v.clone())
    }

    #[test]
    fn an_existing_install_sends_only_the_weekly_id() {
        let mut s = fresh("existing");
        establish(&mut s, true, at("2026-12-23T00:00:00Z"));
        establish(&mut s, false, at("2026-12-24T00:00:00Z"));
        mark_notice_seen(&mut s);
        assert_eq!(headers(&mut s, "0.9.96", at("2026-12-24T00:00:00Z")).len(), 3);
    }

    #[test]
    fn a_new_install_sends_the_facts_after_the_notice_and_while_on() {
        let mut s = fresh("facts");
        let installed = at("2026-12-23T23:00:00Z");
        establish(&mut s, false, installed);
        assert_eq!(headers(&mut s, "0.9.96", installed).len(), 3);
        mark_notice_seen(&mut s);
        let sent = headers(&mut s, "0.9.96", installed);
        assert_eq!(value(&sent, "X-Whimbrel-Install-Week").as_deref(), Some("2026-W52"));
        assert_eq!(value(&sent, "X-Whimbrel-Install-Age").as_deref(), Some("0-6"));
        assert_eq!(value(&sent, "X-Whimbrel-Recorded").as_deref(), Some("no"));
        let settings = Mutex::new(s);
        mark_recorded(&settings);
        let mut s = settings.into_inner().unwrap();
        let later = headers(&mut s, "0.9.96", at("2026-12-30T00:00:00Z"));
        assert_eq!(value(&later, "X-Whimbrel-Install-Age").as_deref(), Some("7-13"));
        assert_eq!(value(&later, "X-Whimbrel-Recorded").as_deref(), Some("yes"));
        set_enabled(&mut s, false);
        assert_eq!(headers(&mut s, "0.9.96", installed).len(), 3);
    }

    #[test]
    fn the_id_is_32_hex_and_changes_with_the_week() {
        let mut s = fresh("id");
        let first = value(&headers(&mut s, "1.0.0", at("2026-11-01T23:59:59Z")), "X-Whimbrel-Client").unwrap();
        assert!(first.len() == 32 && first.chars().all(|c| c.is_ascii_hexdigit() && !c.is_ascii_uppercase()));
        let same = value(&headers(&mut s, "1.0.0", at("2026-10-27T00:00:00Z")), "X-Whimbrel-Client").unwrap();
        let next = value(&headers(&mut s, "1.0.0", at("2026-11-02T00:00:00Z")), "X-Whimbrel-Client").unwrap();
        assert_eq!(first, same);
        assert_ne!(first, next);
    }
}
