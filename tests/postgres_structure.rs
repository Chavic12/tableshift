//! Table structure from the PostgreSQL catalog (`DATABASE_URL`, default `postgres://localhost/postgres`).
//! Everything runs inside a transaction that is rolled back.

use sqlx::{Connection, PgConnection};
use tableshift::db::TableRef;
use tableshift::db::postgres::{ColumnDetail, table_structure};

fn database_url() -> String {
    std::env::var("DATABASE_URL").unwrap_or_else(|_| "postgres://localhost/postgres".into())
}

fn table(name: &str) -> TableRef {
    TableRef {
        schema: "tableshift_test".into(),
        name: name.into(),
    }
}

async fn setup(conn: &mut PgConnection) {
    for sql in [
        "CREATE SCHEMA tableshift_test",
        "CREATE TABLE tableshift_test.customers (id int PRIMARY KEY)",
        r#"CREATE TABLE tableshift_test."Orders" (
            id bigserial PRIMARY KEY,
            customer_id int NOT NULL REFERENCES tableshift_test.customers(id) ON DELETE CASCADE,
            status text NOT NULL DEFAULT 'pending',
            "Note" varchar(20)
        )"#,
        r#"CREATE UNIQUE INDEX orders_status_note ON tableshift_test."Orders" (status, "Note")"#,
        "CREATE TABLE tableshift_test.bare (v text)",
        r#"COMMENT ON COLUMN tableshift_test."Orders".status IS 'Workflow state'"#,
        r#"CREATE INDEX orders_open ON tableshift_test."Orders" USING hash (customer_id) WHERE status <> 'done'"#,
    ] {
        sqlx::query(sqlx::AssertSqlSafe(sql))
            .execute(&mut *conn)
            .await
            .unwrap();
    }
}

