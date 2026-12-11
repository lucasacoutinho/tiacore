mod common;

use std::io;

use tiacore_engine::{
    edges::{
        database::tables_from_sql, framework_adapters, framework_fingerprint,
        resolve_framework_edges, DatabaseOptions, FrameworkEdgeAdapter, FrameworkEdgeContext,
        FrameworkOptions, SubprocessMapping, ViewOptions,
    },
    scheduling::{aggregate_status, execute_suites, SuiteScheduler},
};
use tiacore_wire::protocol::TiaSuiteDescriptor;

use common::write;

#[test]
fn frameworks_find_templates_matching_migrations_and_subprocess_inputs() {
    let root = tempfile::tempdir().unwrap();
    for (file, source) in [
        (
            "src/routes/page.ts",
            "render('dashboard'); renderFile('./side.html'); prisma.user.findMany();",
        ),
        ("src/routes/side.html", ""),
        ("views/dashboard.hbs", ""),
        ("prisma/schema.prisma", ""),
        (
            "prisma/migrations/001/users.sql",
            "CREATE TABLE users(id INT)",
        ),
        (
            "prisma/migrations/002/teams.sql",
            "CREATE TABLE teams(id INT)",
        ),
        ("scripts/worker.sh", ""),
        ("scripts/dist/ignored.sh", ""),
    ] {
        write(root.path(), file, source);
    }
    let adapters = framework_adapters(FrameworkOptions {
        views: Some(ViewOptions::default()),
        database: Some(DatabaseOptions::default()),
        subprocess: Some(vec![SubprocessMapping {
            tests: vec!["test/*.test.ts".into()],
            files: vec!["scripts/**/*.sh".into()],
        }]),
        ..FrameworkOptions::default()
    });
    let context = FrameworkEdgeContext {
        files: &["src/routes/page.ts".into(), "src/deleted.ts".into()],
        root: root.path().to_str().unwrap(),
        test_file: "test/page.test.ts",
    };
    let result = resolve_framework_edges(&adapters, &context);
    assert!(result.complete);
    assert_eq!(
        result.files,
        [
            "prisma/migrations/001/users.sql",
            "prisma/schema.prisma",
            "scripts/worker.sh",
            "src/routes/side.html",
            "views/dashboard.hbs"
        ]
    );
    let dot = resolve_framework_edges(
        &adapters,
        &FrameworkEdgeContext {
            test_file: "test/.page.test.ts",
            ..context
        },
    );
    assert!(!dot.files.contains(&"scripts/worker.sh".into()));
    let fingerprint: serde_json::Value =
        serde_json::from_str(&framework_fingerprint(&adapters)).unwrap();
    assert_eq!(fingerprint[0]["name"], "views");
    assert_eq!(fingerprint[1]["name"], "database");
    assert_eq!(
        fingerprint[2]["fingerprint"],
        r#"[{"files":["scripts/**/*.sh"],"tests":["test/*.test.ts"]}]"#
    );
    assert_eq!(
        tables_from_sql("select * from public.user JOIN sqlite_master; tx.team.create()"),
        ["public.user", "public.users", "team", "teams"]
    );
}

struct Broken;

impl FrameworkEdgeAdapter for Broken {
    fn name(&self) -> &str {
        "broken"
    }
    fn resolve(&self, _: &FrameworkEdgeContext<'_>) -> io::Result<Vec<String>> {
        Err(io::Error::other("adapter failed"))
    }
}

#[test]
fn framework_adapter_failure_discards_partial_evidence() {
    let root = tempfile::tempdir().unwrap();
    write(root.path(), "a.txt", "");
    let adapters = framework_adapters(FrameworkOptions {
        subprocess: Some(vec![SubprocessMapping {
            files: vec!["*.txt".into()],
            tests: vec!["*.ts".into()],
        }]),
        adapters: vec![Box::new(Broken)],
        ..FrameworkOptions::default()
    });
    let result = resolve_framework_edges(
        &adapters,
        &FrameworkEdgeContext {
            files: &[],
            root: root.path().to_str().unwrap(),
            test_file: "spec.ts",
        },
    );
    assert!(!result.complete);
    assert!(result.files.is_empty());
}

fn suite(id: &str, deps: &[&str], locks: &[&str]) -> TiaSuiteDescriptor {
    TiaSuiteDescriptor {
        adapter: "test".into(),
        depends_on: Some(deps.iter().map(|s| (*s).into()).collect()),
        file: format!("{id}.test.ts"),
        id: id.into(),
        project: "test".into(),
        resource_locks: Some(locks.iter().map(|s| (*s).into()).collect()),
        tags: None,
    }
}

#[test]
fn scheduler_overtakes_locked_suites_and_waits_for_dependencies() {
    let suites = [
        suite("a", &[], &["db"]),
        suite("b", &[], &["db"]),
        suite("c", &[], &["gpu"]),
        suite("d", &["a", "c"], &[]),
    ];
    let mut schedule = SuiteScheduler::new(&suites, 2).unwrap();
    let ids = |started: Vec<(usize, &TiaSuiteDescriptor)>| {
        started
            .into_iter()
            .map(|(index, _)| index)
            .collect::<Vec<_>>()
    };
    assert_eq!(ids(schedule.start_ready()), [0, 2]);
    schedule.finish(2).unwrap();
    assert!(schedule.start_ready().is_empty());
    schedule.finish(0).unwrap();
    assert_eq!(ids(schedule.start_ready()), [1, 3]);
    schedule.finish(3).unwrap();
    schedule.finish(1).unwrap();
    assert!(schedule.is_finished());
    let executed =
        execute_suites(&suites, 2, |suite| Ok(if suite.id == "a" { 17 } else { 0 })).unwrap();
    assert_eq!(executed.len(), 4);
    assert_eq!(aggregate_status(&executed), 17);
    assert!(SuiteScheduler::new(&[suite("a", &["b"], &[]), suite("b", &["a"], &[])], 2).is_err());
    assert!(SuiteScheduler::new(&suites, 0).is_err());
}
