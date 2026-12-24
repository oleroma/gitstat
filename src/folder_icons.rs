//! Status icons on the repo folders in Explorer, through desktop.ini. A
//! ledger in `data_dir` remembers what we changed so it can be undone.
//!
//! In the `repo-svg` mode a repo with a `.gitstat/icon.svg` gets that
//! picture in its status colour instead (see repo_icon.rs), one .ico per
//! repo, colour and picture.
//!
//! [`plan`] decides what to do and is pure; the Windows [`Worker`] carries
//! it out off the UI thread.

use crate::config::FolderIconMode;
use crate::git::RepoStatus;
use crate::icon::{FolderState, ICON_VERSION};
use crate::repo_icon;
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, HashSet};
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

pub const LEDGER_FILE: &str = "folder-icons.json";
const SECTION: &str = ".ShellClassInfo";
const TIP_PREFIX: &str = "gitstat:";

pub const SKIP_INELIGIBLE: &str = "not on a local fixed drive, or inside OneDrive";
pub const SKIP_TRACKED: &str = "desktop.ini is tracked by git";
pub const SKIP_UNKNOWN: &str = "couldn't ask git whether it tracks desktop.ini";
pub const SKIP_FOREIGN: &str = "folder already has its own desktop.ini";

#[derive(Serialize, Deserialize, Default, Debug, PartialEq)]
pub struct Ledger {
    /// Keyed by [`key`]: the lowercased folder path.
    pub entries: BTreeMap<String, Entry>,
    /// Repo icons that folders we let go of still show, see [`Kept`].
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub kept: Vec<Kept>,
}

/// A repo icon whose folder left the ledger with its desktop.ini as it was
/// (git tracks the file now), so the file still points at the icon. It is
/// kept until it doesn't, rather than deleted from under it.
#[derive(Serialize, Deserialize, Clone, Debug, PartialEq)]
pub struct Kept {
    pub path: PathBuf,
    pub repo_icon: String,
}

/// A folder whose icon we applied, and what to restore when reverting.
#[derive(Serialize, Deserialize, Clone, Debug, PartialEq)]
pub struct Entry {
    pub path: PathBuf,
    pub state: FolderState,
    pub tip: String,
    /// desktop.ini didn't exist before, so reverting may delete it.
    pub created_ini: bool,
    /// The folder already had ReadOnly or System, so reverting leaves it.
    pub had_readonly: bool,
    /// The [`ICON_VERSION`] desktop.ini points at. Ledgers from before the
    /// field read 0, so their folders move to the new artwork once.
    #[serde(default)]
    pub icon_version: u32,
    /// The mode it was applied in; older ledgers knew only `Status`.
    #[serde(default)]
    pub mode: FolderIconMode,
    /// In `RepoSvg` mode, the repo's icon.svg as `repo_icon::fingerprint`
    /// saw it. With `state` and `mode`, what decides whether to re-apply.
    /// `None` after a failure worth another try, so the next sync has one.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub svg: Option<String>,
    /// The icon.svg couldn't be used, so the status folder shows: why. Only
    /// the file's own faults, which last until it changes.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub svg_error: Option<String>,
    /// The repo icon's file name in the icons dir, for cleaning up the
    /// ones no folder points at any more.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub repo_icon: Option<String>,
}

impl Ledger {
    /// A missing ledger is empty. So is a corrupt one, which is moved aside
    /// to `*.bad` so nothing overwrites it before someone can look. One that
    /// exists but can't be read (locked, no access) is an error: starting
    /// empty would overwrite it on the next save and lose every entry.
    pub fn load(file: &Path) -> Result<Self, String> {
        let bytes = match std::fs::read(file) {
            Ok(bytes) => bytes,
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(Self::default()),
            Err(e) => return Err(format!("can't read {}: {e}", file.display())),
        };
        let parsed = std::str::from_utf8(&bytes)
            .ok()
            .and_then(|text| serde_json::from_str(text).ok());
        match parsed {
            Some(ledger) => Ok(ledger),
            None => {
                // An older `.bad` is replaced: the newest corrupt one is kept.
                let bad = file.with_extension("json.bad");
                std::fs::rename(file, &bad)
                    .or_else(|_| {
                        let _ = std::fs::remove_file(&bad);
                        std::fs::rename(file, &bad)
                    })
                    // Still in place: starting empty would overwrite it.
                    .map_err(|e| format!("can't move aside {}: {e}", file.display()))?;
                Ok(Self::default())
            }
        }
    }

    /// Writes a temp file and renames it over the ledger, so a crash never
    /// leaves half a ledger.
    pub fn save(&self, file: &Path) -> Result<(), String> {
        let fail = |e: std::io::Error| format!("{}: {e}", file.display());
        if let Some(dir) = file.parent() {
            std::fs::create_dir_all(dir).map_err(fail)?;
        }
        let text = serde_json::to_string_pretty(self).map_err(|e| e.to_string())?;
        let tmp = file.with_extension("json.tmp");
        std::fs::write(&tmp, text).map_err(fail)?;
        std::fs::rename(&tmp, file).map_err(fail)
    }

    pub fn get(&self, path: &Path) -> Option<&Entry> {
        self.entries.get(&key(path))
    }

    /// Drops `path`'s entry and leaves the folder as it is, keeping the
    /// repo icon its desktop.ini points at.
    fn forget(&mut self, path: &Path) {
        if let Some(entry) = self.entries.remove(&key(path))
            && let Some(repo_icon) = entry.repo_icon
        {
            let kept = Kept {
                path: entry.path,
                repo_icon,
            };
            if !self.kept.contains(&kept) {
                self.kept.push(kept);
            }
        }
    }

    /// Lets go of the kept repo icons that `points_at(folder, icon)` says
    /// their folder no longer shows. Whether there were any.
    fn prune_kept(&mut self, points_at: impl Fn(&Path, &str) -> bool) -> bool {
        let before = self.kept.len();
        self.kept.retain(|k| points_at(&k.path, &k.repo_icon));
        self.kept.len() != before
    }
}

/// Ledger key: Windows paths compare case-insensitively.
pub fn key(path: &Path) -> String {
    let text = path.to_string_lossy();
    #[cfg(windows)]
    let text = text.replace('/', "\\");
    text.to_lowercase()
}

