//! Importing CSV files into a table.

use tableshift::import::{CsvFile, duplicate_targets, match_columns, with_file_lines};

#[test]
fn header_rows_and_preview_are_read_with_bom_and_crlf() {
    let bytes =
        "\u{feff}id,\"name, full\",note\r\n1,Ann,\r\n2,\"Bo, B\",\"\"\r\n3,Cy,x\r\n".as_bytes();
    let file = CsvFile::parse(bytes).unwrap();
    assert_eq!(file.header, ["id", "name, full", "note"]);
    assert_eq!(file.row_count, 3);
    assert_eq!(file.preview[1], ["2", "Bo, B", ""]);
    // The data handed to COPY starts right after the header record.
    assert!(
        std::str::from_utf8(&bytes[file.data_offset..])
            .unwrap()
            .starts_with("1,Ann,")
    );
}

#[test]
fn a_blank_first_row_is_kept_in_lf_and_crlf_files() {
    // A one-column file whose first value is NULL starts its data with a blank line.
    for text in ["v\n\nx\n", "v\r\n\r\nx\r\n"] {
        let file = CsvFile::parse(text.as_bytes()).unwrap();
        let rest = &text[file.data_offset..];
        assert!(
            rest.starts_with('\n') || rest.starts_with("\r\n"),
            "{text:?} -> {rest:?}"
        );
    }
}

#[test]
fn preview_keeps_at_most_five_rows() {
    let mut text = String::from("n\n");
    for i in 0..20 {
        text.push_str(&format!("{i}\n"));
    }
    let file = CsvFile::parse(text.as_bytes()).unwrap();
    assert_eq!((file.preview.len(), file.row_count), (5, 20));
}

#[test]
fn empty_files_are_rejected_and_header_only_has_no_rows() {
    assert_eq!(CsvFile::parse(b"").unwrap_err(), "The file is empty");
    assert_eq!(CsvFile::parse(b"a,b\n").unwrap().row_count, 0);
}

#[test]
fn columns_match_exactly_then_ignoring_case() {
    let table = vec!["id".to_string(), "Name".to_string(), "email".to_string()];
    let header = vec!["ID".to_string(), "Name".to_string(), "phone".to_string()];
    assert_eq!(
        match_columns(&header, &table),
        [Some("id".to_string()), Some("Name".to_string()), None]
    );
}

fn data(text: &str, file: &CsvFile) -> String {
    text[file.data_offset..file.data_end].to_string()
}

#[test]
fn in_a_one_column_file_blank_lines_are_null_rows() {
    // COPY reads a blank line as one NULL value, so preview and count must too.
    let text = "v\n\nx\n\n";
    let file = CsvFile::parse(text.as_bytes()).unwrap();
    assert_eq!(file.row_count, 3);
    assert_eq!(
        file.preview,
        [
            vec![String::new()],
            vec!["x".to_string()],
            vec![String::new()]
        ]
    );
    assert_eq!(data(text, &file), "\nx\n\n");
}

#[test]
fn trailing_blank_lines_are_left_out_when_there_are_several_columns() {
    let text = "a,b\r\n1,2\r\n\r\n\n";
    let file = CsvFile::parse(text.as_bytes()).unwrap();
    assert_eq!(file.row_count, 1);
    assert_eq!(data(text, &file), "1,2\r\n");
}

#[test]
fn a_blank_line_between_rows_names_its_file_line() {
    let err = CsvFile::parse(b"a,b\n1,2\n\n3,4\n").unwrap_err();
    assert_eq!(err, "Line 3 is empty: remove it or fill it in");
}

#[test]
fn blank_lines_inside_a_quoted_value_are_data() {
    let text = "a\n\"x\n\ny\"\n";
    let file = CsvFile::parse(text.as_bytes()).unwrap();
    assert_eq!(file.row_count, 1);
    assert_eq!(file.preview, [vec!["x\n\ny".to_string()]]);
}

#[test]
fn copy_errors_name_the_line_of_the_file() {
    // COPY counts from the first data line; the header (here two lines) comes before it.
    let file = CsvFile::parse(b"\"multi\nline\",b\n1,2\n").unwrap();
    assert_eq!(file.header_lines, 2);
    let err =
        "invalid input syntax for type integer: \"old\"\nCOPY people, line 2, column age: \"old\"";
    assert_eq!(
        with_file_lines(err, file.header_lines),
        "invalid input syntax for type integer: \"old\"\nCOPY people, line 4, column age: \"old\""
    );
    assert_eq!(with_file_lines("connection closed", 1), "connection closed");
}

#[test]
fn two_file_columns_filling_the_same_table_column_are_flagged() {
    let mapping = [
        Some("name".to_string()),
        None,
        Some("name".to_string()),
        Some("age".to_string()),
    ];
    assert_eq!(duplicate_targets(&mapping), [true, false, true, false]);
}

