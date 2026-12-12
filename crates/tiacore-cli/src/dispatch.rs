use std::collections::BTreeMap;
use std::fmt::Write as _;

use crate::{
    io::{invalid, io_error},
    CliIo, VERSION,
};
use tiacore_wire::TiaError;

#[derive(Clone, Copy, PartialEq)]
enum Kind {
    String,
    Boolean,
    Integer,
    Number,
}

impl Kind {
    fn label(self) -> &'static str {
        match self {
            Self::String => "string",
            Self::Boolean => "boolean",
            Self::Integer => "integer",
            Self::Number => "number",
        }
    }
}

#[derive(Clone, Copy)]
struct Flag {
    name: &'static str,
    kind: Kind,
    description: &'static str,
    required: bool,
    repeat: bool,
}

const fn flag(name: &'static str, kind: Kind, description: &'static str) -> Flag {
    Flag {
        name,
        kind,
        description,
        required: false,
        repeat: false,
    }
}

impl Flag {
    const fn required(mut self) -> Self {
        self.required = true;
        self
    }

    const fn repeated(mut self) -> Self {
        self.repeat = true;
        self
    }
}

use Kind::{Boolean, Integer, Number, String as Text};

const GRAPH: Flag = flag("graph", Text, "impact graph JSON").required();
const OUTPUT: Flag = flag("output", Text, "write JSON to a file or -");
const PLAN: &[Flag] = &[
    flag("catalog", Text, "suite catalog JSON").required(),
    flag("changes", Text, "changed paths JSON").required(),
    flag(
        "environment-fingerprint",
        Text,
        "current runner environment fingerprint",
    )
    .required(),
    flag("fingerprint", Text, "current project fingerprint").required(),
    flag("force-full", Boolean, "force a full plan"),
    flag("graph", Text, "prior impact graph JSON"),
    OUTPUT,
    flag("policy", Text, "execution policy JSON"),
];
const MERGE: &[Flag] = &[
    flag("graph", Text, "graph JSON; repeat for every input")
        .required()
        .repeated(),
    OUTPUT,
];
const ARTIFACT: &[Flag] = &[
    flag("artifact-id", Text, "artifact identifier").required(),
    flag("base-url", Text, "public base URL for output files"),
    flag("cache-dir", Text, "graph cache directory"),
    flag("group", Text, "partition group identifier"),
    flag(
        "keep",
        Integer,
        "newest archives kept in the output directory",
    ),
    flag(
        "max-age-days",
        Number,
        "also prune archives older than this many days",
    ),
    flag("output-dir", Text, "artifact output directory"),
    flag("parent", Text, "parent artifact ID; repeat as needed").repeated(),
    flag("producer", Text, "producing system name"),
    flag(
        "prune",
        Boolean,
        "prune old archives from the output directory; --no-prune keeps them all",
    ),
    flag(
        "receipt",
        Text,
        "write the publication receipt to a file or -",
    ),
    flag(
        "require-coverage",
        Boolean,
        "require complete coverage for promotion",
    ),
    flag("root", Text, "repository root"),
    flag("run-id", Text, "producing run identifier").required(),
    flag("runner", Text, "runner namespace in the archive"),
    flag(
        "signing-key-env",
        Text,
        "environment variable containing an Ed25519 private key (PEM, or base64 DER)",
    ),
    flag("signing-key-id", Text, "trusted signing key identifier").required(),
    flag("trust-expires-in", Text, "attestation lifetime in seconds"),
];
const GLOBAL_FLAGS: &str = "GLOBAL FLAGS\n  --help, -h                                                          Show help information\n  --version, -v                                                       Show version information\n  --wizard                                                            Start wizard mode for a command\n  --completions <bash|zsh|fish|powershell|sh|pwsh>                    Print shell completion script (choices: bash, zsh, fish, powershell, sh, pwsh)\n  --log-level <all|trace|debug|info|warn|warning|error|fatal|none>    Sets the minimum log level (choices: all, trace, debug, info, warn, warning, error, fatal, none)\n";
const VERIFY_ARGUMENT: &str =
    "test command and its arguments; put it after `--` when it has options";
