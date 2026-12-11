use std::path::Path;

#[derive(Default)]
pub(super) struct Arguments<'a> {
    pub metadata: Vec<&'a str>,
    pub target_dir: Option<&'a Path>,
    pub partial: bool,
}

impl<'a> Arguments<'a> {
    // Unknown options may restrict execution. Forward them unchanged, but do
    // not let the invocation establish a baseline for the entire workspace.
    pub fn parse(args: &'a [String]) -> Self {
        let mut parsed = Self::default();
        let mut args = args.iter().map(String::as_str);
        while let Some(arg) = args.next() {
            if arg == "--" {
                parsed.partial |= partial_harness(args);
                break;
            }
            let (flag, inline) = parts(arg);
            match flag {
                "--all-features"
                | "--no-default-features"
                | "--locked"
                | "--offline"
                | "--frozen" => parsed.metadata.push(arg),
                "--features" | "-F" | "--config" | "--target-dir" | "--color" | "--profile"
                | "--target" | "--jobs" | "-j" | "--message-format" => {
                    let Some(value) = inline.or_else(|| args.next()) else {
                        parsed.partial = true;
                        break;
                    };
                    match flag {
                        "--target-dir" => parsed.target_dir = Some(Path::new(value)),
                        "--features" | "-F" | "--config" => parsed.metadata.extend([flag, value]),
                        _ => {}
                    }
                }
                "--release"
                | "-r"
                | "--no-fail-fast"
                | "--quiet"
                | "-q"
                | "--verbose"
                | "-v"
                | "-vv"
                | "--timings"
                | "--ignore-rust-version" => {}
                _ if arg.starts_with("-F") => parsed.metadata.push(arg),
                _ if arg.starts_with("-j") => {}
                _ => parsed.partial = true,
            }
        }
        parsed
    }
}

fn parts(arg: &str) -> (&str, Option<&str>) {
    arg.split_once('=')
        .map_or((arg, None), |(key, value)| (key, Some(value)))
}

fn partial_harness<'a>(mut args: impl Iterator<Item = &'a str>) -> bool {
    while let Some(arg) = args.next() {
        let (flag, inline) = parts(arg);
        match flag {
            "--nocapture" | "--no-capture" | "--show-output" | "--quiet" | "-q" => {}
            "--test-threads" | "--color" | "--format" => {
                if inline.or_else(|| args.next()).is_none() {
                    return true;
                }
            }
            _ => return true,
        }
    }
    false
}

#[cfg(test)]
mod tests {
    use super::*;

    fn partial(args: &[&str]) -> bool {
        Arguments::parse(&args.iter().map(|s| (*s).to_owned()).collect::<Vec<_>>()).partial
    }

    #[test]
    fn filters_and_nonexecuting_modes_are_partial() {
        for args in [
            &["only_this_test"][..],
            &["--test", "integration"],
            &["--test=integration"],
            &["--lib"],
            &["--doc"],
            &["-p", "one"],
            &["--bins"],
            &["--exclude=one"],
            &["--no-run"],
            &["--", "--ignored"],
            &["--", "--list"],
            &["--", "--skip", "slow"],
            &["--", "--nocapture", "one"],
            &["--", "--test-threads=1", "one"],
            &["--", "--", "one"],
            &["--future-flag"],
        ] {
            assert!(partial(args), "{args:?}");
        }
    }

    #[test]
    fn separates_cargo_build_options_from_harness_options() {
        let args = [
            "--locked",
            "--features=one,two",
            "-F",
            "three",
            "-j2",
            "--release",
            "--target-dir",
            "out",
            "--",
            "--nocapture",
            "--test-threads",
            "2",
        ]
        .map(str::to_owned);
        let parsed = Arguments::parse(&args);
        assert!(!parsed.partial);
        assert_eq!(
            parsed.metadata,
            ["--locked", "--features", "one,two", "-F", "three"]
        );
        assert_eq!(parsed.target_dir, Some(Path::new("out")));
        assert!(!partial(&["--"]));
        assert!(partial(&["--", "--features", "x"]));
    }
}