/// The filesystem questions `plan` asks, faked in tests.
pub trait Probe {
    /// A local fixed drive, not UNC, not under OneDrive.
    fn eligible(&self, p: &Path) -> bool;
    /// Whether git tracks the folder's desktop.ini; none when git can't
    /// say.
    fn ini_tracked(&self, p: &Path) -> Option<bool>;
    /// desktop.ini exists and its icon isn't one of ours.
    fn foreign_ini(&self, p: &Path) -> bool;
    fn exists(&self, p: &Path) -> bool;
    fn ini_present(&self, p: &Path) -> bool;
    /// `repo_icon::fingerprint`: the repo's icon.svg, `None` without one.
    fn repo_svg(&self, p: &Path) -> Option<String>;
}

#[derive(Clone, Debug, PartialEq)]
pub enum Op {
    Apply {
        path: PathBuf,
        state: FolderState,
        tip: String,
        mode: FolderIconMode,
        /// The icon.svg to draw (`RepoSvg` mode only), by fingerprint.
        svg: Option<String>,
    },
    Revert(PathBuf),
    /// Drop the ledger entry without touching the folder.
    Forget(PathBuf),
    Skip(PathBuf, &'static str),
    /// Up to date, but showing the status folder because the repo's
    /// icon.svg couldn't be used: why, reported like a skip.
    Note(PathBuf, String),
}

/// What to change so the folders match `statuses`. Folders already showing
/// the right icon cost no probing beyond one `ini_present`, and the cheap
/// probes run before the one that spawns git.
///
/// Entries no longer wanted are undone first, so a folder that comes back
/// under another spelling (a new key) is applied to a clean folder.
///
/// A folder is up to date when its state, tip, `mode` and (in `RepoSvg`
/// mode) icon.svg are what was applied, so a change to any of them
/// re-applies it once, and a mode switch re-applies every folder.
pub fn plan(
    ledger: &Ledger,
    statuses: &[RepoStatus],
    enabled: bool,
    mode: FolderIconMode,
    probe: &dyn Probe,
) -> Vec<Op> {
    let mut ops = Vec::new();
    let wanted: HashSet<String> = if enabled {
        statuses.iter().map(|s| key(&s.path)).collect()
    } else {
        HashSet::new()
    };
    for (k, e) in &ledger.entries {
        if wanted.contains(k) {
            continue;
        }
        ops.push(if probe.exists(&e.path) {
            Op::Revert(e.path.clone())
        } else {
            Op::Forget(e.path.clone())
        });
    }
    if enabled {
        for s in statuses {
            let path = &s.path;
            let entry = ledger.entries.get(&key(path));
            let view = local_view(s);
            let (state, tip) = (FolderState::of(&view), tip(&view));
            let read_svg = || match mode {
                FolderIconMode::RepoSvg => probe.repo_svg(path),
                FolderIconMode::Status => None,
            };
            // `git clean -X` removes desktop.ini without telling the ledger.
            // A new ICON_VERSION means new file names to point at. The
            // icon.svg is read only for a folder that may be up to date,
            // or is about to be applied.
            let mut svg = None;
            if let Some(e) = entry.filter(|e| {
                e.state == state && e.tip == tip && e.icon_version == ICON_VERSION && e.mode == mode
            }) {
                let now = read_svg();
                if e.svg == now && probe.ini_present(path) {
                    if let Some(why) = &e.svg_error {
                        ops.push(Op::Note(path.clone(), why.clone()));
                    }
                    continue;
                }
                svg = Some(now);
            }
            // A drive root (`D:\` as the root and a repo itself) has no
            // folder icon to replace.
            if path.parent().is_none() || !probe.eligible(path) {
                if entry.is_some() {
                    ops.push(Op::Revert(path.clone()));
                }
                ops.push(Op::Skip(path.clone(), SKIP_INELIGIBLE));
                continue;
            }
            // The git probe is the costly one: skip it for a foreign file
            // we have nothing to undo in.
            let foreign = probe.foreign_ini(path);
            let tracked = if foreign && entry.is_none() {
                Some(false)
            } else {
                probe.ini_tracked(path)
            };
            // Left as it is, its entry too, until git answers.
            let Some(tracked) = tracked else {
                ops.push(Op::Skip(path.clone(), SKIP_UNKNOWN));
                continue;
            };
            let reason = if foreign {
                Some(SKIP_FOREIGN)
            } else if tracked {
                Some(SKIP_TRACKED)
            } else {
                None
            };
            if let Some(reason) = reason {
                if entry.is_some() {
                    // Never write into a file git tracks, even to undo ours.
                    // An untracked one with someone else's icon (Properties >
                    // Customize) still has our InfoTip, which revert removes
                    // on its own.
                    ops.push(if tracked {
                        Op::Forget(path.clone())
                    } else {
                        Op::Revert(path.clone())
                    });
                }
                ops.push(Op::Skip(path.clone(), reason));
                continue;
            }
            ops.push(Op::Apply {
                path: path.clone(),
                state,
                tip,
                mode,
                svg: svg.unwrap_or_else(read_svg),
            });
        }
    }
    ops
}

/// A failed fetch says nothing about the folder itself, and a flaky network
/// shouldn't flip every icon to red and back. Show the local state instead.
fn local_view(s: &RepoStatus) -> RepoStatus {
    let mut view = s.clone();
    if view.fetch_failed {
        view.error = None;
        view.fetch_failed = false;
    }
    view
}

/// The folder's InfoTip. No timestamps, so it only changes with the status.
pub fn tip(s: &RepoStatus) -> String {
    if let Some(error) = &s.error {
        let line = error.lines().next().unwrap_or_default().trim();
        let short: String = line.chars().take(120).collect();
        return format!("{TIP_PREFIX} error: {short}");
    }
    let mut parts = Vec::new();
    if let Some(op) = &s.operation {
        parts.push(op.clone());
    } else if let Some(oid) = &s.detached {
        parts.push(format!("detached at {oid}"));
    } else if !s.has_upstream {
        parts.push("no upstream".to_string());
    }
    if s.ahead > 0 {
        parts.push(format!("⬆{}", s.ahead));
    }
    if s.behind > 0 {
        parts.push(format!("⬇{}", s.behind));
    }
    if s.dirty {
        parts.push("uncommitted changes".to_string());
    }
    if !s.unpushed_branches.is_empty() {
        parts.push(s.unpushed_branches_text());
    }
    if parts.is_empty() {
        parts.push("in sync".to_string());
    }
    if s.stashes > 0 {
        parts.push(format!("{} stashed", s.stashes));
    }
    format!("{TIP_PREFIX} {}", parts.join(", "))
}

/// Versioned per state: Explorer caches icons by path, so new artwork needs
/// a new name rather than new bytes.
pub fn icon_file(dir: &Path, s: FolderState) -> PathBuf {
    icons_dir(dir).join(format!("{}-v{ICON_VERSION}.ico", s.name()))
}

fn icons_dir(data_dir: &Path) -> PathBuf {
    data_dir.join("icons")
}

/// Repo icons (and their temp files) among `names`, the icons dir's
/// files, that no ledger entry points at and none is kept: their repo is
/// gone, or now shows another colour or picture.
fn stale_repo_icons(ledger: &Ledger, names: impl IntoIterator<Item = String>) -> Vec<String> {
    let used: HashSet<&str> = ledger
        .entries
        .values()
        .filter_map(|e| e.repo_icon.as_deref())
        .chain(ledger.kept.iter().map(|k| k.repo_icon.as_str()))
        .collect();
    names
        .into_iter()
        .filter(|name| repo_icon::is_repo_icon_file(name) && !used.contains(name.as_str()))
        .collect()
}

/// What an apply in `RepoSvg` mode records about the repo's icon.svg.
#[derive(Debug, Default, PartialEq)]
struct SvgOutcome {
    /// For the ledger entry's fields of the same names.
    svg: Option<String>,
    svg_error: Option<String>,
    repo_icon: Option<String>,
    /// Why the status folder shows instead, to report this time.
    note: Option<String>,
}

/// Loads and draws the icon.svg that `plan` saw as `planned`; `draw`
/// returns the .ico's file name.
///
/// The file's own faults are recorded with its fingerprint, so it isn't
/// tried again until it changes. Any other failure (it couldn't be read,
/// drawing it took too long, the .ico couldn't be saved) records no
/// fingerprint, so the next sync tries again, this run or the next.
fn draw_repo_svg(
    planned: String,
    load: impl FnOnce() -> Result<Option<Vec<u8>>, repo_icon::Error>,
    draw: impl FnOnce(&[u8]) -> Result<String, repo_icon::Error>,
) -> SvgOutcome {
    let (svg, drawn) = match load() {
        // Gone since: the status folder is right.
        Ok(None) => return SvgOutcome::default(),
        Ok(Some(bytes)) => (repo_icon::fingerprint_of(&bytes), draw(&bytes)),
        Err(e) => (planned, Err(e)),
    };
    match drawn {
        Ok(name) => SvgOutcome {
            svg: Some(svg),
            repo_icon: Some(name),
            ..SvgOutcome::default()
        },
        Err(e) if e.transient => SvgOutcome {
            note: Some(e.message),
            ..SvgOutcome::default()
        },
        Err(e) => SvgOutcome {
            svg: Some(svg),
            svg_error: Some(e.message.clone()),
            repo_icon: None,
            note: Some(e.message),
        },
    }
}

/// desktop.ini text. The shell writes UTF-16 with a BOM, people write ANSI.
fn decode_ini(bytes: &[u8]) -> String {
    if let Some(rest) = bytes.strip_prefix(&[0xFF, 0xFE]) {
        let units: Vec<u16> = rest
            .as_chunks::<2>()
            .0
            .iter()
            .map(|&c| u16::from_le_bytes(c))
            .collect();
        String::from_utf16_lossy(&units)
    } else {
        let bytes = bytes.strip_prefix(&[0xEF, 0xBB, 0xBF]).unwrap_or(bytes);
        String::from_utf8_lossy(bytes).into_owned()
    }
}

/// A value from an INI file; sections and keys are case-insensitive.
fn ini_value(text: &str, section: &str, key: &str) -> Option<String> {
    let mut in_section = false;
    for line in text.lines() {
        let line = line.trim();
        if let Some(name) = line.strip_prefix('[').and_then(|l| l.strip_suffix(']')) {
            in_section = name.trim().eq_ignore_ascii_case(section);
        } else if in_section
            && let Some((k, v)) = line.split_once('=')
            && k.trim().eq_ignore_ascii_case(key)
        {
            return Some(v.trim().to_string());
        }
    }
    None
}

/// Whether any key is left, so an ini we created can be deleted when not.
fn ini_has_keys(text: &str) -> bool {
    text.lines()
        .map(str::trim)
        .any(|l| !l.is_empty() && !l.starts_with(';') && !(l.starts_with('[') && l.ends_with(']')))
}

/// The icon desktop.ini points at: `IconResource`, or the older `IconFile`.
fn ini_icon(text: &str) -> Option<String> {
    ini_value(text, SECTION, "IconResource").or_else(|| ini_value(text, SECTION, "IconFile"))
}

/// Whether desktop.ini's icon is the file named `name`, wherever it is.
fn ini_points_at(text: &str, name: &str) -> bool {
    ini_icon(text).is_some_and(|icon| norm(&icon).contains(&norm(name)))
}

/// Whether an `IconResource` value (`path,index`, maybe quoted or with
/// `%VARS%`) points into our icons dir.
fn is_ours(value: &str, icons_dir: &Path, env: &dyn Fn(&str) -> Option<String>) -> bool {
    let value = value.trim();
    let file = match value.rsplit_once(',') {
        Some((file, index)) if index.trim().parse::<i32>().is_ok() => file,
        _ => value,
    };
    let file = expand_env(file.trim().trim_matches('"'), env);
    let dir = norm(&icons_dir.to_string_lossy());
    norm(&file)
        .strip_prefix(&dir)
        .is_some_and(|rest| rest.starts_with('\\'))
}

/// Any desktop.ini that doesn't point at our icons belongs to someone else,
/// even one without an icon: reverting would delete its other keys.
fn foreign(text: &str, icons_dir: &Path, env: &dyn Fn(&str) -> Option<String>) -> bool {
    !ini_icon(text).is_some_and(|v| is_ours(&v, icons_dir, env))
}

fn expand_env(text: &str, env: &dyn Fn(&str) -> Option<String>) -> String {
    let mut out = String::new();
    let mut rest = text;
    while let Some(start) = rest.find('%') {
        let after = &rest[start + 1..];
        let Some(end) = after.find('%') else { break };
        out.push_str(&rest[..start]);
        match env(&after[..end]) {
            Some(value) => out.push_str(&value),
            None => out.push_str(&rest[start..start + end + 2]),
        }
        rest = &after[end + 1..];
    }
    out.push_str(rest);
    out
}

/// Windows path text for comparing: one separator, no case, no trailing slash.
fn norm(path: &str) -> String {
    path.replace('/', "\\")
        .trim_end_matches('\\')
        .to_lowercase()
}

/// Whether `path` is `root` or inside it.
fn under(path: &str, root: &str) -> bool {
    let (path, root) = (norm(path), norm(root));
    !root.is_empty()
        && path
            .strip_prefix(&root)
            .is_some_and(|rest| rest.is_empty() || rest.starts_with('\\'))
}

/// `C:\` for a path on a drive letter (verbatim `\\?\C:\` too), `None` for
/// UNC and anything else Explorer may not trust.
fn drive_root(path: &str) -> Option<String> {
    let path = path.replace('/', "\\");
    let path = path.strip_prefix(r"\\?\").unwrap_or(&path);
    let mut chars = path.chars();
    match (chars.next(), chars.next()) {
        (Some(letter), Some(':')) if letter.is_ascii_alphabetic() => Some(format!("{letter}:\\")),
        _ => None,
    }
}

/// At most `BURST` shell notifications per `WINDOW`: enabling the feature on
/// a big folder must not flood Explorer with refreshes.
#[derive(Default)]
struct Throttle {
    window: Option<Instant>,
    sent: usize,
}

impl Throttle {
    const BURST: usize = 20;
    const WINDOW: Duration = Duration::from_millis(100);

    /// Takes a slot now, or says how long until the next one.
    fn admit(&mut self, now: Instant) -> Result<(), Duration> {
        match self.window {
            Some(start) if now.duration_since(start) < Self::WINDOW => {
                if self.sent < Self::BURST {
                    self.sent += 1;
                    Ok(())
                } else {
                    Err(Self::WINDOW - now.duration_since(start))
                }
            }
            _ => {
                self.window = Some(now);
                self.sent = 1;
                Ok(())
            }
        }
    }
}

#[cfg(windows)]
pub use shell::{Worker, revert_all_blocking};

#[cfg(windows)]
mod shell {
    use super::*;
    use crate::icon;
    use std::collections::VecDeque;
    use std::os::windows::ffi::OsStrExt;
    use std::sync::mpsc;
    use windows_sys::Win32::Storage::FileSystem::{
        FILE_ATTRIBUTE_HIDDEN, FILE_ATTRIBUTE_NORMAL, FILE_ATTRIBUTE_READONLY,
        FILE_ATTRIBUTE_SYSTEM, GetDriveTypeW, GetFileAttributesW, INVALID_FILE_ATTRIBUTES,
        SetFileAttributesW,
    };
    use windows_sys::Win32::System::Com::{
        COINIT_APARTMENTTHREADED, COINIT_DISABLE_OLE1DDE, CoInitializeEx, CoUninitialize,
    };
    use windows_sys::Win32::System::WindowsProgramming::{DRIVE_FIXED, WritePrivateProfileStringW};
    use windows_sys::Win32::UI::Shell::{
        FCS_FORCEWRITE, FCSM_ICONFILE, FCSM_INFOTIP, PathMakeSystemFolderW,
        PathUnmakeSystemFolderW, SHCNE_UPDATEITEM, SHCNF_FLUSHNOWAIT, SHCNF_PATHW, SHChangeNotify,
        SHFOLDERCUSTOMSETTINGS, SHGetSetFolderCustomSettings,
    };

    const INI: &str = "desktop.ini";

    type Job = (Vec<RepoStatus>, bool, FolderIconMode);
    type Skips = Vec<(PathBuf, String)>;

    /// Applies plans on its own thread, coalescing to the latest request.
    /// Dropping it ends the thread once the current batch is done.
    pub struct Worker {
        tx: mpsc::Sender<Job>,
    }

    impl Worker {
        /// `report` gets the skipped folders and why, whenever that list changes.
        pub fn start(data_dir: PathBuf, report: impl Fn(Skips) + Send + 'static) -> Self {
            let (tx, rx) = mpsc::channel::<Job>();
            let _ = std::thread::Builder::new()
                .name("folder-icons".into())
                .spawn(move || {
                    let _com = Com::init();
                    let mut engine = Engine::new(data_dir);
                    let mut last: Option<Skips> = None;
                    while let Ok(mut job) = rx.recv() {
                        while let Ok(newer) = rx.try_recv() {
                            job = newer;
                        }
                        let run = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
                            engine.sync(&job.0, job.1, job.2).0
                        }));
                        if let Ok(skips) = run
                            && last.as_ref() != Some(&skips)
                        {
                            report(skips.clone());
                            last = Some(skips);
                        }
                    }
                });
            Self { tx }
        }