const IGNORE_CHANGE: Flag = flag(
    "ignore-change",
    Text,
    "ignore a changed-file glob (repeatable)",
)
.repeated();
const ON_UNKNOWN_CHANGE: Flag = flag(
    "on-unknown-change",
    Text,
    "action for unknown changes (full or ignore)",
);
const JSON_PLAN: Flag = flag(
    "json",
    Boolean,
    "print the plan as a JSON line before test output",
);
const CARGO_FLAGS: &[Flag] = &[
    flag("root", Text, "Cargo workspace root (default .)"),
    flag(
        "cache-dir",
        Text,
        "Cargo impact state directory (default .tia/cargo)",
    ),
    flag("cargo", Text, "Cargo executable (default cargo)"),
    flag("project", Text, "override the workspace project name"),
    flag(
        "packages",
        Text,
        "workspace package name (repeatable, default all)",
    )
    .repeated(),
];
const GO_FLAGS: &[Flag] = &[
    flag("root", Text, "Go project root (default .)"),
    flag(
        "cache-dir",
        Text,
        "Go impact state directory (default .tia/go)",
    ),
    flag("go", Text, "Go executable (default go)"),
    flag("project", Text, "override the main module project name"),
    flag(
        "packages",
        Text,
        "Go package pattern (repeatable, default ./...)",
    )
    .repeated(),
];
const PACKAGE_FLAGS: &[Flag] = &[
    IGNORE_CHANGE,
    flag(
        "env-allow",
        Text,
        "hash this environment variable only (repeatable)",
    )
    .repeated(),
    flag(
        "env-fingerprint-suffix",
        Text,
        "add a value to the environment fingerprint",
    ),
    ON_UNKNOWN_CHANGE,
    flag("force", Boolean, "force a full package run"),
    JSON_PLAN,
];
const RUNNER_FLAGS: &[Flag] = &[
    flag("root", Text, "project root (default .)"),
    flag("project", Text, "project name (defaults to \"default\")"),
    flag(
        "cache-dir",
        Text,
        "directory for state.json or, with --change, graph.json",
    ),
    flag(
        "graph",
        Text,
        "state or graph file for a single root, mutually exclusive with --cache-dir",
    ),
    flag("command", Text, "runner executable"),
    flag(
        "command-arg",
        Text,
        "override the default command arguments (repeatable)",
    )
    .repeated(),
    flag("fingerprint", Text, "override the project fingerprint"),
    flag(
        "environment-fingerprint",
        Text,
        "runner environment fingerprint",
    ),
    flag(
        "change",
        Text,
        "supply changed paths instead of detecting changes (repeatable)",
    )
    .repeated(),
    IGNORE_CHANGE,
    ON_UNKNOWN_CHANGE,
    flag("force", Boolean, "force a full run"),
    JSON_PLAN,
];
const GRADLE_FLAGS: &[Flag] = &[
    flag("task", Text, "Gradle task (default test)"),
    flag("test-root", Text, "test directory or glob (repeatable)").repeated(),
    flag("source-root", Text, "source directory or glob (repeatable)").repeated(),
    flag(
        "reports-dir",
        Text,
        "JUnit XML report directory (repeatable)",
    )
    .repeated(),
    flag(
        "require-reports",
        Boolean,
        "require reports for selected classes (default true, use --no-require-reports to disable)",
    ),
];
const MAX_CONCURRENCY: Flag = flag(
    "max-concurrency",
    Integer,
    "maximum concurrent suites (default 1)",
);
const K6_FLAGS: &[Flag] = &[
    flag(
        "profile-root",
        Text,
        "profile directory (repeatable, one plan per root, default k6/profiles)",
    )
    .repeated(),
    flag("allowed-profile", Text, "allowed profile name (repeatable)").repeated(),
    MAX_CONCURRENCY,
];
const MAESTRO_FLAGS: &[Flag] = &[
    flag(
        "flow-root",
        Text,
        "flow directory (repeatable, one plan per root, default e2e)",
    )
    .repeated(),
    flag(
        "include-tag",
        Text,
        "include flows matching any listed tag (repeatable)",
    )
    .repeated(),
    flag(
        "exclude-tag",
        Text,
        "exclude flows matching any listed tag (repeatable)",
    )
    .repeated(),
    MAX_CONCURRENCY,
];
const SHELLS: &[&str] = &["bash", "zsh", "fish", "powershell", "sh", "pwsh"];
const LOG_LEVELS: &[&str] = &[
    "all", "trace", "debug", "info", "warn", "warning", "error", "fatal", "none",
];

