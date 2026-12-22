//! The user's own profile: everything the factory records about itself, kept
//! once per user rather than once per checkout.
//!
//! Server-only.
//!
//! ```text
//! ~/.factory/
//!   settings.json               durable settings: the last folder opened, the
//!                               model, effort, isolation and project filter
//!   services.toml               shared resources the user keeps for every project
//!   kingdoms/<key>/
//!     kingdom.json              which root this folder is for
//!     plans/<id>.json           (see `store.rs`)
//!     plans/<id>--<slug>.md     the plan itself, filed when its worktree goes
//!     archive/<id>.patch
//!     approved/<id>.md          retired; still migrated, no longer written
//!   realms/<name>/              proving grounds (see `mock.rs`)
//! ```
//!
//! The profile used to live at `~/.kingdom`. [`migrate_home`] moves it once,
//! leaves a symlink behind for anything still holding the old path, and
//! re-keys the records whose root lived inside it. Every `FACTORY_*` setting
//! still reads its older `KINGDOM_*` name as a fallback -- see [`env`].
//!
//! `services.toml` is at the top rather than in a folder's drawer because a
//! host-level shared resource is offered to every folder the user opens --
//! that is exactly what distinguishes it from one a project declares. See
//! `crate::services::Scope`.
//!
//! **Why out of the opened root.** Which folder was last opened is the one fact
//! that cannot be read from inside a folder not yet opened, so it has nowhere
//! else to live. And a plan record is not the project's business: writing it
//! into the user's dev folder makes his repositories carry our bookkeeping.
//!
//! **What stays behind.** A plan's worktree, at `<project>/.kingdom/<uuid>`,
//! and the draft inside it. Those are a checkout of *that* repository, derived
//! and disposable; the paths are named in the system prompt and resolved by
//! each plan's `Sandbox`.
//!
//! Every write is failure-tolerant, in the style `store.rs` set. A profile that
//! cannot be written costs persistence, never the open.

use serde::{Deserialize, Serialize};
use std::path::{Path, PathBuf};

/// Overrides the profile location. Set in a rehearsal session, and by tests.
pub const HOME_VAR: &str = "FACTORY_HOME";

/// What every setting was called before the factory, still read as a fallback.
pub const LEGACY_PREFIX: &str = "KINGDOM_";

/// Reads a setting from the environment: `FACTORY_<name>`, else the older
/// `KINGDOM_<name>`.
///
/// One function, so no setting can be renamed in one place and still read by
/// its old name in another.
pub fn env(name: &str) -> Option<String> {
    pick_env(name, |key| std::env::var(key).ok())
}

/// [`env`] over any source, so the precedence is testable without touching the
/// process environment.
fn pick_env(name: &str, read: impl Fn(&str) -> Option<String>) -> Option<String> {
    read(&format!("FACTORY_{name}")).or_else(|| read(&format!("{LEGACY_PREFIX}{name}")))
}

/// The profile root: `$FACTORY_HOME` (or `$KINGDOM_HOME`), else `~/.factory`.
pub fn home() -> PathBuf {
    #[cfg(test)]
    if let Some(p) = test_home() {
        return p;
    }

    if let Some(p) = env("HOME") {
        if !p.trim().is_empty() {
            return PathBuf::from(p.trim());
        }
    }

    default_home(&user_home())
}

/// The user's own home directory.
pub fn user_home() -> PathBuf {
    PathBuf::from(std::env::var("HOME").unwrap_or_default())
}

/// Where the profile lives when nothing overrides it.
pub fn default_home(user: &Path) -> PathBuf {
    user.join(".factory")
}

/// Whether the profile location was set explicitly, in which case there is
/// nothing to migrate: the user chose where it lives.
pub fn home_is_overridden() -> bool {
    env("HOME").is_some_and(|p| !p.trim().is_empty())
}