        /// Repo icons are drawn here too, on the worker's thread.
        pub fn sync(&self, statuses: Vec<RepoStatus>, enabled: bool, mode: FolderIconMode) {
            let _ = self.tx.send((statuses, enabled, mode));
        }
    }

    /// `gitstat --remove-folder-icons`: reverts every ledger entry and
    /// returns how many folders were restored.
    pub fn revert_all_blocking(data_dir: &Path) -> Result<usize, String> {
        let data_dir = data_dir.to_path_buf();
        // Its own thread, so COM on the caller's thread stays as it was.
        let joined = std::thread::spawn(move || {
            let _com = Com::init();
            Engine::new(data_dir).sync(&[], false, FolderIconMode::Status)
        })
        .join();
        let (failed, reverted) = joined.map_err(|_| "internal error".to_string())?;
        if failed.is_empty() {
            return Ok(reverted);
        }
        let list: Vec<String> = failed
            .iter()
            .map(|(p, why)| format!("{}: {why}", p.display()))
            .collect();
        Err(format!(
            "restored {reverted} folders, but not these:\n{}",
            list.join("\n")
        ))
    }

    /// Single-threaded COM for the shell calls; uninitialised on drop.
    struct Com(bool);

    impl Com {
        fn init() -> Self {
            let flags = (COINIT_APARTMENTTHREADED | COINIT_DISABLE_OLE1DDE) as u32;
            Self(unsafe { CoInitializeEx(std::ptr::null(), flags) } >= 0)
        }
    }

    impl Drop for Com {
        fn drop(&mut self) {
            if self.0 {
                unsafe { CoUninitialize() };
            }
        }
    }

    fn wide(text: &std::ffi::OsStr) -> Vec<u16> {
        text.encode_wide().chain(Some(0)).collect()
    }

    fn attributes(path: &Path) -> Option<u32> {
        let attrs = unsafe { GetFileAttributesW(wide(path.as_os_str()).as_ptr()) };
        (attrs != INVALID_FILE_ATTRIBUTES).then_some(attrs)
    }

    fn env(name: &str) -> Option<String> {
        std::env::var(name).ok().filter(|v| !v.is_empty())
    }

    struct ShellProbe {
        icons_dir: PathBuf,
        onedrive: Vec<String>,
    }

    impl ShellProbe {
        fn new(icons_dir: PathBuf) -> Self {
            let onedrive = ["OneDrive", "OneDriveCommercial", "OneDriveConsumer"]
                .iter()
                .filter_map(|v| env(v))
                .collect();
            Self {
                icons_dir,
                onedrive,
            }
        }
    }

    impl Probe for ShellProbe {
        fn eligible(&self, p: &Path) -> bool {
            let text = p.to_string_lossy();
            if self.onedrive.iter().any(|root| under(&text, root)) {
                return false;
            }
            drive_root(&text).is_some_and(|root| {
                let root = wide(root.as_ref());
                (unsafe { GetDriveTypeW(root.as_ptr()) }) == DRIVE_FIXED
            })
        }

        fn ini_tracked(&self, p: &Path) -> Option<bool> {
            crate::git::is_tracked(p, Path::new(INI))
        }

        fn foreign_ini(&self, p: &Path) -> bool {
            match std::fs::read(p.join(INI)) {
                Ok(bytes) => foreign(&decode_ini(&bytes), &self.icons_dir, &env),
                Err(e) => e.kind() != std::io::ErrorKind::NotFound,
            }
        }

        fn exists(&self, p: &Path) -> bool {
            p.is_dir()
        }

        fn ini_present(&self, p: &Path) -> bool {
            p.join(INI).exists()
        }

        fn repo_svg(&self, p: &Path) -> Option<String> {
            repo_icon::fingerprint(p)
        }
    }

    /// Queued `SHCNE_UPDATEITEM`s, sent through the [`Throttle`].
    #[derive(Default)]
    struct Notifier {
        queue: VecDeque<Vec<u16>>,
        throttle: Throttle,
    }

    impl Notifier {
        fn push(&mut self, path: &Path) {
            self.queue.push_back(wide(path.as_os_str()));
        }

        /// Sends what the throttle allows; with `wait`, sleeps until all are sent.
        fn pump(&mut self, wait: bool) {
            while let Some(path) = self.queue.front() {
                match self.throttle.admit(Instant::now()) {
                    Ok(()) => {
                        unsafe {
                            SHChangeNotify(
                                SHCNE_UPDATEITEM as i32,
                                SHCNF_PATHW | SHCNF_FLUSHNOWAIT,
                                path.as_ptr().cast(),
                                std::ptr::null(),
                            )
                        };
                        self.queue.pop_front();
                    }
                    Err(delay) if wait => std::thread::sleep(delay),
                    Err(_) => return,
                }
            }
        }
    }

    struct Engine {
        data_dir: PathBuf,
        ledger_file: PathBuf,
        ledger: Ledger,
        /// The ledger exists but couldn't be read: nothing is applied or
        /// saved until it can, or it would be overwritten.
        load_error: Option<String>,
        icons_ready: bool,
        /// Repo icons may have fallen out of use since the last cleanup.
        /// True at first, for what an earlier run left.
        repo_icons_dirty: bool,
        notifier: Notifier,
        renderer: repo_icon::Renderer,
    }

    impl Engine {
        fn new(data_dir: PathBuf) -> Self {
            let ledger_file = data_dir.join(LEDGER_FILE);
            let (ledger, load_error) = match Ledger::load(&ledger_file) {
                Ok(ledger) => (ledger, None),
                Err(e) => (Ledger::default(), Some(e)),
            };
            Self {
                ledger,
                load_error,
                ledger_file,
                data_dir,
                icons_ready: false,
                repo_icons_dirty: true,
                notifier: Notifier::default(),
                renderer: repo_icon::Renderer::default(),
            }
        }

        /// Returns the folders left alone (or that failed) with the reason,
        /// and how many were reverted.
        fn sync(
            &mut self,
            statuses: &[RepoStatus],
            enabled: bool,
            mode: FolderIconMode,
        ) -> (Skips, usize) {
            if self.load_error.is_some() {
                // Maybe it was only locked for a moment.
                match Ledger::load(&self.ledger_file) {
                    Ok(ledger) => {
                        self.ledger = ledger;
                        self.load_error = None;
                    }
                    Err(e) => return (vec![(self.ledger_file.clone(), e)], 0),
                }
            }
            let probe = ShellProbe::new(icons_dir(&self.data_dir));
            let ops = plan(&self.ledger, statuses, enabled, mode, &probe);
            let (mut skips, mut reverted) = (Vec::new(), 0);
            for op in ops {
                if !matches!(op, Op::Skip(..) | Op::Note(..)) {
                    self.repo_icons_dirty = true;
                }
                match op {
                    Op::Apply {
                        path,
                        state,
                        tip,
                        mode,
                        svg,
                    } => match self.apply(&path, state, &tip, mode, svg) {
                        Ok(None) => {}
                        Ok(Some(note)) => skips.push((path, note)),
                        Err(e) => skips.push((path, e)),
                    },
                    Op::Revert(path) => match self.revert(&path) {
                        Ok(Reverted::Restored) => reverted += 1,
                        Ok(Reverted::Tracked) => skips.push((path, SKIP_TRACKED.to_string())),
                        Err(e) => skips.push((path, e)),
                    },
                    Op::Forget(path) => {
                        self.ledger.forget(&path);
                        if let Err(e) = self.ledger.save(&self.ledger_file) {
                            skips.push((path, e));
                        }
                    }
                    Op::Skip(path, why) => skips.push((path, why.to_string())),
                    Op::Note(path, why) => skips.push((path, why)),
                }
                self.notifier.pump(false);
            }
            self.notifier.pump(true);
            self.remove_stale_repo_icons();
            skips.sort_by(|a, b| a.0.cmp(&b.0));
            (skips, reverted)
        }

        /// Writes every state's .ico, touching only files whose bytes differ.
        fn ensure_icons(&mut self) -> Result<(), String> {
            if self.icons_ready {
                return Ok(());
            }
            let dir = icons_dir(&self.data_dir);
            let fail = |e: std::io::Error| format!("can't write icons in {}: {e}", dir.display());
            std::fs::create_dir_all(&dir).map_err(fail)?;
            for state in FolderState::ALL {
                write_if_changed(&icon_file(&self.data_dir, state), &icon::folder_ico(state))
                    .map_err(fail)?;
            }
            self.icons_ready = true;
            Ok(())
        }

        /// Draws the repo's icon.svg, `svg`, in `state`'s colour into its
        /// own .ico and returns that file's name. Errors say why the status
        /// folder shows instead.
        fn write_repo_icon(
            &self,
            path: &Path,
            state: FolderState,
            svg: &[u8],
        ) -> Result<String, repo_icon::Error> {
            let tone = state.tone();
            let ico = self.renderer.render(&key(path), svg, tone)?;
            let name = repo_icon::file_name(path, tone, svg);
            let file = icons_dir(&self.data_dir).join(&name);
            write_if_changed(&file, &ico).map_err(|e| repo_icon::Error {
                message: format!("{}: {e}", file.display()),
                transient: true,
            })?;
            Ok(name)
        }

        /// Deletes the repo icons no ledger entry points at, and lets go of
        /// kept ones whose folder shows another icon now.
        fn remove_stale_repo_icons(&mut self) {
            if !std::mem::take(&mut self.repo_icons_dirty) {
                return;
            }
            if self.ledger.prune_kept(shows_icon) {
                // Or with the next change.
                let _ = self.ledger.save(&self.ledger_file);
            }
            let dir = icons_dir(&self.data_dir);
            let Ok(listing) = std::fs::read_dir(&dir) else {
                return;
            };
            let names = listing
                .flatten()
                .filter_map(|e| e.file_name().into_string().ok());
            for name in stale_repo_icons(&self.ledger, names) {
                // Maybe in use by Explorer this moment: next time, then.
                if std::fs::remove_file(dir.join(&name)).is_err() {
                    self.repo_icons_dirty = true;
                }
            }
        }

        /// Returns why the status folder shows instead of the repo's
        /// icon.svg, if it does in `RepoSvg` mode.
        fn apply(
            &mut self,
            path: &Path,
            state: FolderState,
            tip: &str,
            mode: FolderIconMode,
            svg: Option<String>,
        ) -> Result<Option<String>, String> {
            self.ensure_icons()?;
            let drawn = match svg {
                Some(planned) => draw_repo_svg(
                    planned,
                    || repo_icon::load(path),
                    |svg| self.write_repo_icon(path, state, svg),
                ),
                None => SvgOutcome::default(),
            };
            let icon = match &drawn.repo_icon {
                Some(name) => icons_dir(&self.data_dir).join(name),
                None => icon_file(&self.data_dir, state),
            };
            // Before desktop.ini exists, or the repo shows as dirty.
            crate::git::ensure_excluded(path, &format!("/{INI}"))
                .map_err(|e| format!("can't exclude desktop.ini: {e}"))?;

            let ini = path.join(INI);
            let ini_existed = ini.exists();
            let folder_attrs = attributes(path).ok_or("folder is gone")?;
            let prev = self.ledger.get(path).cloned();
            // `plan` applies only to a desktop.ini that is missing or points
            // at our icons, so an existing one with no entry is ours from
            // before the ledger lost it (folder renamed, ledger corrupt):
            // the file and the folder's ReadOnly mark both came from us.
            let adopted = prev.is_none() && ini_existed;
            let entry = Entry {
                path: path.to_path_buf(),
                state,
                tip: tip.to_string(),
                created_ini: !ini_existed
                    || adopted
                    || prev.as_ref().is_some_and(|e| e.created_ini),
                had_readonly: match &prev {
                    Some(e) => e.had_readonly,
                    None if adopted => false,
                    None => folder_attrs & (FILE_ATTRIBUTE_READONLY | FILE_ATTRIBUTE_SYSTEM) != 0,
                },
                icon_version: ICON_VERSION,
                mode,
                svg: drawn.svg,
                svg_error: drawn.svg_error,
                repo_icon: drawn.repo_icon,
            };
            // Record first, so a crash mid-write still leaves something to revert.
            if prev.is_none() {
                self.ledger.entries.insert(key(path), entry.clone());
                if let Err(e) = self.ledger.save(&self.ledger_file) {
                    self.ledger.entries.remove(&key(path));
                    return Err(e);
                }
            }
            if let Err(e) = write_settings(path, &ini, ini_existed, &icon, tip) {
                let _ = self.revert(path);
                return Err(e);
            }
            self.ledger.entries.insert(key(path), entry);
            self.notifier.push(path);
            self.ledger.save(&self.ledger_file)?;
            Ok(drawn.note)
        }

        /// Undoes our changes to a folder and drops its entry. An error
        /// keeps the entry, so the next sync tries again.
        fn revert(&mut self, path: &Path) -> Result<Reverted, String> {
            let Some(entry) = self.ledger.get(path).cloned() else {
                return Ok(Reverted::Restored);
            };
            let ini = path.join(INI);
            // Committed or pulled in since: the user owns it now. Drop our
            // record and leave the file and the folder alone.
            if ini.exists() && path.join(".git").exists() {
                match crate::git::is_tracked(path, Path::new(INI)) {
                    Some(true) => {
                        self.ledger.forget(path);
                        self.ledger.save(&self.ledger_file)?;
                        return Ok(Reverted::Tracked);
                    }
                    Some(false) => {}
                    // A failed git call is no reason to forget our changes:
                    // keep the entry, and the next sync tries again.
                    None => {
                        return Err(format!(
                            "{}: couldn't tell whether git tracks it",
                            ini.display()
                        ));
                    }
                }
            }
            // Whatever is left in desktop.ini still needs the folder marked.
            let mut ini_in_use = false;
            let bytes = match std::fs::read(&ini) {
                Ok(bytes) => Some(bytes),
                Err(e) if e.kind() == std::io::ErrorKind::NotFound => None,
                // Locked or unreadable: it may still hold our keys.
                Err(e) => return Err(format!("{}: {e}", ini.display())),
            };
            if let Some(bytes) = bytes {
                let text = decode_ini(&bytes);
                let icons = icons_dir(&self.data_dir);
                let icon_ours = ini_icon(&text).is_some_and(|v| is_ours(&v, &icons, &env));
                let tip_ours =
                    ini_value(&text, SECTION, "InfoTip").is_some_and(|t| t.starts_with(TIP_PREFIX));
                let mut keys = Vec::new();
                if icon_ours {
                    keys.extend(["IconResource", "IconFile", "IconIndex"]);
                }
                if tip_ours {
                    keys.push("InfoTip");
                }
                clear_keys(&ini, &keys)?;
                let empty = std::fs::read(&ini).is_ok_and(|b| !ini_has_keys(&decode_ini(&b)));
                if entry.created_ini && empty {
                    let ini_w = wide(ini.as_os_str());
                    unsafe { SetFileAttributesW(ini_w.as_ptr(), FILE_ATTRIBUTE_NORMAL) };
                    std::fs::remove_file(&ini).map_err(|e| format!("{}: {e}", ini.display()))?;
                }
                ini_in_use = !empty;
            }
            if !entry.had_readonly && !ini_in_use {
                unsafe { PathUnmakeSystemFolderW(wide(path.as_os_str()).as_ptr()) };
            }
            self.notifier.push(path);
            self.ledger.entries.remove(&key(path));
            self.ledger.save(&self.ledger_file)?;
            Ok(Reverted::Restored)
        }
    }

    enum Reverted {
        Restored,
        /// desktop.ini is tracked by git now, so it was left as it is.
        Tracked,
    }

    /// Whether `folder`'s desktop.ini points at the icon file `name`, or
    /// may: one that can't be read this moment counts.
    fn shows_icon(folder: &Path, name: &str) -> bool {
        match std::fs::read(folder.join(INI)) {
            Ok(bytes) => ini_points_at(&decode_ini(&bytes), name),
            Err(e) => e.kind() != std::io::ErrorKind::NotFound,
        }
    }

    /// Writes `bytes` to `file` through a temp file and a rename, unless
    /// it holds them already.
    fn write_if_changed(file: &Path, bytes: &[u8]) -> std::io::Result<()> {
        if std::fs::read(file).ok().as_deref() == Some(bytes) {
            return Ok(());
        }
        let tmp = file.with_extension("ico.tmp");
        std::fs::write(&tmp, bytes)?;
        std::fs::rename(&tmp, file)
    }

    /// Points desktop.ini at `icon` and sets the tip, then marks the
    /// folder so the shell reads it.
    fn write_settings(
        folder: &Path,
        ini: &Path,
        ini_existed: bool,
        icon: &Path,
        tip: &str,
    ) -> Result<(), String> {
        if !ini_existed {
            // Profile APIs keep a file's encoding, and an ANSI ini would turn
            // the tip's arrows into `?`. Seed it as UTF-16.
            let seed: Vec<u8> = format!("\u{FEFF}[{SECTION}]\r\n")
                .encode_utf16()
                .flat_map(u16::to_le_bytes)
                .collect();
            std::fs::write(ini, seed).map_err(|e| format!("{}: {e}", ini.display()))?;
        }
        let mut icon = wide(icon.as_os_str());
        let mut tip = wide(tip.as_ref());
        let folder_w = wide(folder.as_os_str());
        // All-zero is valid for this plain C struct: null pointers and zero counts.
        let mut fcs: SHFOLDERCUSTOMSETTINGS = unsafe { std::mem::zeroed() };
        fcs.dwSize = size_of::<SHFOLDERCUSTOMSETTINGS>() as u32;
        fcs.dwMask = FCSM_ICONFILE | FCSM_INFOTIP;
        fcs.pszIconFile = icon.as_mut_ptr();
        fcs.iIconIndex = 0;
        fcs.pszInfoTip = tip.as_mut_ptr();
        let hr =
            unsafe { SHGetSetFolderCustomSettings(&mut fcs, folder_w.as_ptr(), FCS_FORCEWRITE) };
        if hr < 0 {
            return Err(format!("can't write desktop.ini (0x{:08X})", hr as u32));
        }
        // The shell usually hides it already; make sure, it's our clutter.
        let ini_w = wide(ini.as_os_str());
        if let Some(attrs) = attributes(ini) {
            let attrs = attrs | FILE_ATTRIBUTE_HIDDEN | FILE_ATTRIBUTE_SYSTEM;
            unsafe { SetFileAttributesW(ini_w.as_ptr(), attrs) };
        }
        if unsafe { PathMakeSystemFolderW(folder_w.as_ptr()) } == 0 {
            return Err("can't mark the folder as customised".to_string());
        }
        Ok(())
    }

    /// Removes `keys` from the `.ShellClassInfo` section and flushes the
    /// profile cache so a following read sees the file as it is on disk.
    fn clear_keys(ini: &Path, keys: &[&str]) -> Result<(), String> {
        let ini_w = wide(ini.as_os_str());
        let section = wide(SECTION.as_ref());
        for k in keys {
            let k = wide(k.as_ref());
            let ok = unsafe {
                WritePrivateProfileStringW(
                    section.as_ptr(),
                    k.as_ptr(),
                    std::ptr::null(),
                    ini_w.as_ptr(),
                )
            };
            if ok == 0 {
                return Err(format!("can't edit {}", ini.display()));
            }
        }
        unsafe {
            WritePrivateProfileStringW(
                std::ptr::null(),
                std::ptr::null(),
                std::ptr::null(),
                ini_w.as_ptr(),
            )
        };
        Ok(())
    }

    #[cfg(test)]
    mod tests {
        use super::*;
        use std::process::Command;

        fn git(dir: &Path, args: &[&str]) -> String {
            let out = Command::new("git")
                .arg("-C")
                .arg(dir)
                .args(args)
                .output()
                .unwrap();
            assert!(out.status.success(), "git {args:?}");
            String::from_utf8_lossy(&out.stdout).into_owned()
        }

        /// The repo icons in gitstat's icons folder, by name.
        fn repo_icons(data: &Path) -> Vec<String> {
            let mut names: Vec<String> = std::fs::read_dir(icons_dir(data))
                .unwrap()
                .flatten()
                .filter_map(|e| e.file_name().into_string().ok())
                .filter(|n| repo_icon::is_repo_icon_file(n))
                .collect();
            names.sort();
            names
        }

        /// The icon a desktop.ini names.
        fn ini_icon_of(ini: &Path) -> String {
            ini_icon(&decode_ini(&std::fs::read(ini).unwrap())).unwrap()
        }

        /// A one-colour square picture.
        fn svg(fill: &str) -> String {
            format!(
                r#"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 8 8"><rect width="8" height="8" fill="{fill}"/></svg>"#
            )
        }

        /// Syncs one repo and expects no skips.
        fn sync_clean(engine: &mut Engine, status: &RepoStatus, mode: FolderIconMode) {
            let (skips, _) = engine.sync(std::slice::from_ref(status), true, mode);
            assert!(skips.is_empty(), "{skips:?}");
        }

        /// The Windows CI round trip: apply leaves the repo clean and the
        /// folder customised, revert restores both.
        #[test]
        fn apply_then_revert() {
            let root = std::env::temp_dir().join(format!("gitstat-icons-{}", std::process::id()));
            let _ = std::fs::remove_dir_all(&root);
            let repo = root.join("repo");
            std::fs::create_dir_all(&repo).unwrap();
            git(&repo, &["init", "-q"]);
            let data = root.join("data");
            let status = RepoStatus {
                name: "repo".into(),
                path: repo.clone(),
                dirty: true,
                ..Default::default()
            };
            let _com = Com::init();
            let mut engine = Engine::new(data.clone());
            sync_clean(&mut engine, &status, FolderIconMode::Status);
            check_applied(&repo, &data, &status);

            // Unchanged status: nothing to do.
            assert_eq!(
                engine.sync(std::slice::from_ref(&status), true, FolderIconMode::Status),
                (vec![], 0)
            );

            // The ledger lost track (renamed folder, corrupt ledger): our
            // desktop.ini is adopted as ours, so revert still restores all.
            std::fs::remove_file(data.join(LEDGER_FILE)).unwrap();
            let mut engine = Engine::new(data.clone());
            sync_clean(&mut engine, &status, FolderIconMode::Status);
            let entry = engine.ledger.get(&repo).unwrap().clone();
            assert!(entry.created_ini && !entry.had_readonly, "{entry:?}");

            check_repo_svg(&mut engine, &repo, &data, &status);
            check_committed_ini(&mut engine, &repo, &data, &status);
            drop(engine);
            check_reverted(&repo, &data);
            let _ = std::fs::remove_dir_all(&root);
        }

        /// After the first sync: the repo is clean and its folder shows
        /// our icon and tip, in the ledger.
        fn check_applied(repo: &Path, data: &Path, status: &RepoStatus) {
            let ini = repo.join(INI);
            let ini_attrs = attributes(&ini).unwrap();
            assert_ne!(ini_attrs & FILE_ATTRIBUTE_HIDDEN, 0);
            assert_ne!(ini_attrs & FILE_ATTRIBUTE_SYSTEM, 0);
            let folder = attributes(repo).unwrap();
            assert_ne!(
                folder & (FILE_ATTRIBUTE_READONLY | FILE_ATTRIBUTE_SYSTEM),
                0
            );
            assert_eq!(git(repo, &["status", "--porcelain"]), "");
            let text = decode_ini(&std::fs::read(&ini).unwrap());
            assert!(is_ours(&ini_icon(&text).unwrap(), &icons_dir(data), &env));
            assert_eq!(ini_value(&text, SECTION, "InfoTip").unwrap(), tip(status));
            assert_eq!(
                Ledger::load(&data.join(LEDGER_FILE)).unwrap().entries.len(),
                1
            );
        }

        /// The repo's own icon: its own .ico, which a new picture
        /// replaces, and a broken one falls back with a note.
        fn check_repo_svg(engine: &mut Engine, repo: &Path, data: &Path, status: &RepoStatus) {
            let svg_mode = FolderIconMode::RepoSvg;
            let ini = repo.join(INI);
            std::fs::create_dir_all(repo.join(repo_icon::DIR)).unwrap();
            std::fs::write(repo_icon::svg_path(repo), svg("currentColor")).unwrap();
            sync_clean(engine, status, svg_mode);
            let first = engine.ledger.get(repo).unwrap().repo_icon.clone().unwrap();
            assert!(ini_icon_of(&ini).contains(&first), "{}", ini_icon_of(&ini));
            assert_eq!(repo_icons(data), std::slice::from_ref(&first));
            assert_eq!(
                engine.sync(std::slice::from_ref(status), true, svg_mode),
                (vec![], 0),
                "applied once"
            );
            std::fs::write(repo_icon::svg_path(repo), svg("#123456")).unwrap();
            sync_clean(engine, status, svg_mode);
            let second = engine.ledger.get(repo).unwrap().repo_icon.clone().unwrap();
            assert_ne!(first, second);
            assert_eq!(repo_icons(data), [second], "the old picture is cleaned up");
            std::fs::write(repo_icon::svg_path(repo), "<svg").unwrap();
            for _ in 0..2 {
                let (skips, _) = engine.sync(std::slice::from_ref(status), true, svg_mode);
                assert_eq!(skips.len(), 1, "{skips:?}");
                assert!(skips[0].1.contains("icon.svg"), "{skips:?}");
            }
            let entry = engine.ledger.get(repo).unwrap().clone();
            assert!(entry.svg_error.is_some() && entry.repo_icon.is_none());
            assert!(is_ours(&ini_icon_of(&ini), &icons_dir(data), &env));
            assert!(repo_icons(data).is_empty());
            std::fs::write(repo_icon::svg_path(repo), svg("currentColor")).unwrap();
            sync_clean(engine, status, svg_mode);
            assert_eq!(repo_icons(data).len(), 1);
        }

        /// desktop.ini committed: the folder is let go of as it is, and
        /// the icon it shows is kept. Untracked again, it is adopted.
        fn check_committed_ini(engine: &mut Engine, repo: &Path, data: &Path, status: &RepoStatus) {
            let svg_mode = FolderIconMode::RepoSvg;
            let ini = repo.join(INI);
            git(repo, &["add", "-f", INI]);
            let mut changed = status.clone();
            changed.ahead = 1;
            let (skips, _) = engine.sync(std::slice::from_ref(&changed), true, svg_mode);
            assert_eq!(skips, [(repo.to_path_buf(), SKIP_TRACKED.to_string())]);
            assert!(engine.ledger.get(repo).is_none());
            assert_eq!(engine.ledger.kept.len(), 1, "{:?}", engine.ledger.kept);
            let icons = repo_icons(data);
            assert_eq!(icons.len(), 1);
            assert!(
                ini_icon_of(&ini).contains(&icons[0]),
                "{}",
                ini_icon_of(&ini)
            );
            git(repo, &["rm", "--cached", "-q", INI]);
            sync_clean(engine, status, svg_mode);
            assert_eq!(repo_icons(data), icons);
        }

        /// After revert: no desktop.ini, no icons, the folder as it was
        /// and an empty ledger.
        fn check_reverted(repo: &Path, data: &Path) {
            assert_eq!(revert_all_blocking(data), Ok(1));
            assert!(!repo.join(INI).exists());
            assert!(repo_icons(data).is_empty(), "no folder uses them now");
            let folder = attributes(repo).unwrap();
            assert_eq!(
                folder & (FILE_ATTRIBUTE_READONLY | FILE_ATTRIBUTE_SYSTEM),
                0
            );
            assert!(
                Ledger::load(&data.join(LEDGER_FILE))
                    .unwrap()
                    .entries
                    .is_empty()
            );
        }
    }
}

#[cfg(test)]
mod tests;
