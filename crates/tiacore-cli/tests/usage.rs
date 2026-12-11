mod common;

use common::{binary, root};
use tiacore_cli::{run_cli, CliIo, VERSION};

#[test]
fn help_lists_command_groups_and_legacy_aliases() {
    let root = root();
    for (path, commands) in [
        (
            &[][..],
            &[
                "plan",
                "merge",
                "inspect",
                "run",
                "verify",
                "certify",
                "artifacts",
                "protocol",
                "doctor",
                "devtools",
                "cargo",
                "go",
                "gradle",
                "k6",
                "maestro",
            ][..],
        ),
        (&["artifacts"][..], &["publish", "promote"][..]),
        (
            &["protocol"][..],
            &["validate", "canonicalize", "plan", "merge"][..],
        ),
        (&["certify"][..], &["adapter", "execute"][..]),
    ] {
        let result = binary(root.path(), &[path, &["--help"]].concat());
        result.ok();
        let (_, section) = result.stdout.split_once("SUBCOMMANDS\n").unwrap();
        let visible: Vec<_> = section
            .lines()
            .filter_map(|line| line.split_whitespace().next())
            .collect();
        for command in commands {
            assert!(
                visible.contains(command),
                "{command} is missing: {visible:?}"
            );
        }
        assert!(visible.iter().all(|name| !name.contains(':')));
    }
    for (paths, flags) in [
        (
            &["verify"][..],
            &["<command...>", "--cwd string", "--artifacts string"][..],
        ),
        (&["run"][..], &["--config string", "--output string"][..]),
        (
            &["doctor"][..],
            &["--cache-dir string", "--graph string", "--json", "--perf"][..],
        ),
        (
            &["devtools"][..],
            &["--host string", "--interval integer", "--port integer"][..],
        ),
        (
            &["artifacts", "publish"][..],
            &["--artifact-id string", "--signing-key-env string"][..],
        ),
        (
            &["artifacts", "promote"][..],
            &["--require-coverage", "--prune"][..],
        ),
        (&["certify", "execute"][..], &["--spec string"][..]),
        (&["certify", "adapter"][..], &["--receipt string"][..]),
        (&["protocol", "validate"][..], &["--graph string"][..]),
        (
            &["protocol", "canonicalize"][..],
            &["--graph string", "--output string"][..],
        ),
        (
            &["protocol", "plan"][..],
            &["--catalog string", "--force-full"][..],
        ),
        (&["protocol", "merge"][..], &["--graph string"][..]),
        (&["inspect"][..], &["--graph string"][..]),
    ] {
        let result = binary(root.path(), &[paths, &["-h"]].concat());
        result.ok();
        assert!(result
            .stdout
            .contains(&format!("USAGE\n  tiacore {} [flags]", paths.join(" "))));
        for flag in flags {
            assert!(result.stdout.contains(flag), "missing {flag}");
        }
    }
    for flag in ["--version", "-V"] {
        let result = binary(root.path(), &[flag]);
        result.ok();
        assert_eq!(result.stdout, format!("{VERSION}\n"));
    }
    let short = binary(root.path(), &["-v"]);
    short.ok();
    assert_eq!(short.stdout, format!("tiacore v{VERSION}\n"));
}

#[test]
fn native_runner_help_describes_flags_and_passthrough() {
    let root = root();
    for (name, arguments, flags) in [
        (
            "cargo",
            "cargo-test-args",
            &["cargo", "packages", "env-allow", "env-fingerprint-suffix"][..],
        ),
        (
            "gradle",
            "gradle-args",
            &[
                "test-root",
                "source-root",
                "reports-dir",
                "task",
                "require-reports",
            ][..],
        ),
        (
            "k6",
            "k6-args",
            &["profile-root", "allowed-profile", "max-concurrency"][..],
        ),
        (
            "maestro",
            "maestro-args",
            &["flow-root", "include-tag", "exclude-tag", "max-concurrency"][..],
        ),
    ] {
        let result = binary(root.path(), &[name, "--help"]);
        result.ok();
        assert!(result.stdout.contains(&format!(
            "USAGE\n  tiacore {name} [flags] [-- <{arguments}>...]"
        )));
        let mut expected = vec![
            "root",
            "project",
            "cache-dir",
            "ignore-change",
            "on-unknown-change",
            "force",
            "json",
        ];
        if name != "cargo" {
            expected.extend(["graph", "command", "command-arg", "change"]);
        }
        expected.extend_from_slice(flags);
        let listed: Vec<_> = result
            .stdout
            .lines()
            .filter_map(|line| line.split_whitespace().next()?.strip_prefix("--"))
            .collect();
        for flag in expected {
            assert!(listed.contains(&flag), "missing --{flag} in {name} help");
        }
    }
}

