//! A directory lock shared with the TypeScript file store.

use std::{
    fs, io,
    path::{Path, PathBuf},
    process,
    sync::OnceLock,
    thread,
    time::{Duration, Instant, SystemTime, UNIX_EPOCH},
};

use serde::{Deserialize, Serialize};
use tiacore_wire::TiaError;
use uuid::Uuid;

use crate::{io_error, path_error, state_files::bounded_file};

pub const DEFAULT_LOCK_TIMEOUT_MS: u64 = 10_000;
pub const DEFAULT_STALE_LOCK_MS: u64 = 120_000;
pub const RECLAIM_GUARD_STALE_MS: u64 = 5_000;
pub const RELEASE_GUARD_WAIT_MS: u64 = 10_000;
const MAX_OWNER_BYTES: usize = 1024 * 1024;
const MAX_SAFE_INTEGER: f64 = 9_007_199_254_740_991.0;

#[derive(Clone, Copy, Debug)]
pub struct LockOptions {
    pub timeout_ms: u64,
    pub stale_lock_ms: u64,
}

impl Default for LockOptions {
    fn default() -> Self {
        Self {
            timeout_ms: DEFAULT_LOCK_TIMEOUT_MS,
            stale_lock_ms: DEFAULT_STALE_LOCK_MS,
        }
    }
}

#[derive(Deserialize, Serialize)]
#[serde(rename_all = "camelCase")]
struct Owner {
    created_at: f64,
    hostname: String,
    pid: f64,
    token: String,
}

fn read_owner(path: &Path) -> Option<Owner> {
    let (_, bytes) = bounded_file(&path.join("owner.json"), MAX_OWNER_BYTES, None)?;
    let owner: Owner = serde_json::from_slice(&bytes).ok()?;
    (owner.created_at.is_finite()
        && owner.pid.fract() == 0.0
        && owner.pid > 0.0
        && owner.pid <= MAX_SAFE_INTEGER)
        .then_some(owner)
}

fn hostname() -> &'static str {
    static HOSTNAME: OnceLock<String> = OnceLock::new();
    HOSTNAME.get_or_init(|| {
        #[cfg(target_os = "linux")]
        if let Ok(name) = fs::read_to_string("/proc/sys/kernel/hostname") {
            return name.trim_end_matches('\n').to_owned();
        }
        #[cfg(windows)]
        if let Ok(name) = std::env::var("COMPUTERNAME") {
            return name;
        }
        process::Command::new("hostname")
            .output()
            .ok()
            .filter(|result| result.status.success())
            .map(|result| {
                String::from_utf8_lossy(&result.stdout)
                    .trim_end_matches(['\r', '\n'])
                    .to_owned()
            })
            .unwrap_or_default()
    })
}

#[cfg(target_os = "linux")]
fn process_alive(pid: u64) -> bool {
    let proc = Path::new("/proc");
    // Lack of a working proc mount is not evidence that a process died.
    if !proc.join("self").is_dir() {
        return true;
    }
    !matches!(fs::metadata(proc.join(pid.to_string())), Err(error) if error.kind() == io::ErrorKind::NotFound)
}

#[cfg(all(unix, not(target_os = "linux")))]
fn process_alive(pid: u64) -> bool {
    process::Command::new("kill")
        .args(["-0", &pid.to_string()])
        .env("LC_ALL", "C")
        .output()
        .map_or(true, |result| {
            result.status.success()
                || !String::from_utf8_lossy(&result.stderr).contains("No such process")
        })
}

#[cfg(not(unix))]
fn process_alive(_pid: u64) -> bool {
    true
}

fn unix_millis(time: SystemTime) -> f64 {
    match time.duration_since(UNIX_EPOCH) {
        Ok(duration) => duration.as_secs_f64() * 1000.0,
        Err(error) => -(error.duration().as_secs_f64() * 1000.0),
    }
}

fn stale_owner(path: &Path, stale_ms: u64) -> Option<Option<String>> {
    let now = SystemTime::now();
    let owner = read_owner(path);
    let created_at = match &owner {
        Some(owner) => owner.created_at,
        None => unix_millis(fs::metadata(path).ok()?.modified().ok()?),
    };
    let local = hostname();
    let dead = owner.as_ref().is_some_and(|owner| {
        !local.is_empty() && owner.hostname == local && !process_alive(owner.pid as u64)
    });
    (dead || unix_millis(now) - created_at >= stale_ms as f64)
        .then(|| owner.map(|owner| owner.token))
}

fn back_off() {
    let jitter = u64::from(Uuid::new_v4().as_bytes()[0]) % 30;
    thread::sleep(Duration::from_millis(20 + jitter));
}

pub fn lock_path(cache_dir: impl AsRef<Path>) -> PathBuf {
    cache_dir.as_ref().join("state.lock")
}

fn with_suffix(path: &Path, suffix: &str) -> PathBuf {
    let mut full = path.as_os_str().to_owned();
    full.push(suffix);
    PathBuf::from(full)
}

struct DirectoryGuard(PathBuf);