/// Moves a profile from `~/.kingdom` to `~/.factory`, once.
///
/// **Moves, and leaves a symlink.** A copy would double a profile that holds
/// whole proving-ground repositories, and those repositories' worktrees record
/// absolute paths into the old location. The symlink keeps every such path
/// resolving, so an older build run by accident still finds its state too.
///
/// **Re-keys what lived inside.** A drawer's key is a hash of its root's
/// resolved path, and a proving ground's root was under `~/.kingdom/realms`.
/// Through the symlink that root now resolves under `~/.factory`, which would
/// hash to a new, empty drawer and strand its plans. So every drawer whose root
/// was inside the old profile is renamed to its new key, and every recorded
/// path inside the old profile is rewritten to the new one.
///
/// Guarded on `~/.factory` being absent, so it runs at most once and can never
/// overwrite anything written since. `user` is a parameter rather than read
/// from the environment so a test can hand it a temporary home.
///
/// Returns a line to print when something was moved.
pub fn migrate_home(user: &Path) -> Option<String> {
    let old = user.join(".kingdom");
    let new = default_home(user);
    if new.exists() || old.is_symlink() || !old.is_dir() {
        return None;
    }

    let old_resolved = resolved(&old);
    if let Err(e) = std::fs::rename(&old, &new) {
        leptos::logging::warn!("could not move {} to {}: {e}", old.display(), new.display());
        return None;
    }
    #[cfg(unix)]
    if let Err(e) = std::os::unix::fs::symlink(".factory", &old) {
        leptos::logging::warn!("could not leave a link at {}: {e}", old.display());
    }

    let new_resolved = resolved(&new);
    let rekeyed = rewrite_paths(&new, &old_resolved, &new_resolved);

    Some(format!(
        "Moved your profile from {} to {}{}. The old path still works.",
        old.display(),
        new.display(),
        if rekeyed > 0 {
            format!(" and re-keyed {rekeyed} folder(s) that lived inside it")
        } else {
            String::new()
        }
    ))
}

/// Rewrites every recorded path under `from` to the same path under `to`, and
/// renames each drawer whose root moved. Returns how many drawers moved.
fn rewrite_paths(profile: &Path, from: &Path, to: &Path) -> usize {
    // Paths are rewritten as they appear in JSON, so a value is replaced only
    // where it is a whole path prefix and never inside an unrelated string.
    let quoted = |p: &Path| {
        let s = serde_json::to_string(&p.to_string_lossy()).unwrap_or_default();
        s.trim_end_matches('"').to_string()
    };
    let (from_q, to_q) = (quoted(from), quoted(to));
    let rewrite = |file: &Path| {
        if let Ok(text) = std::fs::read_to_string(file) {
            let exact = format!("{from_q}\"");
            let nested = format!("{from_q}/");
            if text.contains(&exact) || text.contains(&nested) {
                let out = text
                    .replace(&exact, &format!("{to_q}\""))
                    .replace(&nested, &format!("{to_q}/"));
                let _ = std::fs::write(file, out);
            }
        }
    };

    rewrite(&profile.join("settings.json"));

    let drawers = profile.join("kingdoms");
    let Ok(entries) = std::fs::read_dir(&drawers) else {
        return 0;
    };
    let mut moved = 0;
    for entry in entries.flatten() {
        let dir = entry.path();
        if !dir.is_dir() {
            continue;
        }
        for file in walk_json(&dir) {
            rewrite(&file);
        }
        let Some(root) = std::fs::read_to_string(dir.join("kingdom.json"))
            .ok()
            .and_then(|raw| serde_json::from_str::<serde_json::Value>(&raw).ok())
            .and_then(|v| v.get("root")?.as_str().map(PathBuf::from))
        else {
            continue;
        };
        if !root.starts_with(to) {
            continue;
        }
        let target = drawers.join(key_for(&root));
        if target != dir && !target.exists() && std::fs::rename(&dir, &target).is_ok() {
            moved += 1;
        }
    }
    moved
}

/// Every `.json` file under `dir`.
fn walk_json(dir: &Path) -> Vec<PathBuf> {
    let mut out = Vec::new();
    let Ok(entries) = std::fs::read_dir(dir) else {
        return out;
    };
    for entry in entries.flatten() {
        let path = entry.path();
        if path.is_dir() {
            out.extend(walk_json(&path));
        } else if path.extension().is_some_and(|e| e == "json") {
            out.push(path);
        }
    }
    out
}