#[derive(Clone, Copy, PartialEq)]
pub(crate) enum Action {
    Group,
    Plan,
    Merge,
    Inspect,
    Validate,
    Canonicalize,
    Publish,
    Promote,
    Adapter,
    Execute,
    Devtools,
    Doctor,
    Run,
    Verify,
    Cargo,
    Go,
    Gradle,
    K6,
    Maestro,
}

pub(crate) struct Command {
    name: &'static str,
    description: &'static str,
    pub(crate) action: Action,
    flags: &'static [Flag],
    children: &'static [Self],
}

impl Command {
    fn flags(&self) -> impl Iterator<Item = &'static Flag> + Clone {
        let common = match self.action {
            Cargo | Go => PACKAGE_FLAGS,
            Gradle | K6 | Maestro => RUNNER_FLAGS,
            _ => &[],
        };
        self.flags.iter().chain(common)
    }

    fn passthrough(&self) -> Option<&'static str> {
        match self.action {
            Cargo => Some(" [-- <cargo-test-args>...]"),
            Go => Some(" [-- <go-test-args>...]"),
            Gradle => Some(" [-- <gradle-args>...]"),
            K6 => Some(" [-- <k6-args>...]"),
            Maestro => Some(" [-- <maestro-args>...]"),
            _ => None,
        }
    }
}

const fn leaf(
    name: &'static str,
    description: &'static str,
    action: Action,
    flags: &'static [Flag],
) -> Command {
    Command {
        name,
        description,
        action,
        flags,
        children: &[],
    }
}

const fn group(
    name: &'static str,
    description: &'static str,
    children: &'static [Command],
) -> Command {
    Command {
        name,
        description,
        action: Action::Group,
        flags: &[],
        children,
    }
}

use Action::*;

const PLAN_COMMAND: Command = leaf("plan", "Create a runner-neutral impact plan", Plan, PLAN);
const MERGE_COMMAND: Command = leaf("merge", "Merge runner-neutral impact graphs", Merge, MERGE);

const ROOT: Command = group(
    "tiacore",
    "Test impact analysis for TypeScript, JavaScript, Cargo, Go, Gradle, k6, and Maestro",
    &[
        PLAN_COMMAND,
        MERGE_COMMAND,
        leaf(
            "inspect",
            "Summarize a runner-neutral graph",
            Inspect,
            &[GRAPH, OUTPUT],
        ),
        group(
            "protocol",
            "Work with runner-neutral impact graphs",
            &[
                leaf(
                    "validate",
                    "Validate a runner-neutral impact graph",
                    Validate,
                    &[GRAPH, OUTPUT],
                ),
                leaf(
                    "canonicalize",
                    "Canonicalize a runner-neutral impact graph",
                    Canonicalize,
                    &[GRAPH, OUTPUT],
                ),
                PLAN_COMMAND,
                MERGE_COMMAND,
            ],
        ),
        group(
            "artifacts",
            "Publish provider-neutral graph artifacts",
            &[
                leaf("publish", "Publish a graph or partition", Publish, ARTIFACT),
                leaf("promote", "Promote a complete graph", Promote, ARTIFACT),
            ],
        ),
        group(
            "certify",
            "Certification commands",
            &[
                leaf(
                    "adapter",
                    "Validate an adapter certification receipt",
                    Adapter,
                    &[
                        OUTPUT,
                        flag("receipt", Text, "adapter receipt JSON").required(),
                    ],
                ),
                leaf(
                    "execute",
                    "Execute an adapter certification specification",
                    Execute,
                    &[
                        flag("output", Text, "write the receipt to a file or -"),
                        flag("spec", Text, "executable certification specification").required(),
                    ],
                ),
            ],
        ),
        leaf(
            "devtools",
            "Listen for spans and metrics from tiacore processes run with TIACORE_DEVTOOLS",
            Devtools,
            &[
                flag("host", Text, "interface to listen on"),
                flag("interval", Integer, "milliseconds between summaries"),
                flag("port", Integer, "port to listen on; 0 picks a free one"),
            ],
        ),
        leaf(
            "doctor",
            "Check the install, or validate a runner-neutral graph with --graph",
            Doctor,
            &[
                flag("cache-dir", Text, "cache directory to check"),
                flag(
                    "graph",
                    Text,
                    "validate this impact graph instead of the install",
                ),
                flag("json", Boolean, "print JSON instead of text"),
                OUTPUT,
                flag(
                    "perf",
                    Boolean,
                    "also time prepare and commit on a throwaway project",
                ),
            ],
        ),
        leaf(
            "run",
            "Run configured workspace lanes",
            Run,
            &[
                flag("config", Text, "workspace config module"),
                flag("output", Text, "write the workspace receipt"),
            ],
        ),
        leaf(
            "verify",
            "Compare selective and fresh full results",
            Verify,
            &[
                flag("artifacts", Text, "retain phase snapshots"),
                flag("cwd", Text, "test command working directory"),
                flag("output", Text, "write the verification receipt"),
            ],
        ),
        leaf(
            "cargo",
            "Run Cargo tests selected by impact analysis",
            Cargo,
            CARGO_FLAGS,
        ),
        leaf(
            "go",
            "Run Go tests selected by impact analysis",
            Go,
            GO_FLAGS,
        ),
        leaf(
            "gradle",
            "Run Gradle tests selected by impact analysis",
            Gradle,
            GRADLE_FLAGS,
        ),
        leaf(
            "k6",
            "Run k6 profiles selected by impact analysis",
            K6,
            K6_FLAGS,
        ),
        leaf(
            "maestro",
            "Run Maestro flows selected by impact analysis",
            Maestro,
            MAESTRO_FLAGS,
        ),
    ],
);

