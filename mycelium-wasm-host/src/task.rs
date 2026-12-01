//! Task ownership for the crate's background tasks (ER5 PR 2).
//!
//! `tokio-util` is not a dependency, so there is no cancellation token: a task whose life is tied to an owner is held
//! by an [`AbortOnDrop`], so dropping the owner and stopping it are the same for that task.

/// Aborts its task when dropped. Hold one where a task must end with its owner — the egress proxy's naming task with
/// its listener, a stem's re-probe, `[[serve]]` and peer-serve tasks with the stem. An abort cancels the task at its
/// next await; work it handed to the blocking pool runs to its end.
pub(crate) struct AbortOnDrop(tokio::task::JoinHandle<()>);

impl AbortOnDrop {
    pub(crate) fn new(task: tokio::task::JoinHandle<()>) -> Self {
        Self(task)
    }

    /// A handle that outlives this guard, to see the task finish after the guard is gone.
    #[cfg(test)]
    pub(crate) fn abort_handle(&self) -> tokio::task::AbortHandle {
        self.0.abort_handle()
    }
}

impl Drop for AbortOnDrop {
    fn drop(&mut self) {
        self.0.abort();
    }
}
