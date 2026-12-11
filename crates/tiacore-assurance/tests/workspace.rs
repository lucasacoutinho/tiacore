use serde_json::{json, Value};
use std::{
    fs,
    sync::{Condvar, Mutex},
    time::Duration,
};
use tiacore_assurance::workspace::{
    load_workspace,
    runner::{LaneStatus, TiaWorkspaceResult},
    TiaWorkspaceLane, TiaWorkspaceOptions, TiaWorkspaceRunner,
};

fn lane(id: &str, dependencies: &[&str]) -> TiaWorkspaceLane {
    TiaWorkspaceLane {
        command: "mock".into(),
        id: id.into(),
        depends_on: dependencies.iter().map(|dep| (*dep).into()).collect(),
        ..TiaWorkspaceLane::default()
    }
}

#[test]
fn workspace_validates_unknown_dependencies_cycles_and_options() {
    for (lanes, error) in [
        (vec![lane("a", &["b"])], "depends on unknown lane b"),
        (vec![lane("a", &["a"])], "cycle includes a"),
        (
            vec![lane("a", &["b"]), lane("b", &["a"])],
            "cycle includes a",
        ),
        (
            vec![lane("a", &[]), lane("a", &[])],
            "duplicate or empty TIA workspace lane id",
        ),
    ] {
        let result = TiaWorkspaceRunner::new(TiaWorkspaceOptions {
            lanes,
            ..Default::default()
        });
        assert!(result.err().unwrap().to_string().contains(error));
    }
    for concurrency in [f64::NAN, f64::INFINITY, f64::NEG_INFINITY] {
        assert!(TiaWorkspaceRunner::new(TiaWorkspaceOptions {
            concurrency: Some(concurrency),
            ..Default::default()
        })
        .is_err());
    }
}

#[test]
fn workspace_runs_dependencies_first_with_receipt_in_config_order() {
    let options = TiaWorkspaceOptions {
        concurrency: Some(1.9),
        lanes: vec![
            lane("verify", &["build", "build"]),
            lane("build", &["prepare"]),
            lane("prepare", &[]),
        ],
        ..Default::default()
    };
    let order = Mutex::new(Vec::new());
    let runner = TiaWorkspaceRunner::new(options).unwrap();
    let outcome = runner
        .run_with(|lane, _| {
            order.lock().unwrap().push(lane.id.clone());
            Ok(json!({"status":0,"detail":lane.id}))
        })
        .unwrap();
    assert_eq!(*order.lock().unwrap(), ["prepare", "build", "verify"]);
    assert!(outcome.success);
    assert_eq!(outcome.lanes[0].id, "verify");
    assert_eq!(
        outcome.lanes[2].result.as_ref().unwrap()["detail"],
        "prepare"
    );
    assert!(runner.run_with(|_, _| Ok(Value::Null)).unwrap().success);
}

#[test]
fn workspace_serial_ties_follow_lane_id_in_either_config_order() {
    for ids in [["z", "a"], ["a", "z"]] {
        let runner = TiaWorkspaceRunner::new(TiaWorkspaceOptions {
            concurrency: Some(1.0),
            lanes: ids.map(|id| lane(id, &[])).to_vec(),
            ..Default::default()
        })
        .unwrap();
        let order = Mutex::new(Vec::new());
        let outcome = runner
            .run_with(|lane, _| {
                order.lock().unwrap().push(lane.id.clone());
                Ok(Value::Null)
            })
            .unwrap();
        assert_eq!(order.into_inner().unwrap(), ["a", "z"]);
        assert!(outcome.lanes.iter().map(|lane| lane.id.as_str()).eq(ids));
    }
}

#[test]
fn workspace_continues_independent_work_or_stops_it_according_to_fail_fast() {
    for fail_fast in [false, true] {
        let options = TiaWorkspaceOptions {
            concurrency: Some(1.0),
            fail_fast,
            lanes: vec![
                lane("build", &[]),
                lane("verify", &["build"]),
                lane("unit", &[]),
            ],
            ..Default::default()
        };
        let runner = TiaWorkspaceRunner::new(options).unwrap();
        let result = runner
            .run_with(|lane, _| Ok(json!({"success": lane.id != "build"})))
            .unwrap();
        assert!(!result.success);
        assert_eq!(result.lanes[0].status, LaneStatus::Failed);
        assert_eq!(result.lanes[1].status, LaneStatus::Blocked);
        assert_eq!(result.lanes[1].duration, 0.0);
        assert_eq!(
            result.lanes[1].error.as_deref(),
            Some("dependency build did not pass")
        );
        assert_eq!(
            result.lanes[2].status,
            if fail_fast {
                LaneStatus::Blocked
            } else {
                LaneStatus::Passed
            }
        );
        if fail_fast {
            assert_eq!(
                result.lanes[2].error.as_deref(),
                Some("workspace stopped after an earlier lane failed")
            );
        }
    }
}