pub(crate) struct Invocation {
    command: &'static Command,
    path: String,
    flags: BTreeMap<&'static str, Vec<String>>,
    pub(crate) arguments: Vec<String>,
}

impl Invocation {
    pub(crate) fn action(&self) -> Action {
        self.command.action
    }

    pub(crate) fn name(&self) -> &'static str {
        self.command.name
    }

    pub(crate) fn span_name(&self) -> String {
        format!(
            "tia.cli.{}",
            self.path.trim_start_matches("tiacore ").replace(' ', ".")
        )
    }

    pub(crate) fn get(&self, name: &str) -> Option<&str> {
        self.all(name).first().map(String::as_str)
    }

    pub(crate) fn all(&self, name: &str) -> &[String] {
        self.flags.get(name).map_or(&[], Vec::as_slice)
    }

    pub(crate) fn enabled(&self, name: &str, default: bool) -> bool {
        self.get(name).map_or(default, |value| value == "true")
    }

    pub(crate) fn number(&self, name: &str) -> Option<f64> {
        self.get(name).and_then(js_number)
    }

    fn help(&self) -> String {
        let command = self.command;
        let subcommand = if command.action == Group {
            " <subcommand>"
        } else {
            ""
        };
        let positional = match command.action {
            Verify => " <command...>",
            _ => command.passthrough().unwrap_or_default(),
        };
        let mut text = format!(
            "DESCRIPTION\n  {}\n\nUSAGE\n  {}{subcommand} [flags]{positional}\n\n",
            command.description, self.path,
        );
        if command.action == Verify {
            let _ = write!(
                text,
                "ARGUMENTS\n  command... string    {VERIFY_ARGUMENT}\n\n"
            );
        }
        if command.flags().next().is_some() {
            text.push_str("FLAGS\n");
            let rows = command.flags().map(|flag| {
                let value = if flag.kind == Boolean {
                    String::new()
                } else {
                    format!(" {}", flag.kind.label())
                };
                (format!("--{}{value}", flag.name), flag.description)
            });
            table(&mut text, rows);
            text.push('\n');
        }
        text.push_str(GLOBAL_FLAGS);
        if !command.children.is_empty() {
            text.push_str("\nSUBCOMMANDS\n");
            table(
                &mut text,
                command
                    .children
                    .iter()
                    .map(|child| (child.name, child.description)),
            );
        }
        text
    }
}

