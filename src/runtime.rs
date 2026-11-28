use std::sync::OnceLock;

/// sqlx needs a Tokio runtime; GPUI has its own executor, so database work
/// runs on this dedicated runtime and the UI awaits the resulting handles.
pub fn db_runtime() -> &'static tokio::runtime::Runtime {
    static RUNTIME: OnceLock<tokio::runtime::Runtime> = OnceLock::new();
    RUNTIME.get_or_init(|| {
        tokio::runtime::Builder::new_multi_thread()
            .worker_threads(2)
            .enable_all()
            .build()
            .expect("failed to start database runtime")
    })
}
