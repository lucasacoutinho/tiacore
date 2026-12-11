use std::{collections::BTreeMap, ffi::OsStr};

use tiacore_adapters::go::{self, Options};
use tiacore_engine::plan::protocol::UnknownChange;
use tiacore_wire::TiaError;

use crate::{dispatch::Invocation, io::invalid, CliIo};

const SDK_ENVIRONMENT: &str = "TIACORE_GO_ENVIRONMENT";

pub(crate) fn run(args: &Invocation, io: &mut CliIo<'_>) -> Result<i32, TiaError> {
    let on_unknown_change = match args.get("on-unknown-change").unwrap_or("full") {
        "full" => UnknownChange::Full,
        "ignore" => UnknownChange::Ignore,
        other => {
            return Err(invalid(format!(
                "--on-unknown-change must be full or ignore, got {other:?}"
            )))
        }
    };
    let mut environment = io.env.clone();
    let test_environment = environment
        .remove(OsStr::new(SDK_ENVIRONMENT))
        .map(|value| {
            let value = value
                .to_str()
                .ok_or_else(|| invalid("Go environment overrides must be UTF-8"))?;
            let overrides: BTreeMap<String, String> = serde_json::from_str(value)
                .map_err(|error| invalid(format!("invalid Go environment overrides: {error}")))?;
            Ok::<_, TiaError>(
                overrides
                    .into_iter()
                    .map(|(key, value)| (key.into(), value.into()))
                    .collect(),
            )
        })
        .transpose()?
        .unwrap_or_default();
    let options = Options {
        root: io.cwd.join(
            args.get("root")
                .filter(|path| !path.is_empty())
                .unwrap_or("."),
        ),
        cache_directory: args
            .get("cache-dir")
            .filter(|path| !path.is_empty())
            .unwrap_or(".tia/go")
            .into(),
        go_binary: args
            .get("go")
            .filter(|value| !value.is_empty())
            .unwrap_or("go")
            .into(),
        project: args.get("project").map(str::to_owned),
        package_patterns: args.all("packages").to_vec(),
        test_arguments: args.arguments.clone(),
        environment: test_environment,
        environment_allowlist: args.all("env-allow").to_vec(),
        environment_fingerprint_suffix: args
            .get("env-fingerprint-suffix")
            .unwrap_or_default()
            .into(),
        force_full: args.enabled("force", false),
        ignore_changes: args.all("ignore-change").to_vec(),
        on_unknown_change,
        json_plan: args.enabled("json", false),
        inherit_stdin: io.standalone,
    };
    go::run(&options, &environment, io.stdout, io.stderr)
        .map_err(|error| crate::io::io_error(format!("tiacore-go: {error}")))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::run_cli;
    use std::{fs, process::Command};
    use tiacore_wire::protocol::{TiaImpactPlan, TiaImpactPlanMode};

    #[test]
    fn help_lists_go_options_and_passthrough() {
        let mut stdout = Vec::new();
        let mut stderr = Vec::new();
        let mut stdin = &[][..];
        let mut io = CliIo::new(&mut stdin, &mut stdout, &mut stderr, ".");
        assert_eq!(run_cli(["go", "--help"], &mut io), 0);
        let help = String::from_utf8(stdout).unwrap();
        for flag in [
            "--root",
            "--cache-dir",
            "--go",
            "--project",
            "--packages",
            "--ignore-change",
            "--env-allow",
            "--on-unknown-change",
            "--force",
            "--json",
            "-- <go-test-args>",
        ] {
            assert!(help.contains(flag), "{flag} missing from {help}");
        }
        assert!(stderr.is_empty());
    }

    #[test]
    fn runs_go_in_the_cli_working_directory_and_streams_json() {
        assert!(Command::new("go")
            .arg("version")
            .status()
            .unwrap()
            .success());
        let project = tempfile::tempdir().unwrap();
        fs::write(
            project.path().join("go.mod"),
            "module example.com/cli\n\ngo 1.23\n",
        )
        .unwrap();
        fs::write(
            project.path().join("cli_test.go"),
            "package cli\nimport \"testing\"\nfunc TestCLI(t *testing.T) {}\n",
        )
        .unwrap();
        let mut stdout = Vec::new();
        let mut stderr = Vec::new();
        let mut stdin = &[][..];
        let mut io = CliIo::new(&mut stdin, &mut stdout, &mut stderr, project.path());
        io.env = std::env::vars_os().collect();
        io.env.insert("GOFLAGS".into(), "".into());
        io.env.insert("GOWORK".into(), "off".into());
        assert_eq!(
            run_cli(["go", "-packages=.", "--json", "--", "-json"], &mut io),
            0
        );
        let output = String::from_utf8(stdout).unwrap();
        let (plan, events) = output.split_once('\n').unwrap();
        let value: serde_json::Value = serde_json::from_str(plan).unwrap();
        let plan: TiaImpactPlan = serde_json::from_value(value["plan"].clone()).unwrap();
        assert_eq!(plan.mode, TiaImpactPlanMode::Full);
        assert_eq!(plan.selected, ["go-package:example.com/cli"]);
        assert!(
            events.lines().any(|line| {
                let event: serde_json::Value = serde_json::from_str(line).unwrap();
                event["Action"] == "pass"
                    && event["Package"] == "example.com/cli"
                    && event.get("Test").is_none()
            }),
            "{events}"
        );
        assert!(stderr.is_empty(), "{}", String::from_utf8_lossy(&stderr));
    }
}