fn table<'a, S: AsRef<str>>(text: &mut String, rows: impl Iterator<Item = (S, &'a str)> + Clone) {
    let width = rows
        .clone()
        .map(|(name, _)| name.as_ref().len())
        .max()
        .unwrap_or(0);
    for (name, description) in rows {
        let _ = writeln!(text, "  {:width$}    {description}", name.as_ref());
    }
}

pub(crate) enum Parsed {
    Run(Invocation),
    Print(String),
    Usage(String),
    Error(String),
    Wizard(Invocation),
}

fn boolean(value: &str) -> Option<bool> {
    match value {
        "true" | "yes" | "on" | "1" | "y" => Some(true),
        "false" | "no" | "off" | "0" | "n" => Some(false),
        _ => None,
    }
}

pub(crate) fn js_number(text: &str) -> Option<f64> {
    let text = text.trim();
    if text.is_empty() {
        return Some(0.0);
    }
    for (prefix, radix) in [("0x", 16), ("0o", 8), ("0b", 2)] {
        if text
            .get(..2)
            .is_some_and(|start| start.eq_ignore_ascii_case(prefix))
        {
            let digits = &text[2..];
            if digits.is_empty() {
                return None;
            }
            return digits.chars().try_fold(0.0, |number, digit| {
                let number = number * f64::from(radix) + f64::from(digit.to_digit(radix)?);
                number.is_finite().then_some(number)
            });
        }
    }
    text.parse::<f64>().ok().filter(|value| value.is_finite())
}

fn quoted(value: &str) -> String {
    serde_json::Value::String(value.into()).to_string()
}

fn validate(value: &str, kind: Kind) -> Result<String, &'static str> {
    match kind {
        Text => Ok(value.into()),
        Boolean => boolean(value).map(|value| value.to_string()).ok_or(
            r#"Expected "true" | "yes" | "on" | "1" | "y" | "false" | "no" | "off" | "0" | "n""#,
        ),
        Integer | Number => {
            let value = js_number(value).ok_or("Expected a string representing a finite number")?;
            if kind == Integer && value.fract() != 0.0 {
                return Err("Expected an integer");
            }
            Ok(value.to_string())
        }
    }
}

fn flag_token(arg: &str) -> bool {
    arg.starts_with('-') && arg != "-" && js_number(arg).is_none()
}

fn expand_short_flags(args: &[&str]) -> Vec<String> {
    let mut tokens = Vec::new();
    let mut positional = false;
    let mut command = &ROOT;
    for arg in args {
        if !positional
            && flag_token(arg)
            && let Some(cluster) = arg.strip_prefix('-').filter(|text| !text.starts_with('-'))
        {
            let (names, value) = cluster
                .split_once('=')
                .map_or((cluster, None), |(names, value)| (names, Some(value)));
            if command.passthrough().is_some() && command.flags().any(|flag| flag.name == names) {
                tokens.push(format!("-{arg}"));
                continue;
            }
            let mut names = names.chars().peekable();
            while let Some(name) = names.next() {
                if let Some(value) = value.filter(|_| names.peek().is_none()) {
                    tokens.push(format!("-{name}={value}"));
                } else {
                    tokens.push(format!("-{name}"));
                }
            }
        } else {
            if !positional
                && let Some(child) = command.children.iter().find(|child| child.name == *arg)
            {
                command = child;
            }
            positional |= *arg == "--";
            tokens.push((*arg).into());
        }
    }
    tokens
}

fn usage(invocation: &Invocation, problem: &str) -> Parsed {
    let help = invocation.help();
    if problem.is_empty() {
        Parsed::Usage(help)
    } else {
        Parsed::Usage(format!("{problem}\n\n{help}"))
    }
}

fn suggestion(input: &str, candidates: impl IntoIterator<Item = String>) -> String {
    let mut scored = candidates
        .into_iter()
        .filter_map(|candidate| {
            let distance = edit_distance(input, &candidate);
            (distance <= 2).then_some((distance, candidate))
        })
        .collect::<Vec<_>>();
    scored.sort_by_key(|(distance, _)| *distance);
    let Some((closest, _)) = scored.first() else {
        return String::new();
    };
    let options = scored
        .iter()
        .take_while(|(distance, _)| distance == closest)
        .map(|(_, candidate)| candidate.as_str())
        .collect::<Vec<_>>();
    format!("\n\n  Did you mean this?\n    {}", options.join("\n    "))
}

