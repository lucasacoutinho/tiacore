mod artifact;
mod coverage;
mod engine_lifecycle;
mod graph_fixture;
mod lifecycle;
mod partition;
mod retention;
mod selection;
mod store_commit;

fn main() -> std::io::Result<()> {
    tear_host::serve_tests(vec![
        lifecycle::test::<coverage::Coverage>(),
        lifecycle::test::<selection::SelectionUpdate>(),
        lifecycle::test::<partition::Partition>(),
        lifecycle::test::<retention::Retention>(),
        lifecycle::test::<store_commit::StoreCommit>(),
        lifecycle::test::<artifact::Artifacts>(),
        lifecycle::test::<engine_lifecycle::EngineLifecycle>(),
    ])
}