#[test]
fn workspace_serializes_locks_while_independent_lanes_run_concurrently() {
    let mut first = lane("mobile-a", &[]);
    let mut second = lane("mobile-b", &[]);
    first.resource_locks = vec!["device".into()];
    second.resource_locks = first.resource_locks.clone();
    let options = TiaWorkspaceOptions {
        concurrency: Some(3.0),
        lanes: vec![first, second, lane("unit", &[])],
        ..Default::default()
    };
    let order = Mutex::new(Vec::new());
    let concurrent = Condvar::new();
    let result = TiaWorkspaceRunner::new(options)
        .unwrap()
        .run_with(|lane, _| {
            let mut started = order.lock().unwrap();
            started.push(lane.id.clone());
            concurrent.notify_all();
            if lane.id == "mobile-a" {
                let (started, _) = concurrent
                    .wait_timeout_while(started, Duration::from_secs(3), |order| {
                        !order.iter().any(|id| id == "unit")
                    })
                    .unwrap();
                assert!(
                    started.iter().any(|id| id == "unit"),
                    "unit lane could not run concurrently"
                );
                assert!(
                    !started.iter().any(|id| id == "mobile-b"),
                    "resource lock overlapped"
                );
            }
            Ok(json!({}))
        })
        .unwrap();
    let order = order.into_inner().unwrap();
    assert_eq!(order.last().unwrap(), "mobile-b");
    assert!(result.success);
}

#[cfg(unix)]
#[test]
fn workspace_loads_json_and_executes_real_commands_with_environment() {
    let directory = tempfile::tempdir().unwrap();
    let root = directory.path();
    fs::create_dir(root.join("package")).unwrap();
    let path = root.join("tiacore.workspace.json");
    fs::write(&path, json!({
        "concurrency": 1, "packages": [
            {"id":"after", "command":"/bin/sh", "arguments":["-c","test -f marker"], "dependsOn":["prep"], "cwd":"package"},
            {"id":"prep", "command":"/bin/sh", "arguments":["-c","test \"$TIA_LANE\" = yes && touch marker"], "cwd":"package", "environment":{"TIA_LANE":"yes"}},
            {"id":"status", "command":"/bin/sh", "arguments":["-c","exit 3"]},
            {"id":"signal", "command":"/bin/sh", "arguments":["-c","kill -KILL $$"]},
            {"id":"missing", "command":root.join("missing")}
        ]
    }).to_string()).unwrap();
    let result = load_workspace(path).unwrap().run().unwrap();
    assert!(!result.success);
    assert_eq!(result.lanes[0].result, Some(json!({"status":0})));
    assert_eq!(result.lanes[1].status, LaneStatus::Passed);
    assert_eq!(result.lanes[2].result, Some(json!({"status":3})));
    assert_eq!(result.lanes[3].result, Some(json!({"status":128})));
    assert_eq!(result.lanes[4].status, LaneStatus::Failed);
    assert!(result.lanes[4].result.is_none());
    assert!(result.lanes[4].error.is_some());
    let path = root.join("out/result.json");
    result.write(&path).unwrap();
    let text = fs::read_to_string(path).unwrap();
    assert!(text.ends_with('\n'));
    assert_eq!(text, result.format_json().unwrap());
    assert_eq!(
        serde_json::from_str::<TiaWorkspaceResult>(&text).unwrap(),
        result
    );
}

#[test]
fn workspace_empty_receipt_matches_reference_shape() {
    assert_eq!(
        TiaWorkspaceRunner::new(TiaWorkspaceOptions::default())
            .unwrap()
            .run()
            .unwrap()
            .format_json()
            .unwrap(),
        "{\n  \"lanes\": [],\n  \"success\": true\n}\n"
    );
}
