use std::{
    fs::{self, File},
    path::{Path, PathBuf},
    sync::{
        atomic::{AtomicUsize, Ordering},
        Barrier,
    },
    thread,
    time::{Duration, Instant, SystemTime, UNIX_EPOCH},
};

use serde_json::json;
use tempfile::tempdir;
use tiacore_store::lock::{lock_path, LockOptions, StateLock};

fn acquire(cache: &Path, timeout_ms: u64, stale_lock_ms: u64) -> Option<StateLock> {
    StateLock::acquire(
        cache,
        LockOptions {
            timeout_ms,
            stale_lock_ms,
        },
    )
    .unwrap()
}

fn create_lock(cache: &Path, body: &str) -> PathBuf {
    let path = lock_path(cache);
    fs::create_dir(&path).unwrap();
    fs::write(path.join("owner.json"), body).unwrap();
    path
}

fn millis() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap()
        .as_millis()
        .try_into()
        .unwrap()
}

#[test]
fn waits_with_mutual_exclusion_and_times_out_against_a_live_writer() {
    let dir = tempdir().unwrap();
    let cache = dir.path();
    let held = acquire(cache, 1000, 120_000).unwrap();
    assert!(acquire(cache, 1, 120_000).is_none());
    let gate = Barrier::new(7);
    let active = AtomicUsize::new(0);
    let entries = AtomicUsize::new(0);
    thread::scope(|scope| {
        for _ in 0..6 {
            scope.spawn(|| {
                gate.wait();
                let _lock = acquire(cache, 3000, 120_000).unwrap();
                assert_eq!(active.fetch_add(1, Ordering::SeqCst), 0);
                entries.fetch_add(1, Ordering::SeqCst);
                thread::sleep(Duration::from_millis(8));
                assert_eq!(active.fetch_sub(1, Ordering::SeqCst), 1);
            });
        }
        gate.wait();
        drop(held);
    });
    assert_eq!(entries.load(Ordering::SeqCst), 6);
    assert_eq!(fs::read_dir(cache).unwrap().count(), 0);
}

#[test]
fn releases_on_unwind_and_leaves_a_replacement_owner_alone() {
    let dir = tempdir().unwrap();
    let cache = dir.path();
    let result = std::panic::catch_unwind(|| {
        let _lock = acquire(cache, 1000, 120_000).unwrap();
        panic!("simulate a panicked writer");
    });
    assert!(result.is_err());
    assert!(!lock_path(cache).exists());

    let lock = acquire(cache, 1000, 120_000).unwrap();
    let replacement =
        json!({"createdAt": millis(), "hostname": "remote", "pid": 1, "token": "replacement"});
    let owner = lock_path(cache).join("owner.json");
    fs::write(&owner, replacement.to_string()).unwrap();
    drop(lock);
    assert_eq!(fs::read_to_string(owner).unwrap(), replacement.to_string());
}

#[test]
fn release_returns_promptly_when_the_cache_directory_disappears() {
    let dir = tempdir().unwrap();
    let cache = dir.path().join("cache");
    fs::create_dir(&cache).unwrap();
    let lock = acquire(&cache, 1000, 120_000).unwrap();
    fs::remove_dir_all(&cache).unwrap();
    let started = Instant::now();
    drop(lock);
    assert!(started.elapsed() < Duration::from_secs(1));
}

#[cfg(target_os = "linux")]
#[test]
fn reclaims_a_dead_local_pid_at_once_even_with_a_crashed_guard() {
    let dir = tempdir().unwrap();
    let cache = dir.path();
    let hostname = fs::read_to_string("/proc/sys/kernel/hostname").unwrap();
    assert!(!Path::new("/proc/2147483647").exists());
    create_lock(
        cache,
        &json!({
            "createdAt": millis(), "hostname": hostname.trim_end(),
            "pid": 2_147_483_647, "token": "dead"
        })
        .to_string(),
    );
    let guard = cache.join("state.lock.reclaim");
    fs::create_dir(&guard).unwrap();
    File::open(&guard)
        .unwrap()
        .set_modified(SystemTime::now() - Duration::from_secs(6))
        .unwrap();
    let _lock = acquire(cache, 1000, 120_000).unwrap();
    assert!(!guard.exists());
    assert_ne!(
        fs::read_to_string(lock_path(cache).join("owner.json")).unwrap(),
        "dead"
    );
}

#[cfg(unix)]
#[test]
fn reclaims_aged_remote_and_unreadable_owners_using_the_right_clock() {
    let dir = tempdir().unwrap();
    let cache = dir.path();
    let old = SystemTime::now() - Duration::from_secs(60);
    let remote =
        json!({"createdAt": millis() - 60_000, "hostname": "remote", "pid": 1, "token": "remote"});
    create_lock(cache, &remote.to_string());
    drop(acquire(cache, 1000, 10_000).unwrap());
    for bad in [
        "garbage",
        r#"{"createdAt":1e999,"hostname":"remote","pid":1,"token":"x"}"#,
        r#"{"createdAt":9999999999999,"hostname":"remote","pid":0,"token":"x"}"#,
        r#"{"createdAt":9999999999999,"hostname":"remote","pid":-1,"token":"x"}"#,
    ] {
        let path = create_lock(cache, bad);
        assert!(acquire(cache, 20, 10_000).is_none());
        File::open(&path).unwrap().set_modified(old).unwrap();
        drop(acquire(cache, 1000, 10_000).unwrap());
        assert!(!path.exists());
    }
}

#[test]
fn sweeps_renamed_aside_locks_on_acquire() {
    let dir = tempdir().unwrap();
    let cache = dir.path();
    let trash = cache.join("state.lock.releasing.crashed");
    fs::create_dir(&trash).unwrap();
    fs::write(trash.join("owner.json"), "{}").unwrap();
    let _lock = acquire(cache, 1000, 120_000).unwrap();
    assert!(!trash.exists());
}