/// Where this kingdom's records are kept.
///
/// The folder is named for a person reading `ls`, but identified by the path:
/// the readable part is the directory's own name, and the suffix is a hash of
/// the fully-resolved root, so two folders both called `dev` do not share a
/// drawer. The key is derived and never authoritative -- `kingdom.json` inside
/// holds the real root, which is what tells you whose records these are when
/// the name alone is ambiguous.
pub fn kingdom_dir(root: &Path) -> PathBuf {
    let dir = home().join("kingdoms").join(key_for(root));

    // Written on first use only. A failure here costs the label, not the
    // records, so it is deliberately not reported.
    let marker = dir.join("kingdom.json");
    if !marker.exists() {
        let body = serde_json::json!({ "root": resolved(root).to_string_lossy() });
        if std::fs::create_dir_all(&dir).is_ok() {
            let _ = std::fs::write(&marker, format!("{body:#}\n"));
        }
    }

    dir
}

/// A readable, collision-resistant folder name for a kingdom root.
fn key_for(root: &Path) -> String {
    let resolved = resolved(root);

    let name = resolved
        .file_name()
        .and_then(|n| n.to_str())
        .unwrap_or("kingdom");
    let name = kingdom_core::naming::slugify(name);
    let name = if name.is_empty() {
        "kingdom".to_string()
    } else {
        name
    };

    format!("{name}-{:08x}", hash(&resolved.to_string_lossy()))
}

/// The root as the filesystem sees it, so `~/dev` and `~/dev/` and a path
/// through a symlink all land in one drawer. A root that cannot be resolved --
/// it may not exist yet -- is used as given rather than refused.
fn resolved(root: &Path) -> PathBuf {
    root.canonicalize().unwrap_or_else(|_| root.to_path_buf())
}

/// FNV-1a. Not cryptographic and does not need to be: it separates a handful of
/// folder names on one machine, and a dependency for that would be silly.
fn hash(text: &str) -> u32 {
    let mut h: u32 = 0x811c_9dc5;
    for b in text.as_bytes() {
        h ^= u32::from(*b);
        h = h.wrapping_mul(0x0100_0193);
    }
    h
}

/// Durable settings: what the King chose, remembered between runs.
///
/// One document rather than a file per setting, so the next thing worth keeping
/// is a field here instead of another path to invent. Unknown fields are
/// tolerated by serde's default, and every field is optional, so an older build
/// reading a newer file loses the setting rather than the file.
#[derive(Debug, Default, Clone, Serialize, Deserialize)]
pub struct Settings {
    /// The kingdom root last opened, reopened at boot.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub last_kingdom: Option<String>,
    /// The model the King last chose, by catalogue id.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub model: Option<String>,
    /// The effort he last chose, by its wire name. Absent means the model's
    /// own default, which is a different request from the `none` level.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub effort: Option<String>,
    /// The isolation he last chose for a new plan.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub isolation: Option<kingdom_core::Isolation>,
    /// The model browser tests are handed to, by catalogue id. Absent means
    /// "the cheapest that will do" -- see `llm::catalogue::browser_tester_id`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub browser_model: Option<String>,
    /// The project filter last chosen, by project id. Absent or empty means
    /// every project.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub project: Option<String>,
    /// The project last chosen in the new work order composer, by project id.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub order_project: Option<String>,
    /// The intake switch is off: sources are not polled and nothing triaged
    /// is dispatched until it is switched back on.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub intake_paused: bool,
    /// The most agent runs in flight at once. Absent means the default.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub agent_slots: Option<usize>,
    /// The most agent-free effects in flight at once. Absent means the default.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub general_slots: Option<usize>,
    /// Per project, by name: text added to that project's agents' system
    /// prompt. A project with no entry gets none.
    #[serde(default, skip_serializing_if = "std::collections::BTreeMap::is_empty")]
    pub prompt_notes: std::collections::BTreeMap<String, String>,
    /// Per agent stage kind, by its key: the model a station the line names
    /// none for runs on. A kind with no entry inherits the saved model.
    #[serde(default, skip_serializing_if = "std::collections::BTreeMap::is_empty")]
    pub stage_models: std::collections::BTreeMap<String, String>,
    /// Per agent stage kind, by its key: the reasoning level, by wire name, a
    /// station the line names none for asks of its model. A kind with no
    /// entry inherits the saved effort.
    #[serde(default, skip_serializing_if = "std::collections::BTreeMap::is_empty")]
    pub stage_efforts: std::collections::BTreeMap<String, String>,
}

fn settings_path() -> PathBuf {
    home().join("settings.json")
}