mod database {
    use sqlx::{Connection, PgConnection};
    use tableshift::db::TableRef;
    use tableshift::db::postgres::import_csv;
    use tableshift::export::write_csv;
    use tableshift::import::CsvFile;

    fn database_url() -> String {
        std::env::var("DATABASE_URL").unwrap_or_else(|_| "postgres://localhost/postgres".into())
    }

    async fn setup(conn: &mut PgConnection) -> TableRef {
        for sql in [
            "CREATE SCHEMA tableshift_test",
            "CREATE TABLE tableshift_test.people (id serial PRIMARY KEY, name text NOT NULL, note text, age int)",
        ] {
            sqlx::query(sqlx::AssertSqlSafe(sql))
                .execute(&mut *conn)
                .await
                .unwrap();
        }
        TableRef {
            schema: "tableshift_test".into(),
            name: "people".into(),
        }
    }

    #[tokio::test]
    async fn a_file_from_our_exporter_imports_back_exactly() {
        let mut conn = PgConnection::connect(&database_url()).await.unwrap();
        let mut tx = conn.begin().await.unwrap();
        let table = setup(&mut tx).await;

        let columns = vec!["name".to_string(), "note".to_string(), "age".to_string()];
        let rows = vec![
            vec![Some("Ann, A".to_string()), None, Some("30".to_string())],
            vec![Some("say \"hi\"".to_string()), Some(String::new()), None],
            vec![
                Some("two\nlines".to_string()),
                Some("ñandú".to_string()),
                Some("5".to_string()),
            ],
        ];
        let mut bytes = Vec::new();
        write_csv(&mut bytes, &columns, &rows).unwrap();
        let file = CsvFile::parse(&bytes).unwrap();

        let count = import_csv(
            &mut tx,
            &table,
            &columns,
            &bytes[file.data_offset..file.data_end],
        )
        .await
        .unwrap();
        assert_eq!(count, 3);

        let stored: Vec<(String, Option<String>, Option<i32>)> =
            sqlx::query_as("SELECT name, note, age FROM tableshift_test.people ORDER BY id")
                .fetch_all(&mut *tx)
                .await
                .unwrap();
        assert_eq!(
            stored,
            vec![
                ("Ann, A".into(), None, Some(30)),
                ("say \"hi\"".into(), Some(String::new()), None),
                ("two\nlines".into(), Some("ñandú".into()), Some(5)),
            ]
        );
    }

    #[tokio::test]
    async fn a_bad_row_imports_nothing_and_names_the_line() {
        let mut conn = PgConnection::connect(&database_url()).await.unwrap();
        let mut tx = conn.begin().await.unwrap();
        let table = setup(&mut tx).await;
        let columns = vec!["name".to_string(), "age".to_string()];

        let err = import_csv(&mut tx, &table, &columns, b"Ann,30\nBo,old\n")
            .await
            .unwrap_err();
        assert!(err.contains("line 2"), "{err}");
        let count: i64 = sqlx::query_scalar("SELECT count(*) FROM tableshift_test.people")
            .fetch_one(&mut *tx)
            .await
            .unwrap();
        assert_eq!(count, 0);
    }

    #[tokio::test]
    async fn a_one_column_file_imports_as_many_rows_as_the_preview_counts() {
        let mut conn = PgConnection::connect(&database_url()).await.unwrap();
        let mut tx = conn.begin().await.unwrap();
        let table = setup(&mut tx).await;
        sqlx::query("ALTER TABLE tableshift_test.people ALTER name DROP NOT NULL")
            .execute(&mut *tx)
            .await
            .unwrap();
        let columns = vec!["note".to_string()];
        let mut bytes = Vec::new();
        write_csv(
            &mut bytes,
            &columns,
            &[vec![None], vec![Some("x".into())], vec![None]],
        )
        .unwrap();
        let file = CsvFile::parse(&bytes).unwrap();

        let count = import_csv(
            &mut tx,
            &table,
            &columns,
            &bytes[file.data_offset..file.data_end],
        )
        .await
        .unwrap();
        assert_eq!((count, file.row_count), (3, 3));
    }

    #[tokio::test]
    async fn trailing_blank_lines_do_not_break_a_several_column_import() {
        let mut conn = PgConnection::connect(&database_url()).await.unwrap();
        let mut tx = conn.begin().await.unwrap();
        let table = setup(&mut tx).await;
        let columns = vec!["name".to_string(), "age".to_string()];
        let bytes = b"name,age\nAnn,30\n\n\n";
        let file = CsvFile::parse(bytes).unwrap();

        let count = import_csv(
            &mut tx,
            &table,
            &columns,
            &bytes[file.data_offset..file.data_end],
        )
        .await
        .unwrap();
        assert_eq!(count, 1);
    }
}
