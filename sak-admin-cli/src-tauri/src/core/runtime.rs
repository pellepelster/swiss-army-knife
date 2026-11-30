//! the async code the blocking code of sakadmin waits for: the checks, the provisioning and the
//! command line run on threads that may block, the requests of the providers are async

/// runs the future to its end on the runtime of this thread, else on a runtime of its own (the
/// tests). In an async task of a multi-thread runtime it uses `block_in_place`; in an async task
/// of a current-thread runtime (only a test) it panics
pub(crate) fn block_on<F: std::future::Future>(future: F) -> F::Output {
    match tokio::runtime::Handle::try_current() {
        Ok(handle) => match handle.runtime_flavor() {
            tokio::runtime::RuntimeFlavor::MultiThread => {
                tokio::task::block_in_place(|| handle.block_on(future))
            }
            _ => handle.block_on(future),
        },
        Err(_) => tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .expect("a runtime of its own")
            .block_on(future),
    }
}

/// runs `work`, which holds up its thread (e.g. an argon2id). In an async task of a multi-thread
/// runtime the other tasks of its worker go on meanwhile
pub(crate) fn blocking<T>(work: impl FnOnce() -> T) -> T {
    match tokio::runtime::Handle::try_current() {
        Ok(handle) if handle.runtime_flavor() == tokio::runtime::RuntimeFlavor::MultiThread => {
            tokio::task::block_in_place(work)
        }
        _ => work(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    async fn answer() -> u32 {
        tokio::task::yield_now().await;
        42
    }

    #[test]
    fn without_a_runtime_the_future_runs_on_one_of_its_own() {
        assert_eq!(block_on(answer()), 42);
    }

    #[test]
    fn blocking_work_runs_without_a_runtime_and_on_one_with_a_single_thread() {
        assert_eq!(blocking(|| 42), 42);
        let single = tokio::runtime::Builder::new_current_thread()
            .build()
            .unwrap();
        assert_eq!(single.block_on(async { blocking(|| 42) }), 42);
    }

    #[test]
    fn blocking_work_runs_in_a_blocking_task_too() {
        let runtime = tokio::runtime::Builder::new_multi_thread().build().unwrap();
        let blocked = runtime.block_on(runtime.spawn_blocking(|| blocking(|| 42)));
        assert_eq!(blocked.unwrap(), 42);
    }

    #[test]
    fn a_blocking_task_and_an_async_task_wait_on_the_runtime_of_their_thread() {
        let runtime = tokio::runtime::Builder::new_multi_thread()
            .worker_threads(2)
            .enable_all()
            .build()
            .unwrap();
        let blocking = runtime.block_on(runtime.spawn_blocking(|| block_on(answer())));
        assert_eq!(blocking.unwrap(), 42);
        let in_task = runtime.block_on(runtime.spawn(async { block_on(answer()) }));
        assert_eq!(in_task.unwrap(), 42);
    }
}
