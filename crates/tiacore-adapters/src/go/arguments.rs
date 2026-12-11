use std::collections::BTreeMap;

use serde::Deserialize;

use super::Options;

#[derive(Default)]
pub(super) struct Arguments<'a> {
    pub list_flags: Vec<&'a str>,
    pub build_inputs: BTreeMap<&'a str, &'a str>,
    pub partial: bool,
    package_position: usize,
}

#[derive(Clone, Copy)]
enum Flag {
    BuildValue,
    BuildBool,
    TestValue,
    TestBool,
    PartialValue,
    PartialBool,
}

impl Flag {
    fn lookup(name: &str) -> Option<Self> {
        use Flag::*;
        Some(match name {
            "asmflags" | "buildmode" | "compiler" | "gccgoflags" | "gcflags" | "installsuffix"
            | "ldflags" | "mod" | "modfile" | "overlay" | "p" | "pgo" | "pkgdir" | "tags"
            | "toolexec" => BuildValue,
            "a" | "asan" | "buildvcs" | "linkshared" | "modcacherw" | "msan" | "race"
            | "trimpath" => BuildBool,
            "benchtime"
            | "blockprofile"
            | "blockprofilerate"
            | "count"
            | "covermode"
            | "coverpkg"
            | "coverprofile"
            | "cpu"
            | "cpuprofile"
            | "fuzztime"
            | "fuzzminimizetime"
            | "memprofile"
            | "memprofilerate"
            | "mutexprofile"
            | "mutexprofilefraction"
            | "o"
            | "outputdir"
            | "parallel"
            | "shuffle"
            | "timeout"
            | "trace"
            | "vet" => TestValue,
            "artifacts" | "benchmem" | "cover" | "failfast" | "fullpath" | "json" | "v"
            | "work" | "x" => TestBool,
            "bench" | "exec" | "fuzz" | "list" | "run" | "skip" => PartialValue,
            "c" | "i" | "n" | "short" => PartialBool,
            _ => return None,
        })
    }
}

// GOFLAGS accepts whitespace-delimited words with optional quotes around a whole word.
// Values with a space use single or double quotes, with no backslash escaping.
fn goflags_words(mut input: &str) -> impl Iterator<Item = &str> {
    std::iter::from_fn(move || {
        input = input.trim_start_matches([' ', '\t', '\n', '\r']);
        if input.is_empty() {
            return None;
        }
        if let Some(quote) = input
            .as_bytes()
            .first()
            .filter(|b| matches!(b, b'\'' | b'"'))
            && let Some(end) = input[1..].find(char::from(*quote))
        {
            let (word, rest) = input[1..].split_at(end);
            input = &rest[1..];
            return Some(word);
        }
        let end = input.find([' ', '\t', '\n', '\r']).unwrap_or(input.len());
        let (word, rest) = input.split_at(end);
        input = rest;
        Some(word)
    })
}

#[derive(Deserialize)]
pub(super) struct GoEnvironment {
    #[serde(rename = "GOFLAGS", default)]
    pub flags: String,
    #[serde(rename = "GOWORK", default)]
    pub workspace: String,
}

impl<'a> Arguments<'a> {
    pub fn new(options: &'a Options, goflags: &'a str) -> Self {
        use Flag::*;
        let mut result = Self::default();
        for word in goflags_words(goflags) {
            if let Some((name, value)) = flag_parts(word) {
                result.partial |= is_partial(name, value);
                result.track_build_input(name, value);
            }
        }
        let args = &options.test_arguments;
        result.package_position = args.len();
        let mut index = 0;
        while let Some(arg) = args.get(index) {
            let Some((name, inline)) = flag_parts(arg) else {
                result.partial = true;
                result.package_position = index;
                break;
            };
            let Some(kind) = Flag::lookup(name) else {
                result.partial = true;
                result.package_position = index;
                break;
            };
            let start = index;
            index += 1;
            let value = match kind {
                BuildValue | TestValue | PartialValue if inline.is_none() => {
                    let Some(next) = args.get(index) else {
                        result.partial = true;
                        result.package_position = start;
                        break;
                    };
                    index += 1;
                    Some(next.as_str())
                }
                _ => inline,
            };
            result.partial |= is_partial(name, value);
            result.track_build_input(name, value);
            if matches!(kind, BuildBool | BuildValue)
                && !arg.trim_start_matches('-').starts_with("test.")
            {
                result
                    .list_flags
                    .extend(args[start..index].iter().map(String::as_str));
            }
        }
        result
    }

