//! What offline mode needs, kept on disk per account (under
//! `<config>/offline/<account id>/`), like Steam's own client does:
//!
//! - `account.json`: the last successful sign-in (name, avatar, country,
//!   owned apps from PICS with launch options and cloud settings, friends).
//! - `playtime.json`: play sessions while not connected to Steam.
//! - `cloud-pending.json`: games whose saves still need uploading.
//! - `stats/<app>.json`: a game's stats and achievements, with changes made
//!   offline that still need sending.
//!
//! Nothing here is a credential; refresh tokens live in the OS credential
//! store (or `0600` fallback file).

use crate::ipc::protocol::Stats;
use model::{AppId, OwnedApp, Persona, Relationship, SteamId};
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

/// Send play time and stats recorded offline to Steam once back online
/// (`Player.RecordDisconnectedPlaytime`, `ClientStoreUserStats2`), as
/// Steam's own client does.
pub const SEND_TO_STEAM: bool = true;

pub(crate) fn dir(steam_id: SteamId) -> PathBuf {
    crate::store::config_dir().join("offline").join(model::account_id(steam_id).to_string())
}

pub(crate) fn read<T: for<'de> Deserialize<'de>>(path: &Path) -> Option<T> {
    serde_json::from_str(&std::fs::read_to_string(path).ok()?).ok()
}

/// Write through a private (0600) unique temporary file so a crash never leaves half a file.
pub(crate) fn write<T: Serialize>(path: &Path, value: &T) {
    let Ok(json) = serde_json::to_string(value) else { return };
    if let Err(e) = crate::store::write_private(path, json.as_bytes()) {
        tracing::warn!("couldn't save {}: {e}", path.display());
    }
}

fn now() -> u64 {
    std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_secs()).unwrap_or(0)
}

/// The last successful sign-in, enough to show the library offline.
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct AccountCache {
    pub steam_id: SteamId,
    pub account: String,
    pub persona_name: String,
    pub avatar_hash: Option<String>,
    pub country: String,
    pub apps: Vec<OwnedApp>,
    pub friends: Vec<(SteamId, Relationship)>,
    /// Friends' names and avatars (their status isn't kept: it's unknown offline).
    pub personas: Vec<Persona>,
    /// Unix seconds of the snapshot.
    pub saved: u64,
}

pub fn load_account(steam_id: SteamId) -> Option<AccountCache> {
    read(&dir(steam_id).join("account.json"))
}

pub fn save_account(cache: &AccountCache) {
    if cache.steam_id == 0 || cache.apps.is_empty() {
        return; // Never replace a good snapshot with an empty one.
    }
    write(&dir(cache.steam_id).join("account.json"), cache);
}

/// One stretch of play while not connected to Steam.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PlaySession {
    pub app_id: AppId,
    /// Unix seconds.
    pub start: u64,
    pub seconds: u64,
    /// Played in offline mode (`false`: the connection dropped while playing).
    pub offline: bool,
    /// Sent to Steam since.
    #[serde(default)]
    pub reported: bool,
}

fn playtime_path(steam_id: SteamId) -> PathBuf {
    dir(steam_id).join("playtime.json")
}

pub fn play_sessions(steam_id: SteamId) -> Vec<PlaySession> {
    play_sessions_at(&playtime_path(steam_id))
}

fn play_sessions_at(path: &Path) -> Vec<PlaySession> {
    read(path).unwrap_or_default()
}

pub fn record_play(steam_id: SteamId, s: PlaySession) {
    record_play_at(&playtime_path(steam_id), s);
}

fn record_play_at(path: &Path, s: PlaySession) {
    if s.seconds == 0 {
        return;
    }
    let mut list = play_sessions_at(path);
    list.push(s);
    write(path, &list);
}

/// Mark these sessions as sent to Steam.
pub fn mark_reported(steam_id: SteamId, sent: &[PlaySession]) {
    mark_reported_at(&playtime_path(steam_id), sent);
}

fn mark_reported_at(path: &Path, sent: &[PlaySession]) {
    let mut list = play_sessions_at(path);
    for s in list.iter_mut() {
        if sent.iter().any(|x| x.app_id == s.app_id && x.start == s.start && x.seconds == s.seconds && x.offline == s.offline) {
            s.reported = true;
        }
    }
    write(path, &list);
}

