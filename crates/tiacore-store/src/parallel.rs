use std::thread;

pub(crate) fn try_map<T: Send, U: Send, E: Send>(
    items: Vec<T>,
    work: impl Fn(T) -> Result<U, E> + Sync,
) -> Result<Vec<U>, E> {
    let workers = thread::available_parallelism()
        .map_or(1, usize::from)
        .min(8)
        .min(items.len());
    if workers < 2 {
        return items.into_iter().map(work).collect();
    }
    let mut batches: Vec<_> = (0..workers).map(|_| Vec::new()).collect();
    for (index, item) in items.into_iter().enumerate() {
        batches[index % workers].push(item);
    }

    thread::scope(|scope| {
        let tasks: Vec<_> = batches
            .into_iter()
            .map(|batch| {
                let work = &work;
                scope.spawn(move || batch.into_iter().map(work).collect::<Result<Vec<_>, _>>())
            })
            .collect();
        let mut values = Vec::new();
        for task in tasks {
            values.extend(task.join().expect("segment worker panicked")?);
        }
        Ok(values)
    })
}