impl Drop for DirectoryGuard {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

enum ReclaimGuard {
    Held { _directory: DirectoryGuard },
    Busy,
    Unavailable,
}

fn try_guard(path: &Path) -> ReclaimGuard {
    if fs::create_dir(path).is_ok() {
        return ReclaimGuard::Held {
            _directory: DirectoryGuard(path.into()),
        };
    }
    let Some(age) = fs::metadata(path)
        .ok()
        .and_then(|info| info.modified().ok())
        .and_then(|mtime| mtime.elapsed().ok())
    else {
        return if path.exists() {
            ReclaimGuard::Busy
        } else {
            ReclaimGuard::Unavailable
        };
    };
    if age >= Duration::from_millis(RECLAIM_GUARD_STALE_MS) {
        let _ = fs::remove_dir_all(path);
    }
    ReclaimGuard::Busy
}

fn discard_if_owned(path: &Path, token: Option<&str>) {
    retire_if_owned(path, token, |retired| {
        let _ = fs::remove_dir_all(retired);
    });
}

fn retire_if_owned(path: &Path, token: Option<&str>, remove: impl FnOnce(&Path)) {
    let owner = read_owner(path);
    if owner.as_ref().map(|owner| owner.token.as_str()) != token {
        return;
    }
    // Once renamed, recursive deletion cannot empty or remove a new live lock.
    let aside = with_suffix(path, &format!(".releasing.{}", Uuid::new_v4()));
    if fs::rename(path, &aside).is_ok() {
        remove(&aside);
    }
}

fn sweep_discarded(cache_dir: &Path) {
    for entry in fs::read_dir(cache_dir).into_iter().flatten().flatten() {
        if entry
            .file_name()
            .to_string_lossy()
            .starts_with("state.lock.releasing.")
        {
            let _ = fs::remove_dir_all(entry.path());
        }
    }
}

#[must_use = "the lock is held until the guard is dropped"]
pub struct StateLock {
    path: PathBuf,
    token: String,
}

impl StateLock {
    /// Returns no guard if another owner holds the lock until the deadline.
    pub fn acquire(
        cache_dir: impl AsRef<Path>,
        options: LockOptions,
    ) -> Result<Option<Self>, TiaError> {
        let cache_dir = cache_dir.as_ref();
        let path = lock_path(cache_dir);
        let reclaim = with_suffix(&path, ".reclaim");
        let started = Instant::now();
        let timeout = Duration::from_millis(options.timeout_ms);
        fs::create_dir_all(cache_dir).map_err(|error| path_error(cache_dir, error))?;

        while started.elapsed() < timeout {
            let owner = Owner {
                created_at: unix_millis(SystemTime::now()).floor(),
                hostname: hostname().to_owned(),
                pid: f64::from(process::id()),
                token: Uuid::new_v4().to_string(),
            };
            let draft = with_suffix(&path, &format!(".new.{}", owner.token));
            fs::create_dir(&draft).map_err(|error| path_error(&draft, error))?;
            let draft = DirectoryGuard(draft);
            let body = serde_json::to_string(&owner).map_err(io_error)? + "\n";
            let owner_path = draft.0.join("owner.json");
            fs::write(&owner_path, body).map_err(|error| path_error(&owner_path, error))?;
            if fs::rename(&draft.0, &path).is_ok() {
                let held = Self {
                    path,
                    token: owner.token,
                };
                sweep_discarded(cache_dir);
                return Ok(Some(held));
            }
            drop(draft);

            if let Some(stale) = stale_owner(&path, options.stale_lock_ms)
                && let guard @ ReclaimGuard::Held { .. } = try_guard(&reclaim)
            {
                discard_if_owned(&path, stale.as_deref());
                drop(guard);
                continue;
            }
            back_off();
        }
        Ok(None)
    }
}

impl Drop for StateLock {
    fn drop(&mut self) {
        let path = with_suffix(&self.path, ".reclaim");
        let started = Instant::now();
        let timeout = Duration::from_millis(RELEASE_GUARD_WAIT_MS);
        let mut guard = try_guard(&path);
        while matches!(guard, ReclaimGuard::Busy) && started.elapsed() < timeout {
            back_off();
            guard = try_guard(&path);
        }
        discard_if_owned(&self.path, Some(&self.token));
        drop(guard);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn retiring_a_lock_keeps_a_competitor_published_during_cleanup() {
        let cache = tempfile::tempdir().unwrap();
        let first = StateLock::acquire(cache.path(), LockOptions::default())
            .unwrap()
            .unwrap();
        let mut competitor = None;
        retire_if_owned(&first.path, Some(&first.token), |retired| {
            fs::remove_file(retired.join("owner.json")).unwrap();
            competitor = StateLock::acquire(cache.path(), LockOptions::default()).unwrap();
            let _ = fs::remove_dir_all(retired);
        });
        let competitor = competitor.unwrap();
        drop(first);
        assert_eq!(
            read_owner(&competitor.path).unwrap().token,
            competitor.token
        );
        drop(competitor);
        assert_eq!(fs::read_dir(cache.path()).unwrap().count(), 0);
    }
}