/// Reads the settings. A missing or unreadable file reads as the defaults.
pub fn settings() -> Settings {
    std::fs::read_to_string(settings_path())
        .ok()
        .and_then(|raw| serde_json::from_str(&raw).ok())
        .unwrap_or_default()
}

/// Writes the settings, atomically.
pub fn save_settings(settings: &Settings) -> std::io::Result<()> {
    let dir = home();
    std::fs::create_dir_all(&dir)?;

    let body = serde_json::to_vec_pretty(settings)
        .map_err(|e| std::io::Error::new(std::io::ErrorKind::InvalidData, e))?;

    let tmp = dir.join(".settings.json.tmp");
    std::fs::write(&tmp, &body)?;
    std::fs::rename(&tmp, settings_path())
}

/// Records the kingdom to reopen next time.
///
/// Called only after a root has actually opened, so a typo is never remembered.
pub fn remember_kingdom(root: &Path) {
    let mut s = settings();
    s.last_kingdom = Some(resolved(root).to_string_lossy().to_string());
    if let Err(e) = save_settings(&s) {
        leptos::logging::warn!("could not remember the kingdom folder: {e}");
    }
}

/// The kingdom to reopen, if one was recorded and the value is not blank.
pub fn last_kingdom() -> Option<PathBuf> {
    settings()
        .last_kingdom
        .map(|p| p.trim().to_string())
        .filter(|p| !p.is_empty())
        .map(PathBuf::from)
}

/// The King's standing choices for a new plan, as last recorded.
pub fn preferences() -> crate::api::Preferences {
    let s = settings();
    crate::api::Preferences {
        model: s.model.filter(|m| !m.trim().is_empty()),
        effort: s.effort.filter(|e| !e.trim().is_empty()),
        isolation: s.isolation,
        project: s.project,
    }
}

/// Records the King's standing choices, leaving every other setting alone.
pub fn remember_preferences(p: &crate::api::Preferences) -> std::io::Result<()> {
    let mut s = settings();
    // Filter-only saves must not overwrite a model saved on Lines. A
    // model reset from Lines has no project and still clears the choice.
    if p.project.is_none() || !p.is_empty() {
        s.model = p.model.clone();
        s.effort = p.effort.clone();
        s.isolation = p.isolation;
    }
    // `None` is "not said", so a caller that knows nothing of the filter does
    // not clear it; an empty string is "every project".
    if let Some(project) = &p.project {
        s.project =
            (!project.is_empty() && project != crate::app::ALL_PROJECTS).then(|| project.clone());
    }
    save_settings(&s)
}

/// The project last chosen for a new work order, if one was recorded.
pub fn last_order_project() -> Option<String> {
    settings().order_project.filter(|p| !p.trim().is_empty())
}

/// Records the project for the next new work order, leaving every other
/// setting alone.
pub fn remember_order_project(project: &str) -> std::io::Result<()> {
    let mut s = settings();
    s.order_project = (!project.trim().is_empty()).then(|| project.to_string());
    save_settings(&s)
}

/// The model chosen for browser tests: `FACTORY_BROWSER_MODEL` first, then the
/// saved setting. `None` leaves the choice to the catalogue.
pub fn browser_model() -> Option<String> {
    env("BROWSER_MODEL")
        .or_else(|| settings().browser_model)
        .map(|m| m.trim().to_string())
        .filter(|m| !m.is_empty())
}

/// Records the model for browser tests; `None` returns it to automatic.
pub fn remember_browser_model(model: Option<String>) -> std::io::Result<()> {
    let mut s = settings();
    s.browser_model = model.filter(|m| !m.trim().is_empty());
    save_settings(&s)
}

impl Settings {
    pub fn stage_model(&self, kind: kingdom_core::StageKind) -> Option<&str> {
        self.stage_models
            .get(kind.key())
            .map(|m| m.trim())
            .filter(|m| !m.is_empty())
    }

    pub fn stage_effort(&self, kind: kingdom_core::StageKind) -> Option<kingdom_core::ModelEffort> {
        self.stage_efforts
            .get(kind.key())
            .and_then(|e| kingdom_core::ModelEffort::from_wire(e))
    }
}

