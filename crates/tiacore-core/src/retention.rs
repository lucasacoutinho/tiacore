use crate::canonical::cmp_utf16;
use std::collections::HashSet;
use vstd::prelude::*;

pub const MANIFEST_KEY: &str = "manifest.json";
pub const DEFAULT_KEEP_ARCHIVES: u64 = 20;
const DAY_MS: f64 = 86_400_000.0;
const MAX_SAFE_INTEGER: f64 = 9_007_199_254_740_991.0;

/// Takes the first 24 UTF-16 code units of a SHA-256 digest.
pub fn archive_key(sha256: &str) -> String {
    let prefix: Vec<_> = sha256.encode_utf16().take(24).collect();
    format!("tiacore-{}.zip", String::from_utf16_lossy(&prefix))
}

pub fn is_archive_key(name: &str) -> bool {
    name.strip_prefix("tiacore-")
        .and_then(|name| name.strip_suffix(".zip"))
        .is_some_and(|digest| {
            digest.len() == 24
                && digest
                    .bytes()
                    .all(|byte| matches!(byte, b'0'..=b'9' | b'a'..=b'f'))
        })
}

#[derive(Clone, Copy, Debug, Default)]
pub struct RetentionOptions {
    pub keep: Option<f64>,
    pub max_age_days: Option<f64>,
}

#[derive(Clone, Copy, Debug, Default)]
pub enum Retention {
    #[default]
    Default,
    Disabled,
    Options(RetentionOptions),
}

pub fn retention_problem(retention: Retention) -> Option<&'static str> {
    let Retention::Options(options) = retention else {
        return None;
    };
    if options
        .keep
        .is_some_and(|keep| !(1.0..=MAX_SAFE_INTEGER).contains(&keep) || keep.fract() != 0.0)
    {
        return Some("TIA artifact retention keep must be a positive integer");
    }
    if options
        .max_age_days
        .is_some_and(|age| !age.is_finite() || age <= 0.0)
    {
        return Some("TIA artifact retention maxAgeDays must be a positive number");
    }
    None
}

/// Resolves validated options. `Disabled` switches retention off.
pub fn resolve_retention(retention: Retention) -> Option<RetentionPolicy> {
    let options = match retention {
        Retention::Default => RetentionOptions::default(),
        Retention::Disabled => return None,
        Retention::Options(options) => options,
    };
    Some(RetentionPolicy {
        keep: options
            .keep
            .map_or(DEFAULT_KEEP_ARCHIVES, |keep| keep as u64),
        max_age_ms: options.max_age_days.map(|days| days * DAY_MS),
    })
}

#[derive(Clone, Debug, PartialEq)]
pub struct ArchiveFile {
    pub key: String,
    pub modified_ms: f64,
}

verus! {

pub const RETENTION_GRACE_MS: f64 = 600_000.0;

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct RetentionPolicy {
    pub keep: u64,
    pub max_age_ms: Option<f64>,
}

#[cfg(verus_keep_ghost)]
use vstd::std_specs::{cmp::{le_ensures, lt_ensures}, ops::sub_ensures};

#[derive(Clone, Copy)]
struct Candidate {
    modified_ms: f64,
    shielded: bool,
}

#[allow(clippy::manual_map)]
fn prune_indices(archives: &[Candidate], policy: RetentionPolicy, now_ms: f64) -> (indices: Vec<usize>)
    ensures forall |i: int| 0 <= i < indices@.len() ==> {
        let rank = #[trigger] indices@[i];
        &&& rank < archives@.len()
        &&& !archives@[rank as int].shielded
        &&& exists |cutoff: f64| sub_ensures(now_ms, RETENTION_GRACE_MS, cutoff)
            && le_ensures(archives@[rank as int].modified_ms, cutoff, true)
        &&& rank >= policy.keep || (policy.max_age_ms is Some &&
            exists |cutoff: f64| sub_ensures(now_ms, policy.max_age_ms->0, cutoff)
                && lt_ensures(archives@[rank as int].modified_ms, cutoff, true))
    },
{
    let grace_start = now_ms - RETENTION_GRACE_MS;
    let too_old = match policy.max_age_ms {
        Some(max_age_ms) => Some(now_ms - max_age_ms),
        None => None,
    };
    let mut indices = Vec::new();
    let mut rank = 0;
    while rank < archives.len()
        invariant
            rank <= archives@.len(),
            sub_ensures(now_ms, RETENTION_GRACE_MS, grace_start),
            too_old is Some ==> policy.max_age_ms is Some
                && sub_ensures(now_ms, policy.max_age_ms->0, too_old->0),
            forall |i: int| 0 <= i < indices@.len() ==> {
                let index = #[trigger] indices@[i];
                &&& index < rank
                &&& !archives@[index as int].shielded
                &&& le_ensures(archives@[index as int].modified_ms, grace_start, true)
                &&& index >= policy.keep || (too_old is Some
                    && lt_ensures(archives@[index as int].modified_ms, too_old->0, true))
            },
        decreases archives.len() - rank,
    {
        let archive = archives[rank];
        let exceeds_limit = rank as u64 >= policy.keep || match too_old {
            Some(cutoff) => archive.modified_ms < cutoff,
            None => false,
        };
        if exceeds_limit && archive.modified_ms <= grace_start && !archive.shielded {
            indices.push(rank);
        }
        rank += 1;
    }
    indices
}

} // verus!

