//! The account's other machines, as the sessions sidebar lists them: what each one is called,
//! what it runs on, how lately it was heard from, and the sessions it syncs here.
//!
//! The list is the same `GET /api/shares` the Devices view reads ([`crate::devices`]), kept in
//! one place so a sidebar row costs nothing to draw: a timer refreshes the global, and the
//! sidebar reads what it holds.

use std::time::Duration;

use account::{AccountStore, Client};
use gpui::{App, AppContext as _, Global};
use ui::IconName;

use crate::sharing::{self, SharedItem};

/// How often the devices are read again when the list is moving. A device's own sessions
/// stream to it; this list only has to be fresh enough for "a minute ago" to be true.
const POLL: Duration = Duration::from_secs(30);

/// How far the reads drift apart while the answer keeps coming back the same. This is one
/// request per running copy of Athas, forever, and an account's machines change a few times a
/// day at most -- reading it every half minute asked the service two thousand times a day to
/// be told nothing had happened.
const SETTLED_POLL: Duration = Duration::from_secs(10 * 60);

/// A machine of this account's, with the sessions it syncs.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Device {
    /// The id of the install whose session arrived first; what a row is keyed on for the UI.
    pub id: String,
    /// What the machines of this row have in common: their name, lowercased. Empty for the
    /// snapshots that never said what machine they came from.
    pub key: String,
    pub name: String,
    pub platform: Platform,
    /// The machine Athas runs on here.
    pub here: bool,
    pub sessions: Vec<DeviceSession>,
    /// When the newest of its sessions was last synced, in milliseconds since the epoch.
    pub last_seen: i64,
}

/// One session a device syncs, as a row under it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct DeviceSession {
    /// The snapshot's id, which the device-session tab opens.
    pub share_id: String,
    /// The session's own id on the machine that runs it; on this machine, the session to open.
    pub source_id: Option<String>,
    pub title: String,
    pub updated_at: i64,
}

/// What a device runs, as far as its name says. The share carries no platform of its own, so
/// this reads the host name the way a person would -- a MacBook is a Mac, `DESKTOP-4F21QA` is
/// Windows' own default name -- and shows a plain machine when the name says nothing.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Platform {
    Mac,
    Windows,
    Linux,
    #[default]
    Unknown,
}

impl Platform {
    pub fn icon(self) -> IconName {
        match self {
            Platform::Mac => IconName::BrandApple,
            Platform::Windows => IconName::BrandWindows,
            Platform::Linux => IconName::BrandLinux,
            Platform::Unknown => IconName::Monitor,
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            Platform::Mac => "macOS",
            Platform::Windows => "Windows",
            Platform::Linux => "Linux",
            Platform::Unknown => "Unknown system",
        }
    }
}

/// The platform a device name points at (`Mehmet's MacBook Pro` → [`Platform::Mac`]).
pub fn platform_of(name: &str) -> Platform {
    let name = name.to_lowercase();
    let word = |needle: &str| name.split(|c: char| !c.is_ascii_alphanumeric()).any(|part| part == needle);
    if name.contains("macbook") || name.contains("imac") || word("mac") || name.contains("mac mini") || name.contains("mac studio") || word("macos") {
        return Platform::Mac;
    }
    // Windows names a new machine `DESKTOP-XXXXXXX` or `LAPTOP-XXXXXXX`.
    if name.starts_with("desktop-") || name.starts_with("laptop-") || word("windows") || word("pc") || word("win") {
        return Platform::Windows;
    }
    if word("linux") || word("ubuntu") || word("fedora") || word("debian") || word("arch") || word("nixos") {
        return Platform::Linux;
    }
    Platform::Unknown
}

/// What this machine runs, which needs no guessing: the build knows.
pub fn local_platform() -> Platform {
    if cfg!(target_os = "macos") {
        Platform::Mac
    } else if cfg!(target_os = "windows") {
        Platform::Windows
    } else if cfg!(target_os = "linux") {
        Platform::Linux
    } else {
        Platform::Unknown
    }
}

/// This machine as a row of the list, for a list that does not hold it yet: with session sync
/// off it syncs nothing, and a list of your machines that leaves out the one in front of you
/// reads as broken.
pub fn this_device(now: i64) -> Device {
    Device {
        id: sharing::device_id(),
        key: sharing::device_name().to_lowercase(),
        name: sharing::device_name(),
        platform: local_platform(),
        here: true,
        sessions: Vec::new(),
        last_seen: now,
    }
}