/// Records a station override; `None` restores inheritance.
pub fn remember_stage_model(
    kind: kingdom_core::StageKind,
    model: Option<String>,
) -> std::io::Result<()> {
    let mut s = settings();
    match model
        .map(|m| m.trim().to_string())
        .filter(|m| !m.is_empty())
    {
        Some(m) => s.stage_models.insert(kind.key().to_string(), m),
        None => s.stage_models.remove(kind.key()),
    };
    save_settings(&s)
}

/// Records a reasoning override; `None` restores inheritance.
pub fn remember_stage_effort(
    kind: kingdom_core::StageKind,
    effort: Option<kingdom_core::ModelEffort>,
) -> std::io::Result<()> {
    let mut s = settings();
    match effort {
        Some(e) => s
            .stage_efforts
            .insert(kind.key().to_string(), e.wire_name().to_string()),
        None => s.stage_efforts.remove(kind.key()),
    };
    save_settings(&s)
}

/// Forgets the last kingdom, so the next start asks again.
pub fn forget_kingdom() {
    let mut s = settings();
    s.last_kingdom = None;
    if let Err(e) = save_settings(&s) {
        leptos::logging::warn!("could not forget the kingdom folder: {e}");
    }
}

/// Folders brought forward from a kingdom's own root.
///
/// `approved` is kept although nothing writes it any more: the plan document is
/// now filed into `plans/` (see [`crate::store::file_plan`]). An older kingdom
/// may still have entries there and they are the King's record of what he
/// agreed to, so they are migrated rather than stranded.
const MIGRATED: [&str; 3] = ["plans", "archive", "approved"];

/// Brings an older kingdom's records into the profile, once.
///
/// **Copies, and does not delete.** A plan record is the one thing disk cannot
/// tell us again, so a bug here must be survivable: the originals stay exactly
/// where they were, which also means an older build run by accident still finds
/// its state. The cost is a stale copy nobody reads, which is the cheap side of
/// that trade.
///
/// Guarded on the destination being absent, so it runs at most once per kingdom
/// and can never overwrite records written since.
///
/// Returns a line to print when something was actually moved.
pub fn migrate(root: &Path) -> Option<String> {
    let old = root.join(".kingdom");
    let new = kingdom_dir(root);

    let mut copied = Vec::new();
    for folder in MIGRATED {
        let from = old.join(folder);
        let to = new.join(folder);
        if !from.is_dir() || to.exists() {
            continue;
        }
        match copy_dir(&from, &to) {
            Ok(n) if n > 0 => copied.push(format!("{n} {folder}")),
            Ok(_) => {}
            Err(e) => leptos::logging::warn!("could not migrate {}: {e}", from.display()),
        }
    }

    if copied.is_empty() {
        return None;
    }

    Some(format!(
        "Copied {} from {} into {}. The originals were left in place.",
        copied.join(", "),
        old.display(),
        new.display()
    ))
}

/// Copies a flat directory of files, returning how many were copied.
///
/// Flat on purpose: all three migrated folders hold files and nothing else, and
/// a general recursive copy would be more machinery than this one-time path
/// deserves.
fn copy_dir(from: &Path, to: &Path) -> std::io::Result<usize> {
    std::fs::create_dir_all(to)?;

    let mut n = 0;
    for entry in std::fs::read_dir(from)? {
        let entry = entry?;
        if entry.file_type()?.is_file() {
            std::fs::copy(entry.path(), to.join(entry.file_name()))?;
            n += 1;
        }
    }
    Ok(n)
}

/// Pointing the profile somewhere disposable, for tests.
///
/// [`home`] is read from process-global state, so tests that move it must not
/// run beside each other. This hands out a lock as well as the location, which
/// is what makes that a rule rather than a hope -- the same reason
/// `api::within_sandbox` was split out of its environment-reading caller.
#[cfg(test)]
pub(crate) mod testing {
    use std::path::{Path, PathBuf};
    use std::sync::{Mutex, MutexGuard, OnceLock};

    static OVERRIDE: Mutex<Option<PathBuf>> = Mutex::new(None);