fn edit_distance(left: &str, right: &str) -> usize {
    let right: Vec<_> = right.encode_utf16().collect();
    let mut row: Vec<_> = (0..=right.len()).collect();
    for (i, left) in left.encode_utf16().enumerate() {
        let mut diagonal = row[0];
        row[0] = i + 1;
        for (j, right) in right.iter().enumerate() {
            let above = row[j + 1];
            row[j + 1] = (diagonal + usize::from(left != *right)).min(1 + row[j].min(above));
            diagonal = above;
        }
    }
    row[right.len()]
}

pub(crate) fn parse(args: &[&str]) -> Parsed {
    if matches!(args, ["--version" | "-V"]) {
        return Parsed::Print(format!("{VERSION}\n"));
    }
    let mut invocation = Invocation {
        command: &ROOT,
        path: ROOT.name.into(),
        flags: BTreeMap::new(),
        arguments: Vec::new(),
    };
    let tokens = expand_short_flags(args);
    let mut tokens = tokens.iter().map(String::as_str).peekable();
    let mut problems = Vec::new();
    let mut globals = BTreeMap::new();
    let mut invalid_global = None;
    let mut unknown_subcommand = None;
    while let Some(arg) = tokens.next() {
        if arg == "--" {
            invocation.arguments.extend(tokens.map(str::to_owned));
            break;
        }
        if flag_token(arg) {
            let (name, inline) = arg
                .split_once('=')
                .map_or((arg, None), |(name, value)| (name, Some(value)));
            let long = name.strip_prefix("--").unwrap_or_default();
            let (key, negative) = long
                .strip_prefix("no-")
                .map_or((long, false), |key| (key, true));
            let global = match (key, name, negative) {
                ("help", _, _) | (_, "-h", _) => Some(("help", Boolean)),
                ("version", _, _) | (_, "-v", _) => Some(("version", Boolean)),
                ("wizard", _, _) => Some(("wizard", Boolean)),
                ("completions", _, false) => Some(("completions", Text)),
                ("log-level", _, false) => Some(("log-level", Text)),
                _ => None,
            };
            let flag = invocation
                .command
                .flags()
                .find(|flag| flag.name == key && (!negative || flag.kind == Boolean));
            let (key, kind) = if let Some((key, kind)) = global {
                (key, kind)
            } else if let Some(flag) = flag {
                (flag.name, flag.kind)
            } else {
                let candidates = invocation.command.flags().flat_map(|flag| {
                    std::iter::once(format!("--{}", flag.name))
                        .chain((flag.kind == Boolean).then(|| format!("--no-{}", flag.name)))
                });
                let hint = suggestion(name, candidates);
                problems.push(format!(
                    "Unrecognized flag: {name} in command {}{hint}",
                    invocation.path
                ));
                continue;
            };
            let value = if kind == Boolean {
                let value = inline.or_else(|| {
                    tokens.peek().filter(|value| boolean(value).is_some())?;
                    tokens.next()
                });
                if let Some(value) = value.filter(|_| negative) {
                    let problem = format!("Invalid value for flag --{key}: {}. Expected: omit the value and use {arg} by itself to set --{key} to false", quoted(value));
                    if global.is_some() {
                        invalid_global.get_or_insert(problem);
                    } else if invocation.get(key).is_none() {
                        problems.push(problem);
                    }
                    continue;
                }
                value.unwrap_or(if negative { "false" } else { "true" })
            } else if let Some(value) = inline {
                value
            } else if tokens.peek().is_some_and(|value| !flag_token(value)) {
                tokens.next().unwrap()
            } else {
                let expected = match key {
                    "completions" => SHELLS.join(" | "),
                    "log-level" => LOG_LEVELS.join(" | "),
                    _ => kind.label().to_owned(),
                };
                problems.push(format!(
                    "Missing value for flag --{key}. Expected: {expected}"
                ));
                continue;
            };
            if global.is_none()
                && invocation.get(key).is_some()
                && !flag.is_some_and(|flag| flag.repeat)
            {
                continue;
            }
            match validate(value, kind) {
                Ok(value) if global.is_some() => {
                    globals.entry(key).or_insert(value);
                }
                Ok(value) => {
                    let values = invocation.flags.entry(key).or_default();
                    if values.is_empty() || flag.is_some_and(|flag| flag.repeat) {
                        values.push(value);
                    }
                }
                Err(expected) => {
                    let problem = format!(
                        "Invalid value for flag --{key}: {}. {expected}",
                        quoted(value)
                    );
                    if global.is_some() {
                        if !globals.contains_key(key) {
                            invalid_global.get_or_insert(problem);
                        }
                    } else {
                        problems.push(problem);
                    }
                }
            }
        } else if invocation.command.action == Group && unknown_subcommand.is_none() {
            if let Some(child) = invocation
                .command
                .children
                .iter()
                .find(|child| child.name == arg)
            {
                invocation.command = child;
                invocation.path.push(' ');
                invocation.path.push_str(child.name);
            } else {
                let hint = suggestion(
                    arg,
                    invocation
                        .command
                        .children
                        .iter()
                        .map(|child| child.name.into()),
                );
                unknown_subcommand = Some(format!(
                    "Unknown subcommand {} for {}{hint}",
                    quoted(arg),
                    quoted(&invocation.path)
                ));
            }
        } else {
            invocation.arguments.push(arg.into());
        }
    }

    if let Some(error) = invalid_global {
        return Parsed::Error(error);
    }
    for (name, allowed) in [("completions", SHELLS), ("log-level", LOG_LEVELS)] {
        if let Some(value) = globals
            .get(name)
            .filter(|value| !allowed.contains(&value.as_str()))
        {
            let expected = allowed
                .iter()
                .map(|value| quoted(value))
                .collect::<Vec<_>>()
                .join(" | ");
            return Parsed::Error(format!(
                "Invalid value for flag --{name}: {}. Expected: {expected}",
                quoted(value)
            ));
        }
    }
    if globals.contains_key("help") {
        return Parsed::Print(invocation.help());
    }
    if globals.contains_key("version") {
        return Parsed::Print(format!("tiacore v{VERSION}\n"));
    }
    if let Some(shell) = globals.get("completions") {
        return Parsed::Print(completions(shell));
    }
    if globals.contains_key("wizard") {
        return Parsed::Wizard(invocation);
    }
    if !problems.is_empty() {
        return usage(&invocation, &problems.join("\n"));
    }
    if let Some(problem) = unknown_subcommand {
        return usage(&invocation, &problem);
    }
    if let Some(flag) = invocation
        .command
        .flags()
        .find(|flag| flag.required && invocation.get(flag.name).is_none())
    {
        return usage(
            &invocation,
            &format!("Missing required flag: --{}", flag.name),
        );
    }
    if invocation.command.action != Verify
        && invocation.command.passthrough().is_none()
        && !invocation.arguments.is_empty()
    {
        let suffix = if invocation.arguments.len() == 1 {
            ""
        } else {
            "s"
        };
        let args = invocation
            .arguments
            .iter()
            .map(|arg| quoted(arg))
            .collect::<Vec<_>>()
            .join(", ");
        return usage(
            &invocation,
            &format!("Unexpected positional argument{suffix}: {args}"),
        );
    }
    match invocation.command.action {
        Group => usage(&invocation, ""),
        Verify if invocation.arguments.is_empty() => {
            usage(&invocation, "Missing required argument: command")
        }
        _ => Parsed::Run(invocation),
    }
}