/// How lately a device was heard from, which is how lately one of its sessions synced.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Presence {
    /// Syncing right now.
    Active,
    /// Quiet for a few minutes; the machine is likely still awake.
    Idle,
    /// Nothing for a long while: asleep, closed, or not running Athas.
    Away,
}

impl Presence {
    pub fn label(self) -> &'static str {
        match self {
            Presence::Active => "Active",
            Presence::Idle => "Idle",
            Presence::Away => "Away",
        }
    }
}

/// Active while a session synced in the last two minutes, idle for the next half hour.
pub fn presence(last_seen: i64, now: i64) -> Presence {
    let since = now.saturating_sub(last_seen);
    if last_seen > 0 && since <= 2 * 60_000 {
        Presence::Active
    } else if last_seen > 0 && since <= 30 * 60_000 {
        Presence::Idle
    } else {
        Presence::Away
    }
}

/// How a device in the list reads now. The machine in front of you is awake whatever its
/// sessions last said: it is drawing this row.
pub fn presence_of(device: &Device, now: i64) -> Presence {
    if device.here { Presence::Active } else { presence(device.last_seen, now) }
}

/// The synced sessions grouped by the machine that runs them, the machine heard from last
/// first and this one last of all.
///
/// A machine is its name, not its install: every Athas on it keeps a device id of its own, so
/// the same laptop publishing from two builds would otherwise read as two machines.
///
/// A snapshot whose publisher never said what machine it came from is left out. Those are the
/// builds from before Athas sent a name, which are also the builds from before a session could
/// be driven from another machine: listing them as machines you can reach would be a row of hex
/// that answers nothing and does nothing. Their sessions are still in the web library.
pub fn group(items: &[SharedItem], device_id: &str, this_name: &str) -> Vec<Device> {
    group_named(items, device_id, this_name, &|_| None)
}

/// [`group`], with the names the user gave the machines ([`chosen_name`]) in place of the ones
/// they publish.
pub fn group_with_names(items: &[SharedItem], device_id: &str, this_name: &str, cx: &App) -> Vec<Device> {
    let names = names(cx);
    group_named(items, device_id, this_name, &|key: &str| {
        names.get(key).and_then(|value| value.as_str()).map(str::to_string).filter(|name| !name.is_empty())
    })
}

fn group_named(items: &[SharedItem], device_id: &str, this_name: &str, chosen: &dyn Fn(&str) -> Option<String>) -> Vec<Device> {
    let mut devices: Vec<Device> = Vec::new();
    let mut sessions: Vec<&SharedItem> = items.iter().filter(|item| item.is_synced_session()).collect();
    sessions.sort_by(|a, b| b.updated_at.cmp(&a.updated_at));
    for item in sessions {
        let Some(id) = item.device_id.clone() else { continue };
        let Some(key) = item.device_name.as_deref().map(str::trim).filter(|name| !name.is_empty()).map(str::to_lowercase) else { continue };
        let session =
            DeviceSession { share_id: item.id.clone(), source_id: item.source_id.clone(), title: item.title.clone(), updated_at: item.updated_at };
        // The machine in front of you, whichever of its installs published this.
        let here = id == device_id || key == this_name.trim().to_lowercase();
        match devices.iter_mut().find(|device| device.key == key) {
            Some(device) => {
                device.last_seen = device.last_seen.max(item.updated_at);
                device.here |= here;
                device.sessions.push(session);
            }
            None => {
                let published = item.device_label();
                // The mark goes with the machine, not with what it was called here: a Windows
                // box renamed "work" is still a Windows box.
                let platform = platform_of(&published);
                let name = chosen(&key).unwrap_or(published);
                devices.push(Device {
                    here,
                    platform,
                    last_seen: item.updated_at,
                    name,
                    key,
                    id,
                    sessions: vec![session],
                });
            }
        }
    }
    devices.sort_by_key(|device| device.here);
    devices
}

/// Where the names the user gave machines are kept, by the name the machine itself publishes.
const NAMES_KEY: &str = "deviceNames";

fn names(cx: &App) -> serde_json::Map<String, serde_json::Value> {
    if cx.try_global::<settings::SettingsStore>().is_none() {
        return Default::default();
    }
    match settings::get(cx).extra.get(NAMES_KEY) {
        Some(serde_json::Value::Object(map)) => map.clone(),
        _ => Default::default(),
    }
}