    fn track_build_input(&mut self, name: &'a str, value: Option<&'a str>) {
        if let Some(value) = value
            && matches!(name, "modfile" | "overlay" | "pgo")
        {
            self.build_inputs.insert(name, value);
        }
    }

    pub fn test_command<'b>(
        &self,
        options: &'b Options,
        packages: &'b [String],
    ) -> impl Iterator<Item = &'b str> {
        let (before, after) = options.test_arguments.split_at(self.package_position);
        std::iter::once("test")
            .chain(before.iter().map(String::as_str))
            .chain(packages.iter().map(String::as_str))
            .chain(after.iter().map(String::as_str))
    }
}

fn flag_parts(arg: &str) -> Option<(&str, Option<&str>)> {
    let flag = arg.strip_prefix("--").or_else(|| arg.strip_prefix('-'))?;
    let flag = flag.strip_prefix("test.").unwrap_or(flag);
    let (name, value) = flag
        .split_once('=')
        .map_or((flag, None), |(name, value)| (name, Some(value)));
    Some((name, value))
}

fn is_partial(name: &str, value: Option<&str>) -> bool {
    match Flag::lookup(name) {
        Some(Flag::PartialValue) => true,
        Some(Flag::PartialBool) => {
            !matches!(value, Some("false" | "False" | "FALSE" | "f" | "F" | "0"))
        }
        // The test binary does not execute the suite for a nonpositive count.
        Some(Flag::TestValue) if name == "count" => {
            value.is_none_or(|value| !value.parse::<u64>().is_ok_and(|count| count > 0))
        }
        _ => false,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn forwards_build_flags_and_keeps_packages_before_binary_args() {
        let args = [
            "-run",
            "-race",
            "--tags=feature",
            "-mod",
            "vendor",
            "-asan=false",
            "-overlay",
            "overlay file.json",
            "-args",
            "-msan",
        ];
        let options = Options {
            test_arguments: args.map(str::to_owned).into(),
            ..Options::default()
        };
        let parsed = Arguments::new(&options, r#"'-modfile=custom mod.mod' -count=1"#);
        assert_eq!(
            parsed.list_flags,
            [
                "--tags=feature",
                "-mod",
                "vendor",
                "-asan=false",
                "-overlay",
                "overlay file.json"
            ]
        );
        assert_eq!(parsed.build_inputs["modfile"], "custom mod.mod");
        assert_eq!(parsed.build_inputs["overlay"], "overlay file.json");
        assert!(parsed.partial);
        let packages = ["./...".to_owned()];
        let test: Vec<_> = parsed.test_command(&options, &packages).collect();
        assert_eq!(&test[9..], ["./...", "-args", "-msan"]);
    }

    #[test]
    fn recognizes_partial_flags_and_explicit_false() {
        for flag in [
            "-count=0",
            "-count=-1",
            "-count=0x0",
            "--test.run=X",
            "-short",
            "-c",
            "-n",
            "-bench=.",
            "-list=.",
        ] {
            assert!(Arguments::new(&Options::default(), flag).partial, "{flag}");
            let options = Options {
                test_arguments: vec![flag.into()],
                ..Options::default()
            };
            assert!(Arguments::new(&options, "").partial, "{flag}");
        }
        for flag in ["-count=1", "-short=false", "-json", "-race"] {
            assert!(!Arguments::new(&Options::default(), flag).partial);
        }
    }
}