/// Per game: (seconds played while not connected, of those not on Steam yet).
pub fn playtime_totals(sessions: &[PlaySession]) -> Vec<(AppId, u64, u64)> {
    let mut by_app: BTreeMap<AppId, (u64, u64)> = BTreeMap::new();
    for s in sessions {
        let e = by_app.entry(s.app_id).or_default();
        e.0 += s.seconds;
        if !s.reported {
            e.1 += s.seconds;
        }
    }
    by_app.into_iter().map(|(a, (total, pending))| (a, total, pending)).collect()
}

/// Games whose saves changed while offline: (app, install folder).
fn cloud_path(steam_id: SteamId) -> PathBuf {
    dir(steam_id).join("cloud-pending.json")
}

pub fn cloud_pending(steam_id: SteamId) -> Vec<(AppId, PathBuf)> {
    read(&cloud_path(steam_id)).unwrap_or_default()
}

pub fn add_cloud_pending(steam_id: SteamId, app_id: AppId, install_dir: &Path) {
    let mut list = cloud_pending(steam_id);
    list.retain(|(a, _)| *a != app_id);
    list.push((app_id, install_dir.to_path_buf()));
    write(&cloud_path(steam_id), &list);
}

pub fn remove_cloud_pending(steam_id: SteamId, app_id: AppId) {
    let mut list = cloud_pending(steam_id);
    let before = list.len();
    list.retain(|(a, _)| *a != app_id);
    if list.len() != before {
        write(&cloud_path(steam_id), &list);
    }
}

/// A game's stats as last loaded from Steam, plus changes made offline.
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct GameStats {
    pub stats: Option<Stats>,
    /// Stat id -> value, stored by the game while offline.
    pub pending: BTreeMap<u32, u32>,
    /// The game asked for a reset while offline.
    pub reset: bool,
}

fn stats_path(steam_id: SteamId, app_id: AppId) -> PathBuf {
    dir(steam_id).join("stats").join(format!("{app_id}.json"))
}

pub fn load_stats(steam_id: SteamId, app_id: AppId) -> GameStats {
    read(&stats_path(steam_id, app_id)).unwrap_or_default()
}

pub fn save_stats(steam_id: SteamId, app_id: AppId, s: &GameStats) {
    write(&stats_path(steam_id, app_id), s);
}

/// Remember stats Steam just sent (keeps pending offline changes).
pub fn remember_stats(steam_id: SteamId, app_id: AppId, stats: &Stats) {
    let mut g = load_stats(steam_id, app_id);
    g.stats = Some(stats.clone());
    save_stats(steam_id, app_id, &g);
}

/// The game stored stats while offline: keep them for later and show them
/// to the game next time it starts offline.
pub fn store_offline(steam_id: SteamId, app_id: AppId, values: &[(u32, u32)], reset: bool) {
    let mut g = load_stats(steam_id, app_id);
    if reset {
        g.reset = true;
        g.pending.clear();
    }
    for &(id, v) in values {
        g.pending.insert(id, v);
    }
    save_stats(steam_id, app_id, &g);
}

/// Offline stat/achievement changes on top of an existing stats snapshot.
pub fn apply_pending(s: &mut Stats, g: &GameStats) {
    if g.reset {
        for st in &mut s.stats {
            st.value = st.default;
        }
        for a in &mut s.achievements {
            a.unlocked = false;
            a.unlock_time = 0;
        }
    }
    for st in &mut s.stats {
        if let Some(v) = g.pending.get(&st.id) {
            st.value = *v;
        }
    }
    for a in &mut s.achievements {
        if let Some(bits) = g.pending.get(&a.block) {
            let on = (bits >> a.bit) & 1 == 1;
            if on && !a.unlocked {
                a.unlock_time = now() as u32;
            }
            a.unlocked = on;
        }
    }
}

/// Cached stats with offline changes applied, for a game starting offline.
pub fn offline_view(g: &GameStats) -> Option<Stats> {
    let mut s = g.stats.clone()?;
    apply_pending(&mut s, g);
    Some(s)
}

