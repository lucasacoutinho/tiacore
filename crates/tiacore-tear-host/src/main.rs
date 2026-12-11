mod coverage;
mod lifecycle;
mod partition;
mod retention;
mod selection;

fn main() -> std::io::Result<()> {
    tear_host::serve_tests(vec![
        lifecycle::test::<coverage::Coverage>(),
        lifecycle::test::<selection::SelectionUpdate>(),
        lifecycle::test::<partition::Partition>(),
        lifecycle::test::<retention::Retention>(),
    ])
}