/// Returns the eligible archives newest first, with UTF-16 keys breaking ties.
pub fn prune_candidates<'a>(
    archives: &'a [ArchiveFile],
    policy: RetentionPolicy,
    now_ms: f64,
    shielded: &HashSet<String>,
) -> Vec<&'a ArchiveFile> {
    let mut newest_first: Vec<_> = archives.iter().collect();
    newest_first.sort_by(|left, right| {
        match (left.modified_ms.is_nan(), right.modified_ms.is_nan()) {
            (true, false) => std::cmp::Ordering::Greater,
            (false, true) => std::cmp::Ordering::Less,
            _ => right
                .modified_ms
                .partial_cmp(&left.modified_ms)
                .filter(|ordering| !ordering.is_eq())
                .unwrap_or_else(|| cmp_utf16(&left.key, &right.key)),
        }
    });
    let indexed: Vec<_> = newest_first
        .iter()
        .map(|archive| Candidate {
            modified_ms: archive.modified_ms,
            shielded: shielded.contains(&archive.key),
        })
        .collect();
    prune_indices(&indexed, policy, now_ms)
        .into_iter()
        .map(|i| newest_first[i])
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn validates_archive_names_and_options() {
        let key = archive_key("0123456789abcdef0123456789abcdef");
        assert_eq!(key, "tiacore-0123456789abcdef01234567.zip");
        assert!(is_archive_key(&key));
        assert!(!is_archive_key(&key.to_uppercase()));
        assert!(resolve_retention(Retention::Disabled).is_none());
        assert_eq!(
            resolve_retention(Retention::Default).unwrap().keep,
            DEFAULT_KEEP_ARCHIVES
        );
        let invalid = Retention::Options(RetentionOptions {
            keep: Some(1.5),
            max_age_days: Some(f64::NAN),
        });
        assert_eq!(
            retention_problem(invalid),
            Some("TIA artifact retention keep must be a positive integer")
        );
    }

    #[test]
    fn honors_grace_shields_and_utf16_tie_breaks() {
        let archives = [
            ("protected", 0.0),
            ("\u{e000}", 400_000.0),
            ("😀", 400_000.0),
            ("inside", 400_001.0),
            ("future", 1_000_001.0),
            ("old", -1.0),
        ]
        .map(|(key, modified_ms)| ArchiveFile {
            key: key.into(),
            modified_ms,
        });
        let policy = RetentionPolicy {
            keep: 1,
            max_age_ms: Some(300_000.0),
        };
        let candidates =
            prune_candidates(&archives, policy, 1_000_000.0, &["protected".into()].into());
        assert_eq!(
            candidates
                .into_iter()
                .map(|file| file.key.as_str())
                .collect::<Vec<_>>(),
            ["😀", "\u{e000}", "old"]
        );
    }
}