    fn gate() -> &'static Mutex<()> {
        static GATE: OnceLock<Mutex<()>> = OnceLock::new();
        GATE.get_or_init(|| Mutex::new(()))
    }

    pub(super) fn current() -> Option<PathBuf> {
        OVERRIDE.lock().ok().and_then(|g| g.clone())
    }

    /// Holds the profile at `dir` until it is dropped.
    pub(crate) struct Profile {
        // Held for its lifetime; poisoning is irrelevant here, so a poisoned
        // gate is taken anyway rather than failing an unrelated test.
        _gate: MutexGuard<'static, ()>,
    }

    impl Profile {
        pub(crate) fn at(dir: &Path) -> Self {
            let gate = gate().lock().unwrap_or_else(|e| e.into_inner());
            *OVERRIDE.lock().unwrap_or_else(|e| e.into_inner()) = Some(dir.to_path_buf());
            Self { _gate: gate }
        }
    }

    impl Drop for Profile {
        fn drop(&mut self) {
            *OVERRIDE.lock().unwrap_or_else(|e| e.into_inner()) = None;
        }
    }
}

/// A test that never pointed the profile anywhere still must not write into
/// the user's real one, so it gets a scratch profile of the test process's own.
#[cfg(test)]
fn test_home() -> Option<PathBuf> {
    Some(testing::current().unwrap_or_else(|| {
        std::env::temp_dir().join(format!("factory-test-profile-{}", std::process::id()))
    }))
}

#[cfg(test)]
mod tests {
    use super::testing::Profile;
    use super::*;

    /// One folder always lands in one drawer, however it is spelled.
    #[test]
    fn a_kingdom_keys_to_the_same_folder_every_time() {
        let dir = tempfile::tempdir().unwrap();
        let _p = Profile::at(dir.path());

        let root = dir.path().join("dev");
        std::fs::create_dir_all(&root).unwrap();

        let a = kingdom_dir(&root);
        let b = kingdom_dir(&root.join("."));
        assert_eq!(a, b, "the same folder, spelled two ways");
        assert!(
            a.join("kingdom.json").is_file(),
            "the drawer says whose it is"
        );
    }

    /// Two projects called `dev` are two kingdoms, not one.
    ///
    /// The readable half of the key is the folder's name, so without the hash
    /// these would share a drawer and silently merge their plans.
    #[test]
    fn two_folders_of_the_same_name_do_not_share_a_drawer() {
        let dir = tempfile::tempdir().unwrap();
        let _p = Profile::at(dir.path());

        let one = dir.path().join("a/dev");
        let two = dir.path().join("b/dev");
        std::fs::create_dir_all(&one).unwrap();
        std::fs::create_dir_all(&two).unwrap();

        assert_ne!(kingdom_dir(&one), kingdom_dir(&two));
    }

    #[test]
    fn the_last_kingdom_survives_a_write_and_a_read() {
        let dir = tempfile::tempdir().unwrap();
        let _p = Profile::at(dir.path());

        assert_eq!(last_kingdom(), None, "nothing recorded yet");

        let root = dir.path().join("dev");
        std::fs::create_dir_all(&root).unwrap();
        remember_kingdom(&root);
        assert_eq!(last_kingdom(), Some(root.canonicalize().unwrap()));

        forget_kingdom();
        assert_eq!(last_kingdom(), None, "and can be taken back");
    }

    /// A blank value must read as "none recorded", not as the empty path --
    /// which would otherwise be opened, fail, and look like a broken profile.
    #[test]
    fn a_blank_setting_is_no_setting() {
        let dir = tempfile::tempdir().unwrap();
        let _p = Profile::at(dir.path());

        std::fs::create_dir_all(dir.path()).unwrap();
        std::fs::write(
            dir.path().join("settings.json"),
            r#"{"last_kingdom":"   "}"#,
        )
        .unwrap();

        assert_eq!(last_kingdom(), None);
    }

