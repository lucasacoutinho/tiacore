use std::cmp::Ordering::{self, Equal, Greater, Less};

#[derive(Clone, Copy)]
struct Version<'a> {
    core: [u64; 3],
    prerelease: Option<&'a str>,
}

fn parse(text: &str) -> Option<Version<'_>> {
    let text = text.strip_prefix('v').unwrap_or(text);
    let (version, _) = text.split_once('+').unwrap_or((text, ""));
    let (core, prerelease) = version
        .split_once('-')
        .map_or((version, None), |(core, tag)| (core, Some(tag)));
    let mut components = [0; 3];
    for (index, part) in core.split('.').enumerate() {
        if part.is_empty() || !part.bytes().all(|byte| byte.is_ascii_digit()) {
            return None;
        }
        *components.get_mut(index)? = part.parse().ok()?;
    }
    Some(Version {
        core: components,
        prerelease,
    })
}

fn identifier(left: &str, right: &str) -> Ordering {
    let numeric =
        |value: &str| !value.is_empty() && value.bytes().all(|byte| byte.is_ascii_digit());
    match (numeric(left), numeric(right)) {
        (true, true) => {
            let left = left.trim_start_matches('0');
            let right = right.trim_start_matches('0');
            left.len().cmp(&right.len()).then_with(|| left.cmp(right))
        }
        (true, false) => Less,
        (false, true) => Greater,
        (false, false) => left.encode_utf16().cmp(right.encode_utf16()),
    }
}

fn compare(left: Version<'_>, right: Version<'_>) -> Ordering {
    left.core
        .cmp(&right.core)
        .then_with(|| match (left.prerelease, right.prerelease) {
            (None, None) => Equal,
            (Some(_), None) => Less,
            (None, Some(_)) => Greater,
            (Some(left), Some(right)) => {
                let mut left = left.split('.');
                let mut right = right.split('.');
                loop {
                    match (left.next(), right.next()) {
                        (Some(left), Some(right)) => {
                            let order = identifier(left, right);
                            if order != Equal {
                                return order;
                            }
                        }
                        (Some(_), None) => return Greater,
                        (None, Some(_)) => return Less,
                        (None, None) => return Equal,
                    }
                }
            }
        })
}

fn below(version: Version<'_>, bound: Version<'_>) -> bool {
    (bound.prerelease.is_some() || version.core != bound.core) && compare(version, bound) == Less
}

fn comparator(version: Version<'_>, text: &str) -> Option<bool> {
    let (operator, target) = [">=", "<=", ">", "<", "=", "^", "~"]
        .iter()
        .find_map(|op| text.strip_prefix(op).map(|target| (*op, target)))
        .unwrap_or(("=", text));
    let target = parse(target)?;
    let order = compare(version, target);
    Some(match operator {
        ">=" => order != Less,
        ">" => order == Greater,
        "<=" => order != Greater,
        "<" => below(version, target),
        "^" | "~" => {
            let [major, minor, patch] = target.core;
            let core = match (operator, major, minor) {
                ("~", _, _) => [major, minor.checked_add(1)?, 0],
                (_, 0, 0) => [0, 0, patch.checked_add(1)?],
                (_, 0, _) => [0, minor.checked_add(1)?, 0],
                _ => [major.checked_add(1)?, 0, 0],
            };
            order != Less
                && below(
                    version,
                    Version {
                        core,
                        prerelease: None,
                    },
                )
        }
        _ => order == Equal,
    })
}

pub(crate) fn satisfies(version: &str, range: &str) -> Option<bool> {
    let version = parse(version)?;
    let mut unknown = false;
    for alternative in range.split("||") {
        let mut all = !alternative.trim().is_empty();
        unknown |= !all;
        for item in alternative.split_whitespace() {
            let result = comparator(version, item);
            unknown |= result.is_none();
            all &= result == Some(true);
        }
        if all {
            return Some(true);
        }
    }
    (!unknown).then_some(false)
}

#[cfg(test)]
mod tests {
    use super::satisfies;