#[tokio::test]
async fn lists_columns_with_type_nullability_default_and_key() {
    let mut conn = PgConnection::connect(&database_url()).await.unwrap();
    let mut tx = conn.begin().await.unwrap();
    setup(&mut tx).await;

    let structure = table_structure(&mut tx, &table("Orders")).await.unwrap();
    let col = |name: &str, data_type: &str, nullable, default: Option<&str>, is_primary_key| {
        ColumnDetail {
            name: name.into(),
            data_type: data_type.into(),
            nullable,
            default: default.map(Into::into),
            is_primary_key,
            comment: None,
            references: None,
            indexed: false,
        }
    };
    let customers = TableRef {
        schema: "tableshift_test".into(),
        name: "customers".into(),
    };
    assert_eq!(
        structure.columns,
        vec![
            ColumnDetail {
                indexed: true,
                ..col(
                    "id",
                    "bigint",
                    false,
                    Some(r#"nextval('tableshift_test."Orders_id_seq"'::regclass)"#),
                    true
                )
            },
            ColumnDetail {
                references: Some((customers, "id".into())),
                indexed: true,
                ..col("customer_id", "integer", false, None, false)
            },
            ColumnDetail {
                comment: Some("Workflow state".into()),
                indexed: true,
                ..col("status", "text", false, Some("'pending'::text"), false)
            },
            ColumnDetail {
                indexed: true,
                ..col("Note", "character varying(20)", true, None, false)
            },
        ]
    );
}

#[tokio::test]
async fn lists_indexes_with_their_definitions() {
    let mut conn = PgConnection::connect(&database_url()).await.unwrap();
    let mut tx = conn.begin().await.unwrap();
    setup(&mut tx).await;

    let structure = table_structure(&mut tx, &table("Orders")).await.unwrap();
    let names: Vec<(&str, bool, bool)> = structure
        .indexes
        .iter()
        .map(|ix| (ix.name.as_str(), ix.is_unique, ix.is_primary))
        .collect();
    assert_eq!(
        names,
        [
            ("Orders_pkey", true, true),
            ("orders_open", false, false),
            ("orders_status_note", true, false)
        ]
    );
    let ix = &structure.indexes[2];
    assert_eq!(
        (ix.columns.clone(), ix.method.as_str(), ix.predicate.clone()),
        (
            vec!["status".to_string(), r#""Note""#.to_string()],
            "btree",
            None
        )
    );
    let partial = &structure.indexes[1];
    assert_eq!(
        (partial.method.as_str(), partial.predicate.as_deref()),
        ("hash", Some("status <> 'done'::text"))
    );
    assert!(
        structure.indexes[2]
            .definition
            .ends_with(r#"USING btree (status, "Note")"#),
        "{}",
        structure.indexes[2].definition
    );
}

#[tokio::test]
async fn lists_foreign_keys_with_their_definitions() {
    let mut conn = PgConnection::connect(&database_url()).await.unwrap();
    let mut tx = conn.begin().await.unwrap();
    setup(&mut tx).await;

    let structure = table_structure(&mut tx, &table("Orders")).await.unwrap();
    assert_eq!(structure.foreign_keys.len(), 1);
    assert_eq!(structure.foreign_keys[0].name, "Orders_customer_id_fkey");
    assert_eq!(
        structure.foreign_keys[0].definition,
        "FOREIGN KEY (customer_id) REFERENCES tableshift_test.customers(id) ON DELETE CASCADE"
    );
    let fk = &structure.foreign_keys[0];
    assert_eq!(fk.columns, ["customer_id"]);
    assert_eq!(
        fk.target,
        TableRef {
            schema: "tableshift_test".into(),
            name: "customers".into()
        }
    );
    assert_eq!(fk.target_columns, ["id"]);
    // NO ACTION is the default and left out.
    assert_eq!(
        (fk.on_delete.as_deref(), fk.on_update.as_deref()),
        (Some("CASCADE"), None)
    );
}

#[tokio::test]
async fn lists_the_tables_that_reference_this_one() {
    let mut conn = PgConnection::connect(&database_url()).await.unwrap();
    let mut tx = conn.begin().await.unwrap();
    setup(&mut tx).await;

    let structure = table_structure(&mut tx, &table("customers")).await.unwrap();
    assert_eq!(structure.referenced_by.len(), 1);
    let incoming = &structure.referenced_by[0];
    assert_eq!(incoming.table, table("Orders"));
    assert_eq!(
        (incoming.columns.clone(), incoming.target_columns.clone()),
        (vec!["customer_id".to_string()], vec!["id".to_string()])
    );
    assert!(
        table_structure(&mut tx, &table("bare"))
            .await
            .unwrap()
            .referenced_by
            .is_empty()
    );
}

#[tokio::test]
async fn table_without_keys_or_indexes_has_empty_sections() {
    let mut conn = PgConnection::connect(&database_url()).await.unwrap();
    let mut tx = conn.begin().await.unwrap();
    setup(&mut tx).await;

    let structure = table_structure(&mut tx, &table("bare")).await.unwrap();
    assert_eq!(structure.columns.len(), 1);
    assert!(structure.indexes.is_empty());
    assert!(structure.foreign_keys.is_empty());
}

#[tokio::test]
async fn table_details_report_sizes_and_comment() {
    use tableshift::db::postgres::table_details;
    let mut conn = PgConnection::connect(&database_url()).await.unwrap();
    let mut tx = conn.begin().await.unwrap();
    setup(&mut tx).await;
    sqlx::query(r#"COMMENT ON TABLE tableshift_test."Orders" IS 'Customer orders'"#)
        .execute(&mut *tx)
        .await
        .unwrap();

    let details = table_details(&mut tx, &table("Orders")).await.unwrap();
    assert_eq!(details.comment.as_deref(), Some("Customer orders"));
    // Sizes come from pg_size_pretty, e.g. "16 kB"; an empty table with indexes still has some.
    for size in [&details.total_size, &details.data_size, &details.index_size] {
        assert!(
            size.ends_with("bytes") || size.ends_with("kB") || size.ends_with("MB"),
            "{size}"
        );
    }

    let bare = table_details(&mut tx, &table("bare")).await.unwrap();
    assert_eq!(bare.comment, None);
}

#[tokio::test]
async fn foreign_key_links_map_columns_to_referenced_tables() {
    use tableshift::db::postgres::{ForeignKeyLink, foreign_key_links};
    let mut conn = PgConnection::connect(&database_url()).await.unwrap();
    let mut tx = conn.begin().await.unwrap();
    setup(&mut tx).await;
    for sql in [
        "CREATE SCHEMA tableshift_ref",
        "CREATE TABLE tableshift_ref.regions (code text, country text, PRIMARY KEY (code, country))",
        "CREATE TABLE tableshift_test.shops (id int PRIMARY KEY, owner_id int REFERENCES tableshift_test.customers(id), \
            region text, country text, FOREIGN KEY (region, country) REFERENCES tableshift_ref.regions (code, country))",
    ] {
        sqlx::query(sqlx::AssertSqlSafe(sql))
            .execute(&mut *tx)
            .await
            .unwrap();
    }

    let links = foreign_key_links(&mut tx, &table("shops")).await.unwrap();
    let link = |columns: &[&str], schema: &str, name: &str, ref_columns: &[&str]| ForeignKeyLink {
        columns: columns.iter().map(|c| c.to_string()).collect(),
        referenced: TableRef {
            schema: schema.into(),
            name: name.into(),
        },
        referenced_columns: ref_columns.iter().map(|c| c.to_string()).collect(),
    };
    assert_eq!(
        links,
        vec![
            link(&["owner_id"], "tableshift_test", "customers", &["id"]),
            link(
                &["region", "country"],
                "tableshift_ref",
                "regions",
                &["code", "country"]
            ),
        ]
    );
    assert!(
        foreign_key_links(&mut tx, &table("bare"))
            .await
            .unwrap()
            .is_empty()
    );
}