/// The name the user gave the machine that publishes under `published`, if they gave it one.
pub fn chosen_name(published: &str, cx: &App) -> Option<String> {
    names(cx).get(&published.trim().to_lowercase()).and_then(|value| value.as_str()).map(str::to_string).filter(|name| !name.is_empty())
}

/// Renames a machine, or (with `None`) gives back the name it publishes.
///
/// This machine takes the name with it: it publishes under the new one, so every device of this
/// account sees the change. Another machine is renamed here only -- it goes on publishing what
/// it calls itself, and the machine in front of its owner is the one that may rename it.
pub fn rename(published: &str, name: Option<String>, cx: &mut App) {
    let key = published.trim().to_lowercase();
    let host = sharing::host_device_name().trim().to_lowercase();
    // This machine is kept under the name it was born with, which never changes; renaming it
    // twice would otherwise leave the first name behind to be read again at the next start.
    let this = key == host || key == sharing::device_name().trim().to_lowercase();
    let key = if this { host } else { key };
    let name = name.map(|name| name.trim().chars().take(80).collect::<String>()).filter(|name| !name.is_empty());
    if cx.try_global::<settings::SettingsStore>().is_some() {
        let mut map = names(cx);
        match &name {
            Some(name) => map.insert(key.clone(), serde_json::Value::String(name.clone())),
            None => map.remove(&key),
        };
        settings::update(cx, move |settings| {
            settings.extra.insert(NAMES_KEY.into(), serde_json::Value::Object(map));
        });
    }
    if this {
        sharing::set_device_name(name);
    }
    refresh(cx);
}

/// Puts the name this machine was given back in place of its host name, at startup.
pub fn apply_chosen_name(cx: &App) {
    let host = sharing::host_device_name();
    sharing::set_device_name(chosen_name(&host, cx));
}

/// The devices as they were last read, for anything that draws them.
#[derive(Default)]
pub struct DeviceList {
    devices: Vec<Device>,
    sessions_enabled: bool,
    loaded: bool,
    watching: bool,
}

impl Global for DeviceList {}

/// Every machine of this account's, this one included.
pub fn devices(cx: &App) -> &[Device] {
    cx.try_global::<DeviceList>().map_or(&[], |list| list.devices.as_slice())
}

/// Whether the account syncs sessions at all; with it off there is nothing to list anywhere.
pub fn sync_on(cx: &App) -> bool {
    cx.try_global::<DeviceList>().is_some_and(|list| list.sessions_enabled)
}

/// Whether the first answer has arrived, so an empty list can say "none" instead of nothing.
pub fn loaded(cx: &App) -> bool {
    cx.try_global::<DeviceList>().is_some_and(|list| list.loaded)
}

fn session(cx: &App) -> Option<(Client, String)> {
    let store = AccountStore::global(cx)?;
    let store = store.read(cx);
    Some((store.client().clone(), store.token()?.to_string()))
}

/// Keeps the list fresh while the app runs. Called once, beside the other watchers.
pub fn watch(cx: &mut App) {
    if cx.default_global::<DeviceList>().watching {
        return;
    }
    cx.default_global::<DeviceList>().watching = true;
    apply_chosen_name(cx);
    cx.spawn(async move |cx| {
        let mut interval = POLL;
        let mut until_next = Duration::ZERO;
        let mut was_active = false;
        loop {
            let active = cx.update(window_is_active);
            // Coming back to the window is the moment the sidebar is read, so the list is
            // refreshed then rather than up to `interval` later.
            if active && !was_active {
                until_next = Duration::ZERO;
                interval = POLL;
            }
            was_active = active;

            // Nothing reads this list while the app is behind another window. A copy left open
            // overnight used to ask about devices nobody could see, two and a half thousand
            // times before morning.
            if active && until_next.is_zero() {
                let changed = match cx.update(|cx| session(cx)) {
                    Some((client, token)) => {
                        match cx.background_spawn(async move { sharing::fetch_options(&client, &token) }).await {
                            Ok(options) => cx.update(|cx| {
                                let devices = group_with_names(&options.items, &sharing::device_id(), &sharing::device_name(), cx);
                                set(devices, options.sessions_enabled, cx)
                            }),
                            // A failed read is not an answer, so it does not slow the next one.
                            Err(_) => true,
                        }
                    }
                    // Signed out: the list is not stale, it is empty.
                    None => cx.update(|cx| set(Vec::new(), false, cx)),
                };
                interval = next_interval(interval, changed);
                until_next = interval;
            }

            until_next = until_next.saturating_sub(POLL);
            cx.background_executor().timer(POLL).await;
        }
    })
    .detach();
}

