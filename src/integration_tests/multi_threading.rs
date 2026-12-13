//! Guards against silently losing parallelism through bevy's feature flags.

#[cfg(test)]
pub mod tests {
    use bevy::tasks::TaskPoolBuilder;

    /// Without bevy's `multi_threaded` feature, task pools compile to a single-threaded
    /// fallback and every `par_iter` in AtomECS runs serially, with no error or warning.
    #[test]
    fn test_bevy_task_pools_are_multi_threaded() {
        let pool = TaskPoolBuilder::new().num_threads(2).build();
        assert_eq!(pool.thread_num(), 2);
    }
}