    #[test]
    fn slot_caps_round_trip_and_an_older_file_has_none() {
        let old: Settings = serde_json::from_str(r#"{"last_kingdom":"/x"}"#).unwrap();
        assert_eq!((old.agent_slots, old.general_slots), (None, None));
        let s = Settings {
            agent_slots: Some(3),
            general_slots: Some(12),
            ..Settings::default()
        };
        let back: Settings = serde_json::from_str(&serde_json::to_string(&s).unwrap()).unwrap();
        assert_eq!((back.agent_slots, back.general_slots), (Some(3), Some(12)));
    }

    #[test]
    fn preferences_survive_a_write_and_keep_the_last_kingdom() {
        let dir = tempfile::tempdir().unwrap();
        let _p = Profile::at(dir.path());

        assert_eq!(preferences(), crate::api::Preferences::default());

        let root = dir.path().join("dev");
        std::fs::create_dir_all(&root).unwrap();
        remember_kingdom(&root);

        let chosen = crate::api::Preferences {
            model: Some("copilot/claude-opus-5".into()),
            effort: Some("high".into()),
            isolation: Some(kingdom_core::Isolation::Isolated),
            project: Some("agora".into()),
        };
        remember_preferences(&chosen).unwrap();

        assert_eq!(preferences(), chosen);
        assert_eq!(last_kingdom(), Some(root.canonicalize().unwrap()));
    }

    #[test]
    fn several_projects_are_kept_and_every_project_clears_them() {
        let dir = tempfile::tempdir().unwrap();
        let _p = Profile::at(dir.path());
        remember_preferences(&crate::api::Preferences {
            model: Some("astra".into()),
            effort: Some("high".into()),
            ..Default::default()
        })
        .unwrap();
        let mut p = crate::api::Preferences {
            project: Some("agora,forum".into()),
            ..Default::default()
        };
        remember_preferences(&p).unwrap();
        assert_eq!(preferences().project.as_deref(), Some("agora,forum"));

        p.project = Some(crate::app::ALL_PROJECTS.into());
        remember_preferences(&p).unwrap();
        assert_eq!(preferences().project, None);
        assert_eq!(preferences().model.as_deref(), Some("astra"));
        assert_eq!(preferences().effort.as_deref(), Some("high"));
    }

    #[test]
    fn the_order_project_survives_and_leaves_other_settings_alone() {
        let dir = tempfile::tempdir().unwrap();
        let _p = Profile::at(dir.path());

        assert_eq!(last_order_project(), None);
        let chosen = crate::api::Preferences {
            model: Some("m".into()),
            effort: None,
            isolation: Some(kingdom_core::Isolation::Isolated),
            project: Some("agora".into()),
        };
        remember_preferences(&chosen).unwrap();
        remember_order_project("forum").unwrap();

        assert_eq!(last_order_project(), Some("forum".into()));
        assert_eq!(preferences(), chosen);

        // Saving preferences afterwards does not wipe it.
        remember_preferences(&chosen).unwrap();
        assert_eq!(last_order_project(), Some("forum".into()));
    }

    /// A file written before preferences existed still reads, with none set.
    #[test]
    fn an_older_settings_file_has_no_preferences() {
        let dir = tempfile::tempdir().unwrap();
        let _p = Profile::at(dir.path());

        std::fs::create_dir_all(dir.path()).unwrap();
        std::fs::write(
            dir.path().join("settings.json"),
            r#"{"last_kingdom":"/tmp/dev"}"#,
        )
        .unwrap();

        assert_eq!(preferences(), crate::api::Preferences::default());
        assert_eq!(last_kingdom(), Some(PathBuf::from("/tmp/dev")));
    }

    /// Unparseable settings must not take the profile down with them.
    #[test]
    fn a_corrupt_settings_file_reads_as_defaults() {
        let dir = tempfile::tempdir().unwrap();
        let _p = Profile::at(dir.path());

        std::fs::create_dir_all(dir.path()).unwrap();
        std::fs::write(dir.path().join("settings.json"), "{ not json").unwrap();

        assert_eq!(last_kingdom(), None);
    }

    #[test]
    fn an_older_kingdoms_records_are_copied_across_once() {
        let dir = tempfile::tempdir().unwrap();
        let _p = Profile::at(&dir.path().join("profile"));

        let root = dir.path().join("dev");
        let old = root.join(".kingdom");
        std::fs::create_dir_all(old.join("plans")).unwrap();
        std::fs::create_dir_all(old.join("approved")).unwrap();
        std::fs::write(old.join("plans/plan-1.json"), "{}").unwrap();
        std::fs::write(old.join("approved/plan-1.md"), "# agreed").unwrap();

        let line = migrate(&root).expect("something was migrated");
        assert!(line.contains("plans"), "{line}");

        let new = kingdom_dir(&root);
        assert_eq!(
            std::fs::read_to_string(new.join("plans/plan-1.json")).unwrap(),
            "{}"
        );
        assert!(new.join("approved/plan-1.md").is_file());

        // The originals are left alone: a bug here must not cost a plan.
        assert!(old.join("plans/plan-1.json").is_file());

        // And it happens once. A record written since must survive a second
        // open, so the guard is on the destination existing at all.
        std::fs::write(new.join("plans/plan-1.json"), "newer").unwrap();
        assert_eq!(migrate(&root), None, "nothing left to migrate");
        assert_eq!(
            std::fs::read_to_string(new.join("plans/plan-1.json")).unwrap(),
            "newer"
        );
    }

    /// A kingdom that never used the old layout has nothing to say about it.
    #[test]
    fn a_fresh_kingdom_migrates_nothing() {
        let dir = tempfile::tempdir().unwrap();
        let _p = Profile::at(&dir.path().join("profile"));

        let root = dir.path().join("dev");
        std::fs::create_dir_all(&root).unwrap();

        assert_eq!(migrate(&root), None);
    }

    /// The new name wins, and the old one still works on its own.
    #[test]
    fn a_setting_reads_its_factory_name_before_its_kingdom_name() {
        let both = |key: &str| match key {
            "FACTORY_MODEL" => Some("copilot/x".to_string()),
            "KINGDOM_MODEL" => Some("mock".to_string()),
            _ => None,
        };
        assert_eq!(pick_env("MODEL", both).as_deref(), Some("copilot/x"));

        let legacy = |key: &str| (key == "KINGDOM_MODEL").then(|| "mock".to_string());
        assert_eq!(pick_env("MODEL", legacy).as_deref(), Some("mock"));
        assert_eq!(pick_env("MODEL", |_| None), None);
    }

    /// An existing `~/.kingdom` loads unchanged after the move: its settings,
    /// and a proving ground's records under the key its new root hashes to.
    #[test]
    fn an_old_profile_moves_to_the_factory_and_keeps_its_records() {
        let user = tempfile::tempdir().unwrap();
        let user = user.path().canonicalize().unwrap();
        let old = user.join(".kingdom");

        // A proving ground inside the old profile, and an ordinary folder
        // outside it, each with a drawer and one plan.
        let realm = old.join("realms/mirror");
        let outside = user.join("dev");
        std::fs::create_dir_all(&realm).unwrap();
        std::fs::create_dir_all(&outside).unwrap();
        for root in [&realm, &outside] {
            let drawer = old.join("kingdoms").join(key_for(root));
            std::fs::create_dir_all(drawer.join("plans")).unwrap();
            let root_json = serde_json::to_string(&root.to_string_lossy()).unwrap();
            std::fs::write(
                drawer.join("kingdom.json"),
                format!("{{\"root\": {root_json}}}"),
            )
            .unwrap();
            std::fs::write(
                drawer.join("plans/p.json"),
                format!(
                    "{{\"workspace\": {}}}",
                    serde_json::to_string(&root.join("a/.kingdom/p").to_string_lossy()).unwrap()
                ),
            )
            .unwrap();
        }
        let settings =
            serde_json::json!({ "last_kingdom": realm.to_string_lossy(), "model": "mock" });
        std::fs::write(old.join("settings.json"), settings.to_string()).unwrap();

        let line = migrate_home(&user).expect("there was something to move");
        assert!(line.contains("re-keyed 1"), "{line}");

        let new = user.join(".factory");
        let new_realm = new.join("realms/mirror");
        assert!(old.is_symlink(), "the old path is left as a link");
        assert_eq!(resolved(&old.join("realms/mirror")), new_realm);

        let saved: serde_json::Value =
            serde_json::from_str(&std::fs::read_to_string(new.join("settings.json")).unwrap())
                .unwrap();
        assert_eq!(saved["last_kingdom"], new_realm.to_string_lossy().as_ref());
        assert_eq!(saved["model"], "mock", "other settings are untouched");

        let realm_drawer = new.join("kingdoms").join(key_for(&new_realm));
        let plan = std::fs::read_to_string(realm_drawer.join("plans/p.json")).unwrap();
        assert!(plan.contains(&*new_realm.to_string_lossy()), "{plan}");

        let outside_drawer = new.join("kingdoms").join(key_for(&outside));
        let plan = std::fs::read_to_string(outside_drawer.join("plans/p.json")).unwrap();
        assert!(
            plan.contains(&*outside.to_string_lossy()),
            "a folder outside is left alone: {plan}"
        );

        assert_eq!(migrate_home(&user), None, "it runs once");
    }
}