/// Steam's own local copy of a game's stats schema and cached values
/// (`appcache/stats/UserGameStatsSchema_<app>.bin` and
/// `UserGameStats_<account>_<app>.bin`). Official Steam keeps these on disk,
/// so games still know every stat and achievement name before Steam or
/// Aurora has fetched them for this account.
pub fn appcache_stats(steam_root: &Path, account_id: u32, app_id: AppId, language: &str) -> Option<Stats> {
    let dir = steam_root.join("appcache").join("stats");
    let bytes = std::fs::read(dir.join(format!("UserGameStatsSchema_{app_id}.bin"))).ok()?;
    let schema = vdf::binary::parse(&bytes).ok()?;
    let mut stats = crate::ipc::parse_schema(&schema, app_id, language);
    if stats.stats.is_empty() && stats.achievements.is_empty() {
        return None;
    }
    if account_id != 0 {
        if let Ok(bytes) = std::fs::read(dir.join(format!("UserGameStats_{account_id}_{app_id}.bin"))) {
            if let Ok(cache) = vdf::binary::parse(&bytes) {
                apply_steam_cache(&mut stats, &cache);
            }
        }
    }
    Some(stats)
}

/// Values from Steam's `UserGameStats_<account>_<app>.bin`: inside `cache`,
/// each stat id holds `data` (raw bits; for an achievement block, one bit
/// per achievement) and achievement blocks also hold `AchievementTimes`
/// keyed by bit number.
fn apply_steam_cache(stats: &mut Stats, obj: &vdf::Obj) {
    let Some(cache) = obj.obj("cache") else { return };
    if let Some(crc) = cache.str("crc").and_then(|s| s.parse::<u32>().ok()) {
        stats.crc = crc;
    }
    for (key, value) in cache.iter() {
        let Ok(id) = key.parse::<u32>() else { continue };
        let Some(entry) = value.as_obj() else { continue };
        let data = entry.str("data").and_then(|s| s.parse::<u32>().ok());
        if let Some(v) = data {
            if let Some(s) = stats.stats.iter_mut().find(|s| s.id == id) {
                s.value = v;
            }
        }
        let times = entry.obj("AchievementTimes");
        for a in stats.achievements.iter_mut().filter(|a| a.block == id) {
            let bit_set = data.is_some_and(|bits| a.bit < 32 && ((bits >> a.bit) & 1 == 1));
            let time = times.and_then(|t| t.str(&a.bit.to_string())).and_then(|s| s.parse::<u32>().ok()).unwrap_or(0);
            a.unlocked = bit_set || time != 0;
            a.unlock_time = if a.unlocked { time } else { 0 };
        }
    }
}

/// Stats for a game while it runs on Aurora's steamclient and Steam can't be
/// asked (offline, or the request failed): Aurora's own cache with offline
/// changes, else Steam's local appcache schema and values (with any offline
/// changes on top).
pub fn local_stats(steam_root: Option<&Path>, steam_id: SteamId, app_id: AppId, language: &str) -> Option<Stats> {
    let cached = load_stats(steam_id, app_id);
    if let Some(s) = offline_view(&cached) {
        return Some(s);
    }
    let mut stats = appcache_stats(steam_root?, model::account_id(steam_id), app_id, language)?;
    apply_pending(&mut stats, &cached);
    Some(stats)
}

/// Every game with stats waiting to be sent.
pub fn stats_pending(steam_id: SteamId) -> Vec<AppId> {
    let Ok(entries) = std::fs::read_dir(dir(steam_id).join("stats")) else { return Vec::new() };
    entries
        .flatten()
        .filter_map(|e| e.path().file_stem()?.to_str()?.parse::<AppId>().ok())
        .filter(|app| {
            let g = load_stats(steam_id, *app);
            !g.pending.is_empty() || g.reset
        })
        .collect()
}