/// Puts a list in place without asking the service, for a headless snapshot of the sidebar.
pub fn seed(devices: Vec<Device>, sessions_enabled: bool, cx: &mut App) {
    set(devices, sessions_enabled, cx);
}

/// Reads the devices again now, after something that could have changed them.
pub fn refresh(cx: &mut App) {
    let Some((client, token)) = session(cx) else {
        set(Vec::new(), false, cx);
        return;
    };
    cx.spawn(async move |cx| {
        let options = cx.background_spawn(async move { sharing::fetch_options(&client, &token) }).await;
        if let Ok(options) = options {
            cx.update(|cx| {
                let devices = group_with_names(&options.items, &sharing::device_id(), &sharing::device_name(), cx);
                set(devices, options.sessions_enabled, cx);
            });
        }
    })
    .detach();
}

/// Whether the answer differed from the one already held, which is what tells the watcher
/// whether to keep asking as often as it has been.
fn set(devices: Vec<Device>, sessions_enabled: bool, cx: &mut App) -> bool {
    let list = cx.default_global::<DeviceList>();
    let changed = list.devices != devices || list.sessions_enabled != sessions_enabled || !list.loaded;
    list.devices = devices;
    list.sessions_enabled = sessions_enabled;
    list.loaded = true;
    if changed {
        cx.refresh_windows();
    }
    changed
}

/// The wait after a read: back to the shortest one when something moved, otherwise twice the
/// last, up to `SETTLED_POLL`.
fn next_interval(current: Duration, changed: bool) -> Duration {
    if changed { POLL } else { (current * 2).min(SETTLED_POLL) }
}