pub(crate) fn wizard(
    mut invocation: Invocation,
    io: &mut CliIo<'_>,
) -> Result<Vec<String>, TiaError> {
    writeln!(io.stdout, "tiacore v{VERSION} · Command wizard\n{}\nBuild a command interactively. Press Ctrl+C to cancel.\n", ROOT.description).map_err(io_error)?;
    let mut argv: Vec<String> = invocation
        .path
        .split(' ')
        .skip(1)
        .map(str::to_owned)
        .collect();
    if invocation.command.action == Group {
        while !invocation.command.children.is_empty() {
            let names = invocation
                .command
                .children
                .iter()
                .map(|child| child.name)
                .collect::<Vec<_>>()
                .join(", ");
            let choice = prompt(io, &format!("Command ({names})"))?;
            let child = invocation
                .command
                .children
                .iter()
                .find(|child| child.name == choice);
            invocation.command =
                child.ok_or_else(|| invalid(format!("Unknown subcommand {}", quoted(&choice))))?;
            argv.push(choice);
        }
    }
    for flag in invocation.command.flags() {
        let mut values = invocation.all(flag.name).to_vec();
        if values.is_empty() {
            values.push(prompt(
                io,
                &format!("--{} ({})", flag.name, flag.description),
            )?);
        }
        for value in values {
            if !value.is_empty() || flag.required {
                argv.push(format!("--{}={value}", flag.name));
            }
        }
    }
    if invocation.command.action == Verify {
        argv.push("--".into());
        if invocation.arguments.is_empty() {
            argv.extend(
                prompt(io, VERIFY_ARGUMENT)?
                    .split_whitespace()
                    .map(str::to_owned),
            );
        } else {
            argv.extend(invocation.arguments);
        }
    } else if invocation.command.passthrough().is_some() && !invocation.arguments.is_empty() {
        argv.push("--".into());
        argv.extend(invocation.arguments);
    }
    writeln!(
        io.stdout,
        "\n  $ tiacore {}",
        argv.iter()
            .map(|arg| quoted(arg))
            .collect::<Vec<_>>()
            .join(" ")
    )
    .map_err(io_error)?;
    Ok(argv)
}