/// The pending changes were sent: forget them.
pub fn stats_sent(steam_id: SteamId, app_id: AppId) {
    let mut g = load_stats(steam_id, app_id);
    g.pending.clear();
    g.reset = false;
    save_stats(steam_id, app_id, &g);
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::ipc::protocol::{Achievement, Stat};

    #[test]
    fn totals_split_reported() {
        let s = |app, secs, reported| PlaySession { app_id: app, start: 1, seconds: secs, offline: true, reported };
        let t = playtime_totals(&[s(10, 60, true), s(10, 120, false), s(20, 30, false)]);
        assert_eq!(t, vec![(10, 180, 120), (20, 30, 30)]);
    }

    #[test]
    fn record_play_and_mark_reported_roundtrip() {
        let dir = std::env::temp_dir().join(format!("sir-offline-playtime-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let p = dir.join("playtime.json");

        // Zero-second sessions are ignored.
        record_play_at(&p, PlaySession { app_id: 440, start: 1000, seconds: 0, offline: true, reported: false });
        assert!(play_sessions_at(&p).is_empty());

        let s1 = PlaySession { app_id: 440, start: 1000, seconds: 180, offline: true, reported: false };
        let s2 = PlaySession { app_id: 730, start: 2000, seconds: 90, offline: false, reported: false };
        record_play_at(&p, s1.clone());
        record_play_at(&p, s2.clone());
        assert_eq!(play_sessions_at(&p), vec![s1.clone(), s2.clone()]);

        // Mark only s1 reported; s2 stays pending.
        mark_reported_at(&p, &[s1.clone()]);
        let after = play_sessions_at(&p);
        assert!(after[0].reported);
        assert!(!after[1].reported);
        assert_eq!(playtime_totals(&after), vec![(440, 180, 0), (730, 90, 90)]);

        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn offline_changes_show_on_top_of_cache() {
        let g = GameStats {
            stats: Some(Stats {
                crc: 1,
                stats: vec![Stat { id: 1, name: "Wins".into(), kind: 1, value: 3, ..Default::default() }, Stat { id: 21, kind: 4, ..Default::default() }],
                achievements: vec![Achievement { name: "A".into(), block: 21, bit: 1, ..Default::default() }],
            }),
            pending: [(1, 5), (21, 0b10)].into_iter().collect(),
            reset: false,
        };
        let v = offline_view(&g).unwrap();
        assert_eq!(v.stats[0].value, 5);
        assert!(v.achievements[0].unlocked);
        assert!(offline_view(&GameStats::default()).is_none());
    }

    /// Binary KeyValues writer for appcache fixtures (all leaves as strings).
    fn bin_kv(obj: &vdf::Obj, out: &mut Vec<u8>) {
        for (k, v) in obj.iter() {
            match v {
                vdf::Value::Obj(o) => {
                    out.push(0);
                    out.extend_from_slice(k.as_bytes());
                    out.push(0);
                    bin_kv(o, out);
                }
                vdf::Value::Str(s) => {
                    out.push(1);
                    out.extend_from_slice(k.as_bytes());
                    out.push(0);
                    out.extend_from_slice(s.as_bytes());
                    out.push(0);
                }
            }
        }
        out.push(8);
    }

    #[test]
    fn appcache_stats_reads_schema_and_user_values() {
        let root = std::env::temp_dir().join(format!("sir-offline-appcache-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        let dir = root.join("appcache").join("stats");
        std::fs::create_dir_all(&dir).unwrap();
        let schema = r#""480" { "stats" {
            "1" { "type" "4" "id" "1" "bits" {
                "0" { "name" "ACH_ONE" "bit" "0" "display" { "name" { "english" "First" "spanish" "Primero" } "desc" { "english" "Do it." } "hidden" "0" "icon" "a.jpg" "icon_gray" "b.jpg" } }
                "3" { "name" "ACH_FOUR" "bit" "3" "display" { "name" { "english" "Fourth" } "desc" { "english" "Do more." } } } } }
        } }"#;
        let mut bin = Vec::new();
        bin_kv(&vdf::parse(schema).unwrap(), &mut bin);
        std::fs::write(dir.join("UserGameStatsSchema_480.bin"), &bin).unwrap();

        // Schema only: names exist even before any values were cached.
        let s = appcache_stats(&root, 1, 480, "spanish").unwrap();
        assert_eq!(s.achievements.len(), 2);
        assert_eq!(s.achievements[0].name, "ACH_ONE");
        assert_eq!(s.achievements[0].display_name, "Primero");
        assert!(!s.achievements[0].unlocked);

        // Steam's user cache adds values, unlock bits and times.
        let cache = r#""cache" { "crc" "123" "PendingChanges" "0" "1" { "data" "9" "AchievementTimes" { "0" "1700000000" } } }"#;
        let mut bin = Vec::new();
        bin_kv(&vdf::parse(cache).unwrap(), &mut bin);
        std::fs::write(dir.join("UserGameStats_1_480.bin"), &bin).unwrap();
        let s = appcache_stats(&root, 1, 480, "english").unwrap();
        assert_eq!(s.crc, 123);
        let block = s.stats.iter().find(|s| s.id == 1).unwrap();
        assert_eq!(block.value, 9);
        assert!(s.achievements[0].unlocked);
        assert_eq!(s.achievements[0].unlock_time, 1700000000);
        assert!(s.achievements[1].unlocked);
        assert_eq!(s.achievements[1].unlock_time, 0);

        assert!(appcache_stats(&root, 1, 999, "english").is_none());
        let _ = std::fs::remove_dir_all(&root);
    }
}