/// Whether any of this app's windows is the one in front. Asked of the whole app rather than
/// of a window, because the watcher is global and outlives any of them.
fn window_is_active(cx: &mut App) -> bool {
    cx.windows().into_iter().any(|handle| handle.update(cx, |_, window, _| window.is_window_active()).unwrap_or(false))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::sharing::{ShareKind, Visibility};

    #[test]
    fn a_settled_list_is_asked_about_less_and_less() {
        // Every step is one request per running copy of Athas, so the walk up matters: half a
        // minute apart is two and a half thousand a day, ten minutes apart is a hundred and
        // forty.
        let mut interval = POLL;
        let mut waits = vec![interval];
        for _ in 0..8 {
            interval = next_interval(interval, false);
            waits.push(interval);
        }
        assert_eq!(
            waits,
            vec![
                Duration::from_secs(30),
                Duration::from_secs(60),
                Duration::from_secs(120),
                Duration::from_secs(240),
                Duration::from_secs(480),
                SETTLED_POLL,
                SETTLED_POLL,
                SETTLED_POLL,
                SETTLED_POLL,
            ]
        );
    }

    #[test]
    fn a_list_that_moved_is_asked_about_at_once_again() {
        assert_eq!(next_interval(SETTLED_POLL, true), POLL);
        assert_eq!(next_interval(Duration::from_secs(240), true), POLL);
    }

    #[test]
    fn a_failed_read_does_not_count_as_an_unchanged_answer() {
        // The watcher passes `true` for an error, so a service that is down for a minute does
        // not leave the list ten minutes stale once it comes back.
        assert_eq!(next_interval(Duration::from_secs(480), true), POLL);
    }

    fn item(id: &str, device: &str, name: &str, updated_at: i64) -> SharedItem {
        SharedItem {
            id: id.into(),
            title: format!("Session {id}"),
            kind: ShareKind::Agent,
            visibility: Visibility::Private,
            live: true,
            source_id: Some(format!("session-{id}")),
            device_id: Some(device.into()),
            device_name: Some(name.into()),
            revision: 1,
            updated_at,
            emails: Vec::new(),
            workspace_id: None,
        }
    }

    #[test]
    fn a_host_name_says_what_the_machine_runs() {
        assert_eq!(platform_of("Mehmets MacBook Pro"), Platform::Mac);
        assert_eq!(platform_of("iMac"), Platform::Mac);
        assert_eq!(platform_of("DESKTOP-4F21QA"), Platform::Windows);
        assert_eq!(platform_of("Work PC"), Platform::Windows);
        assert_eq!(platform_of("build-ubuntu-01"), Platform::Linux);
        assert_eq!(platform_of("zeta"), Platform::Unknown);
        assert_eq!(Platform::Mac.icon(), IconName::BrandApple);
        assert_eq!(Platform::Unknown.icon(), IconName::Monitor);
    }

    #[test]
    fn sessions_gather_under_the_machine_that_runs_them() {
        let items = vec![
            item("a", "win", "DESKTOP-4F21QA", 300),
            item("b", "mac", "Mehmets MacBook Pro", 500),
            item("c", "win", "DESKTOP-4F21QA", 100),
        ];
        let devices = group(&items, "mac", "Mehmets MacBook Pro");

        // This machine goes last; the rest newest first, and each one's newest session leads.
        assert_eq!(devices.iter().map(|device| device.id.as_str()).collect::<Vec<_>>(), ["win", "mac"]);
        assert_eq!(devices[0].platform, Platform::Windows);
        assert_eq!(devices[0].last_seen, 300);
        assert_eq!(devices[0].sessions.iter().map(|session| session.share_id.as_str()).collect::<Vec<_>>(), ["a", "c"]);
        assert!(!devices[0].here && devices[1].here);
    }

    #[test]
    fn one_machine_is_one_row_however_many_athas_installs_it_has() {
        let mut dev_build = item("d", "install-dev", "Mehmets MacBook Pro", 700);
        dev_build.device_name = Some("mehmets macbook pro".into());
        let items = vec![item("a", "install-release", "Mehmets MacBook Pro", 500), dev_build, item("b", "win", "DESKTOP-4F21QA", 400)];

        // Two installs of the same laptop, found by name although neither id is this one's.
        let devices = group(&items, "install-nothing", "Mehmets MacBook Pro");
        assert_eq!(devices.len(), 2);
        // The newest publisher names the row; both installs are the one machine.
        assert_eq!(devices[1].name, "mehmets macbook pro");
        assert_eq!(devices[1].sessions.len(), 2);
        assert!(devices[1].here && !devices[0].here);
    }

    #[test]
    fn snapshots_from_before_names_are_not_machines() {
        let nameless = |id: &str, device: &str, at: i64| {
            let mut item = item(id, device, "", at);
            item.device_name = None;
            item
        };
        let items = vec![nameless("a", "old-1", 500), nameless("b", "old-2", 300), item("c", "win", "DESKTOP-4F21QA", 100)];

        let devices = group(&items, "here", "Mehmets MacBook Pro");

        assert_eq!(devices.len(), 1, "an install that cannot say which machine it is, is not one");
        assert_eq!(devices[0].name, "DESKTOP-4F21QA");
    }

    #[test]
    fn a_name_the_user_gave_stands_in_for_the_one_a_machine_publishes() {
        let items = vec![item("a", "win", "DESKTOP-4F21QA", 300)];
        let devices = group_named(&items, "here", "This Mac", &|key| (key == "desktop-4f21qa").then(|| "Masaüstü".to_string()));
        assert_eq!(devices[0].name, "Masaüstü");
        assert_eq!(devices[0].key, "desktop-4f21qa", "the machine still publishes what it calls itself");
        assert_eq!(devices[0].platform, Platform::Windows, "a renamed machine keeps the mark of what it runs");
    }

    #[test]
    fn the_machine_in_front_of_you_is_awake() {
        let mut device = this_device(0);
        device.last_seen = 0;
        assert_eq!(presence_of(&device, 10 * 60_000), Presence::Active, "it is drawing the row");
        device.here = false;
        assert_eq!(presence_of(&device, 10 * 60_000), Presence::Away);
    }

    #[test]
    fn a_device_is_active_while_its_sessions_still_sync() {
        let now = 10 * 60_000;
        assert_eq!(presence(now - 30_000, now), Presence::Active);
        assert_eq!(presence(now - 5 * 60_000, now), Presence::Idle);
        assert_eq!(presence(now - 60 * 60_000, now), Presence::Away);
        assert_eq!(presence(0, now), Presence::Away);
    }
}
