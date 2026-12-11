//! Lexical Node-style paths, including Windows paths on a POSIX host.

pub fn slash(path: &str) -> String {
    path.replace('\\', "/")
}

/// Removes the Windows verbatim extended-length prefix (`\\?\` or `//?/`) when
/// it wraps a drive letter or UNC share, keeping ordinary POSIX paths intact.
pub fn strip_verbatim(path: &str) -> String {
    if let Some(rest) = path
        .strip_prefix(r"\\?\UNC\")
        .or_else(|| path.strip_prefix(r"\\?\unc\"))
    {
        return format!(r"\\{rest}");
    }
    if let Some(rest) = path
        .strip_prefix("//?/UNC/")
        .or_else(|| path.strip_prefix("//?/unc/"))
    {
        return format!("//{rest}");
    }
    if let Some(rest) = path
        .strip_prefix(r"\\?\")
        .or_else(|| path.strip_prefix("//?/"))
        && matches!(rest.as_bytes(), [letter, b':', ..] if letter.is_ascii_alphabetic())
    {
        return rest.to_owned();
    }
    path.to_owned()
}

fn windows_path(value: &str) -> bool {
    let stripped = strip_verbatim(value);
    let bytes = stripped.as_bytes();
    matches!(bytes, [letter, b':', b'/' | b'\\', ..] if letter.is_ascii_alphabetic())
        || unc(&slash(&stripped)).is_some()
}

fn unc(path: &str) -> Option<(&str, &str, &str)> {
    let (server, remainder) = path.strip_prefix("//")?.split_once('/')?;
    let (share, rest) = remainder.split_once('/').unwrap_or((remainder, ""));
    (!server.is_empty() && !share.is_empty()).then_some((server, share, rest))
}

fn windows(paths: &[&str]) -> bool {
    paths.iter().any(|path| windows_path(path))
        || (cfg!(windows) && !paths.iter().any(|path| path.starts_with('/')))
}

#[derive(Default)]
struct Parsed<'a> {
    device: String,
    rooted: bool,
    tail: &'a str,
}

fn parse(path: &str, win: bool) -> Parsed<'_> {
    if win {
        if let Some((server, share, tail)) = unc(path) {
            return Parsed {
                device: format!("//{server}/{share}"),
                rooted: true,
                tail,
            };
        }
        if matches!(path.as_bytes(), [letter, b':', ..] if letter.is_ascii_alphabetic()) {
            return Parsed {
                device: path[..2].to_owned(),
                rooted: path[2..].starts_with('/'),
                tail: &path[2..],
            };
        }
    }
    Parsed {
        device: String::new(),
        rooted: path.starts_with('/'),
        tail: path,
    }
}

fn segments(path: &str, rooted: bool) -> Vec<&str> {
    let mut parts = Vec::new();
    for part in path.split('/') {
        match part {
            "" | "." => {}
            ".." if parts.last().is_some_and(|last| *last != "..") => {
                parts.pop();
            }
            ".." if rooted => {}
            other => parts.push(other),
        }
    }
    parts
}

fn clean(path: &str, win: bool, trailing: bool) -> String {
    let parsed = parse(path, win);
    let tail = segments(parsed.tail, parsed.rooted).join("/");
    let tail = if tail.is_empty() && !parsed.rooted {
        "."
    } else {
        &tail
    };
    let mut output = format!(
        "{}{}{tail}",
        parsed.device,
        if parsed.rooted { "/" } else { "" }
    );
    if trailing && path.ends_with('/') && !output.ends_with('/') {
        output.push('/');
    }
    if win {
        output.replace('/', "\\")
    } else {
        output
    }
}

fn resolve_with(root: &str, path: &str, win: bool) -> String {
    let cwd = std::env::current_dir().unwrap_or_else(|_| "/".into());
    let cwd = cwd.to_string_lossy();
    let normalize = |value: &str| {
        if win {
            slash(&strip_verbatim(value))
        } else {
            value.to_owned()
        }
    };
    let (cwd, root, path) = (normalize(&cwd), normalize(root), normalize(path));
    let mut device = String::new();
    let mut tail = String::new();
    let mut rooted = false;
    for input in [&path, &root, &cwd] {
        let parsed = parse(input, win);
        if !parsed.device.is_empty() {
            if !device.is_empty() && !device.eq_ignore_ascii_case(&parsed.device) {
                continue;
            }
            if device.is_empty() {
                device = parsed.device;
            }
        }
        if !rooted {
            tail = format!("{}/{tail}", parsed.tail);
            rooted = parsed.rooted;
        }
        if rooted && (!win || !device.is_empty()) {
            break;
        }
    }
    clean(
        &format!("{device}/{}", tail.trim_start_matches('/')),
        win,
        false,
    )
}

pub fn resolve_path(root: &str, path: &str) -> String {
    resolve_with(root, path, windows(&[root, path]))
}

pub fn resolve_cache_dir(root: &str, cache_dir: &str) -> String {
    let win = windows(&[root, cache_dir]);
    let path = if win {
        slash(cache_dir)
    } else {
        cache_dir.to_owned()
    };
    if parse(&path, win).rooted {
        clean(&path, win, true)
    } else {
        resolve_with(root, cache_dir, win)
    }
}

fn relative(root: &str, path: &str, win: bool) -> Option<String> {
    let root = resolve_with("", root, win);
    let path = resolve_with("", path, win);
    let root = if win { slash(&root) } else { root };
    let path = if win { slash(&path) } else { path };
    let (root, path) = (parse(&root, win), parse(&path, win));
    if !root.device.eq_ignore_ascii_case(&path.device) {
        return None;
    }
    let from = segments(root.tail, true);
    let to = segments(path.tail, true);
    let common = from
        .iter()
        .zip(&to)
        .take_while(|(left, right)| {
            if win {
                left.to_lowercase() == right.to_lowercase()
            } else {
                left == right
            }
        })
        .count();
    let parents = [".."].repeat(from.len() - common);
    let tail = &to[common..];
    Some([parents.as_slice(), tail].concat().join("/"))
}

pub fn relative_path(root: &str, path: &str) -> Option<String> {
    relative(root, path, windows(&[root, path])).map(|value| slash(&value))
}

fn contained(value: &str) -> bool {
    value != ".." && !value.starts_with("../")
}

pub fn project_relative(root: &str, path: &str) -> Option<String> {
    relative_path(root, path).filter(|value| contained(value) && !value.starts_with('/'))
}

pub fn project_file(root: &str, path: &str) -> Option<String> {
    project_relative(root, path).filter(|value| !value.is_empty())
}

pub fn is_inside(parent: &str, child: &str) -> bool {
    relative(parent, child, windows(&[parent, child])).is_some_and(|value| contained(&value))
}

pub fn tracked_file(root: &str, path: &str, repository_root: &str) -> Option<String> {
    if !is_inside(repository_root, path) {
        return None;
    }
    let win = windows(&[root, path, repository_root]);
    if relative(repository_root, path, win)?.is_empty() {
        return None;
    }
    let file = slash(&relative(root, path, win)?);
    (!file.is_empty() && !file.split('/').all(|part| part == "..")).then_some(file)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn windows_verbatim_prefixes_match_standard_drive_and_unc_paths() {
        assert_eq!(
            relative_path(
                r"\\?\C:\Users\runneradmin\AppData\Local\Temp\proj",
                "C:/Users/runneradmin/AppData/Local/Temp/proj/src/out.txt",
            ),
            Some("src/out.txt".into()),
        );
        assert_eq!(
            relative_path(
                r"\\?\UNC\server\share\proj",
                r"\\server\share\proj\src\a.ts",
            ),
            Some("src/a.ts".into()),
        );
    }
}
