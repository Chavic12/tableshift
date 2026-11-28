//! Cancelling a running editor query (`DATABASE_URL`, default `postgres://localhost/postgres`).

use std::time::{Duration, Instant};

use sqlx::postgres::PgPoolOptions;
use tableshift::db::errors::describe;
use tableshift::db::postgres::run_query_cancellable;
use tokio::sync::oneshot;

fn database_url() -> String {
    std::env::var("DATABASE_URL").unwrap_or_else(|_| "postgres://localhost/postgres".into())
}

async fn pool() -> sqlx::PgPool {
    PgPoolOptions::new()
        .max_connections(2)
        .connect(&database_url())
        .await
        .unwrap()
}

#[tokio::test]
async fn cancel_stops_a_running_query_and_the_pool_keeps_working() {
    let pool = pool().await;
    let (cancel, signal) = oneshot::channel();
    let started = Instant::now();
    let running = tokio::spawn({
        let pool = pool.clone();
        async move { run_query_cancellable(&pool, "SELECT pg_sleep(10)", 100, signal).await }
    });

    tokio::time::sleep(Duration::from_millis(300)).await;
    cancel.send(()).unwrap();
    let err = running.await.unwrap().unwrap_err();

    assert!(
        started.elapsed() < Duration::from_secs(5),
        "took {:?}",
        started.elapsed()
    );
    assert_eq!(describe(&err), "Query cancelled.");
    let outcome = run_query_cancellable(&pool, "SELECT 1 AS ok", 100, oneshot::channel().1)
        .await
        .unwrap();
    assert_eq!(outcome.page.rows, vec![vec![Some("1".to_string())]]);
}

#[tokio::test]
async fn without_a_cancel_the_query_finishes_normally() {
    let pool = pool().await;
    let (_cancel, signal) = oneshot::channel::<()>();
    let outcome = run_query_cancellable(&pool, "SELECT 2 AS n", 100, signal)
        .await
        .unwrap();
    assert_eq!(outcome.page.columns, ["n"]);
}

#[tokio::test]
async fn dropping_the_cancel_handle_does_not_cancel() {
    let pool = pool().await;
    let (cancel, signal) = oneshot::channel::<()>();
    drop(cancel);
    let outcome = run_query_cancellable(&pool, "SELECT pg_sleep(0.2), 3 AS n", 100, signal)
        .await
        .unwrap();
    assert_eq!(outcome.page.rows[0][1].as_deref(), Some("3"));
}
