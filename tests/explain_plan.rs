//! Reading EXPLAIN (ANALYZE, FORMAT JSON) output, and running it safely.

use tableshift::explain::parse_plan;

const PLAN: &str = r#"[{
  "Plan": {
    "Node Type": "Hash Join", "Join Type": "Inner", "Hash Cond": "(o.customer_id = c.id)",
    "Plan Rows": 100, "Actual Total Time": 10.0, "Actual Rows": 120.00, "Actual Loops": 1,
    "Plans": [
      {"Node Type": "Seq Scan", "Relation Name": "orders", "Alias": "o", "Filter": "(status = 'paid'::text)",
       "Plan Rows": 5, "Actual Total Time": 6.0, "Actual Rows": 5000.00, "Actual Loops": 1},
      {"Node Type": "Hash", "Plan Rows": 50, "Actual Total Time": 1.5, "Actual Rows": 50.00, "Actual Loops": 1,
       "Plans": [
         {"Node Type": "Index Scan", "Relation Name": "customers", "Alias": "c", "Index Name": "customers_pkey",
          "Plan Rows": 50, "Actual Total Time": 0.5, "Actual Rows": 25.00, "Actual Loops": 2}
       ]}
    ]
  },
  "Planning Time": 0.25,
  "Execution Time": 10.4
}]"#;

#[test]
fn plan_flattens_in_order_with_depth_and_readable_labels() {
    let explain = parse_plan(PLAN).unwrap();
    let rows: Vec<(usize, &str)> = explain
        .nodes
        .iter()
        .map(|n| (n.depth, n.label.as_str()))
        .collect();
    assert_eq!(
        rows,
        [
            (0, "Hash Join (Inner)"),
            (1, "Seq Scan on orders o"),
            (1, "Hash"),
            (2, "Index Scan using customers_pkey on customers c"),
        ]
    );
    assert_eq!(
        explain.nodes[0].detail.as_deref(),
        Some("Hash Cond: (o.customer_id = c.id)")
    );
    assert_eq!(
        explain.nodes[1].detail.as_deref(),
        Some("Filter: (status = 'paid'::text)")
    );
    assert_eq!((explain.planning_ms, explain.execution_ms), (0.25, 10.4));
}

#[test]
fn self_time_excludes_children_and_counts_loops() {
    let explain = parse_plan(PLAN).unwrap();
    let self_ms: Vec<f64> = explain.nodes.iter().map(|n| n.self_ms).collect();
    // Join: 10 - (6 + 1.5); Hash: 1.5 - 0.5×2 loops; Index Scan: 0.5×2.
    assert_eq!(self_ms, [2.5, 6.0, 0.5, 1.0]);
    assert_eq!(explain.nodes[3].actual_rows, 50.0);
}

#[test]
fn row_misestimates_of_ten_times_or_more_are_flagged() {
    let explain = parse_plan(PLAN).unwrap();
    let flagged: Vec<bool> = explain.nodes.iter().map(|n| n.misestimated()).collect();
    // orders: estimated 5, got 5000.
    assert_eq!(flagged, [false, true, false, false]);
}

#[test]
fn shares_of_execution_time() {
    let explain = parse_plan(PLAN).unwrap();
    let share = explain.nodes[1].share(explain.execution_ms);
    assert!((share - 6.0 / 10.4).abs() < 1e-9);
}

#[test]
fn malformed_output_is_an_error() {
    assert!(parse_plan("not json").is_err());
    assert!(parse_plan("[]").is_err());
}

mod database {
    use sqlx::{Connection, PgConnection};
    use tableshift::db::postgres::explain_query;

    fn database_url() -> String {
        std::env::var("DATABASE_URL").unwrap_or_else(|_| "postgres://localhost/postgres".into())
    }

    #[tokio::test]
    async fn explain_analyze_runs_the_statement_but_rolls_it_back() {
        let mut conn = PgConnection::connect(&database_url()).await.unwrap();
        let mut tx = conn.begin().await.unwrap();
        sqlx::query("CREATE TEMP TABLE explain_t (id int)")
            .execute(&mut *tx)
            .await
            .unwrap();
        sqlx::query("INSERT INTO explain_t SELECT generate_series(1, 10)")
            .execute(&mut *tx)
            .await
            .unwrap();

        let explain = explain_query(&mut tx, "DELETE FROM explain_t WHERE id > 3;")
            .await
            .unwrap();
        assert!(
            explain.nodes[0].label.starts_with("Delete on explain_t"),
            "{:?}",
            explain.nodes[0].label
        );

        let left: i64 = sqlx::query_scalar("SELECT count(*) FROM explain_t")
            .fetch_one(&mut *tx)
            .await
            .unwrap();
        assert_eq!(left, 10, "EXPLAIN ANALYZE must not keep its changes");
    }

    #[tokio::test]
    async fn explain_refuses_several_statements_so_a_commit_cannot_escape_the_rollback() {
        // No outer transaction: a COMMIT here would really commit.
        let mut conn = PgConnection::connect(&database_url()).await.unwrap();
        sqlx::query("CREATE TEMP TABLE explain_c (v int)")
            .execute(&mut conn)
            .await
            .unwrap();
        sqlx::query("INSERT INTO explain_c VALUES (1)")
            .execute(&mut conn)
            .await
            .unwrap();

        let err = explain_query(&mut conn, "UPDATE explain_c SET v = 2; COMMIT")
            .await
            .unwrap_err();
        assert_eq!(err, "EXPLAIN runs one statement at a time: select just one");
        let v: i32 = sqlx::query_scalar("SELECT v FROM explain_c")
            .fetch_one(&mut conn)
            .await
            .unwrap();
        assert_eq!(v, 1);
    }

    #[tokio::test]
    async fn statements_that_cannot_be_explained_report_the_error() {
        let mut conn = PgConnection::connect(&database_url()).await.unwrap();
        let err = explain_query(&mut conn, "CREATE TABLE nope (id int)")
            .await
            .unwrap_err();
        assert!(err.contains("syntax error"), "{err}");
    }
}