#[test]
fn usage_errors_start_with_diagnostics_and_leave_stdout_empty() {
    let root = root();
    for (args, prefix) in [
        (&[][..], "DESCRIPTION\n"),
        (
            &["--bogus"][..],
            "Unrecognized flag: --bogus in command tiacore\n",
        ),
        (&["plan"][..], "Missing required flag: --catalog\n"),
        (
            &["artifacts", "--bogus"][..],
            "Unrecognized flag: --bogus in command tiacore artifacts\n",
        ),
        (&["verify"][..], "Missing required argument: command\n"),
        (
            &["nope"][..],
            "Unknown subcommand \"nope\" for \"tiacore\"\n",
        ),
        (
            &["artifacts", "nope"][..],
            "Unknown subcommand \"nope\" for \"tiacore artifacts\"\n",
        ),
        (&["certify"][..], "DESCRIPTION\n"),
        (
            &["run", "--config"][..],
            "Missing value for flag --config. Expected: string\n",
        ),
        (
            &["run", "-V"][..],
            "Unrecognized flag: -V in command tiacore run\n",
        ),
        (
            &["doctor", "--port", "17"][..],
            "Unrecognized flag: --port in command tiacore doctor\n\n  Did you mean this?\n    --perf\n",
        ),
        (
            &["artifacts", "promte"][..],
            "Unknown subcommand \"promte\" for \"tiacore artifacts\"\n\n  Did you mean this?\n    promote\n",
        ),
        (
            &["run", "extra"][..],
            "Unexpected positional argument: \"extra\"\n",
        ),
        (
            &["devtools", "--port=2.5"][..],
            "Invalid value for flag --port: \"2.5\". Expected an integer\n",
        ),
    ] {
        let result = binary(root.path(), args);
        assert_eq!(result.code, 1, "{args:?}");
        assert!(result.stdout.is_empty());
        assert!(
            result.stderr.starts_with(prefix),
            "{args:?}: {}",
            result.stderr
        );
        assert!(result.stderr.contains("USAGE\n"));
    }
    let requested = binary(root.path(), &["doctor", "--help", "--bogus"]);
    requested.ok();
    assert!(requested.stdout.contains("USAGE\n  tiacore doctor"));
    let compound = binary(root.path(), &["run", "-hv"]);
    compound.ok();
    assert!(compound.stdout.contains("USAGE\n  tiacore run"));
}

#[cfg(unix)]
#[test]
fn binary_starts_from_a_relative_package_manager_symlink() {
    let root = root();
    let bin = root.path().join("node_modules/.bin");
    std::fs::create_dir_all(&bin).unwrap();
    std::fs::copy(common::path(), root.path().join("real-tiacore")).unwrap();
    std::os::unix::fs::symlink("../../real-tiacore", bin.join("tiacore")).unwrap();
    let version = std::process::Command::new(bin.join("tiacore"))
        .arg("--version")
        .output()
        .unwrap();
    assert!(version.status.success());
    assert_eq!(version.stdout, format!("{VERSION}\n").as_bytes());
}

#[test]
fn wizard_reads_the_injected_input_and_renders_the_command() {
    let root = root();
    let mut stdin = &b"0\nmissing.json\n\n\n\n"[..];
    let mut stdout = vec![];
    let mut stderr = vec![];
    let mut io = CliIo::new(&mut stdin, &mut stdout, &mut stderr, root.path());
    assert_eq!(run_cli(["doctor", "--wizard"], &mut io), 1);
    let text = String::from_utf8(stdout).unwrap();
    assert!(text.contains("Command wizard"));
    assert!(text.contains("--graph=missing.json"));
    assert!(String::from_utf8(stderr).unwrap().contains("ENOENT"));
}