    #[test]
    fn migrated_semver_vectors() {
        for (version, range, expected) in [
            ("22.12.0", "^22.12.0 || >=24.0.0", Some(true)),
            ("22.11.9", "^22.12.0 || >=24.0.0", Some(false)),
            ("23.0.0", "^22.12.0 || >=24.0.0", Some(false)),
            ("24.0.0", "^22.12.0 || >=24.0.0", Some(true)),
            ("v26.7.0", "^22.12.0 || >=24.0.0", Some(true)),
            ("4.1.0", ">=4.1.0 <6.0.0", Some(true)),
            ("5.0.5", ">=4.1.0 <6.0.0", Some(true)),
            ("6.0.0", ">=4.1.0 <6.0.0", Some(false)),
            ("4.0.9", ">=4.1.0 <6.0.0", Some(false)),
            ("1.64.1", ">=1.46.0 <2.0.0", Some(true)),
            ("5.0.0-beta.1", ">=4.1.0 <6.0.0", Some(true)),
            ("1.2.9", "~1.2.3", Some(true)),
            ("1.3.0", "~1.2.3", Some(false)),
            ("0.2.9", "^0.2.3", Some(true)),
            ("0.3.0", "^0.2.3", Some(false)),
            ("0.0.4", "^0.0.3", Some(false)),
            ("1.2.3", "1.2.3", Some(true)),
            ("1.2.4", "=1.2.3", Some(false)),
            ("1.2.3", "<=1.2.3", Some(true)),
            ("1.2.3", ">1.2.3", Some(false)),
            ("4.1.0-beta.1", ">=4.1.0", Some(false)),
            ("4.1.0", ">=4.1.0-beta.1", Some(true)),
            ("4.1.0-beta.2", ">=4.1.0-beta.1", Some(true)),
            ("4.1.0-beta.1", ">=4.1.0-beta.2", Some(false)),
            ("4.1.0-beta.10", ">=4.1.0-beta.9", Some(true)),
            ("4.1.0-1", ">=4.1.0-alpha", Some(false)),
            ("4.1.0-alpha.1", ">4.1.0-alpha", Some(true)),
            ("4.1.0+build.5", ">=4.1.0 <6.0.0", Some(true)),
            ("4.1.0-rc.1+build.5", ">=4.1.0", Some(false)),
            ("4.0.0-beta.1", "^3.0.0", Some(false)),
            ("3.9.0-beta.1", "^3.0.0", Some(true)),
            ("1.3.0-rc.1", "~1.2.3", Some(false)),
            ("6.0.0-beta.1", ">=4.1.0 <6.0.0", Some(false)),
            ("6.0.0-beta.1", "<6.0.0-rc.1", Some(true)),
            ("v24.0.0-rc.1", "^22.12.0 || >=24.0.0", Some(false)),
            ("not-a-version", ">=1.0.0", None),
            ("1.0.0", ">=1.x", None),
            ("1.0.0", "latest", None),
        ] {
            assert_eq!(satisfies(version, range), expected, "{version} vs {range}");
        }
    }

    #[test]
    fn comparisons_match_the_supported_peer_ranges() {
        for (version, range, expected) in [
            ("22.12.0", "^22.12.0 || >=24.0.0", Some(true)),
            ("22.11.9", "^22.12.0 || >=24.0.0", Some(false)),
            ("23.0.0", "^22.12.0 || >=24.0.0", Some(false)),
            ("v26.7.0", "^22.12.0 || >=24.0.0", Some(true)),
            ("v24.0.0-rc.1", "^22.12.0 || >=24.0.0", Some(false)),
            ("5.0.0-beta.1", ">=4.1.0 <6.0.0", Some(true)),
            ("6.0.0-beta.1", ">=4.1.0 <6.0.0", Some(false)),
            ("6.0.0-beta.1", "<6.0.0-rc.1", Some(true)),
            ("4.1.0-beta.10", ">=4.1.0-beta.9", Some(true)),
            ("4.1.0+build.5", "=4.1.0", Some(true)),
            ("4.1.0-1", ">=4.1.0-alpha", Some(false)),
            ("4.1.0-alpha.1", ">4.1.0-alpha", Some(true)),
            ("1.2.9", "~1.2.3", Some(true)),
            ("1.3.0-rc.1", "~1.2.3", Some(false)),
            ("0.2.9", "^0.2.3", Some(true)),
            ("0.3.0", "^0.2.3", Some(false)),
            ("0.0.4", "^0.0.3", Some(false)),
            ("1.0.0", ">=1.x", None),
            ("1.0.0", "latest || =1.0.0", Some(true)),
            ("unknown", ">=1", None),
        ] {
            assert_eq!(satisfies(version, range), expected, "{version} vs {range}");
        }
    }
}