fn prompt(io: &mut CliIo<'_>, message: &str) -> Result<String, TiaError> {
    use std::io::BufRead as _;
    write!(io.stdout, "? {message} › ").map_err(io_error)?;
    io.stdout.flush().map_err(io_error)?;
    let mut line = String::new();
    let count = std::io::BufReader::with_capacity(1, &mut *io.stdin)
        .read_line(&mut line)
        .map_err(io_error)?;
    if count == 0 {
        return Err(TiaError::Failed {
            message: "Command wizard cancelled".into(),
            silent: true,
        });
    }
    Ok(line.trim().into())
}

fn completions(shell: &str) -> String {
    fn words(command: &Command) -> String {
        command
            .children
            .iter()
            .map(|child| child.name.to_owned())
            .chain(command.flags().map(|flag| format!("--{}", flag.name)))
            .chain(
                [
                    "--help",
                    "--version",
                    "--wizard",
                    "--completions",
                    "--log-level",
                ]
                .map(str::to_owned),
            )
            .collect::<Vec<_>>()
            .join(" ")
    }
    fn bash_cases(text: &mut String, path: &str, command: &Command) {
        let _ = writeln!(text, "    '{path}') words='{}' ;;", words(command));
        for child in command.children {
            bash_cases(text, &format!("{path} {}", child.name), child);
        }
    }
    match shell {
        "fish" => {
            let mut text = String::new();
            for child in ROOT.children {
                let _ = writeln!(text, "complete -c tiacore -n '__fish_use_subcommand' -a '{}'", child.name);
                for grandchild in child.children {
                    let _ = writeln!(text, "complete -c tiacore -n '__fish_seen_subcommand_from {}' -a '{}'", child.name, grandchild.name);
                }
                for flag in child.flags() {
                    let _ = writeln!(text, "complete -c tiacore -n '__fish_seen_subcommand_from {}' -l '{}'", child.name, flag.name);
                }
            }
            text
        }
        "powershell" | "pwsh" => format!(
            "Register-ArgumentCompleter -Native -CommandName tiacore -ScriptBlock {{ param($wordToComplete)\n  '{}' -split ' ' | Where-Object {{ $_ -like \"$wordToComplete*\" }}\n}}\n",
            words(&ROOT)
        ),
        "zsh" => format!("#compdef tiacore\n_values 'tiacore' {}\n", words(&ROOT)),
        _ => {
            let mut text = String::from("_tiacore_complete() {\n  local path=tiacore i words\n  for ((i=1; i<COMP_CWORD; i++)); do\n    [[ ${COMP_WORDS[i]} == -* ]] && break\n    path=\"$path ${COMP_WORDS[i]}\"\n  done\n  case \"$path\" in\n");
            bash_cases(&mut text, "tiacore", &ROOT);
            text.push_str("  esac\n  COMPREPLY=( $(compgen -W \"$words\" -- \"${COMP_WORDS[COMP_CWORD]}\") )\n}\ncomplete -F _tiacore_complete tiacore\n");
            text
        }
    }
}
