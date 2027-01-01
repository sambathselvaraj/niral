//! Runs against real databases. PostgreSQL comes from `docker compose up -d`, or from
//! REPORTER_TEST_DB_PORT and REPORTER_DB_PASSWORD.

use chrono::NaiveDate;
use reporter_data::{
    DataError, Limits, Param, Params, Server, Tls, files, mysql, postgres, sqlite, sqlserver,
};
use reporter_engine::model::DataType;
use reporter_engine::value::{DataTable, Value};
use reporter_engine::{Control, ParamValue};
use std::path::PathBuf;
use std::sync::Arc;
use std::time::{Duration, Instant};

fn dec(text: &str) -> Value {
    Value::Decimal(text.parse().unwrap())
}

fn text(t: &str) -> Value {
    Value::Text(t.into())
}

fn day(d: u32) -> Value {
    Value::Date(NaiveDate::from_ymd_opt(2026, 1, d).unwrap())
}

fn at(d: u32, h: u32) -> Value {
    Value::DateTime(NaiveDate::from_ymd_opt(2026, 1, d).unwrap().and_hms_opt(h, 0, 0).unwrap())
}

fn params() -> Params {
    let param = |data_type, value| Param { data_type, value };
    let one = ParamValue::One;
    let many = ParamValue::Many;
    Params::from([
        ("id".into(), param(DataType::Integer, one(Value::Int(2)))),
        ("none".into(), param(DataType::Integer, one(Value::Null))),
        ("ids".into(), param(DataType::Integer, many(vec![Value::Int(1), Value::Int(3)]))),
        ("empty".into(), param(DataType::Integer, many(vec![]))),
        ("names".into(), param(DataType::Text, many(vec![text("a"), text("it's")]))),
        ("evil".into(), param(DataType::Text, one(text("x' OR '1'='1")))),
        ("day".into(), param(DataType::Date, one(day(2)))),
        ("rate".into(), param(DataType::Decimal, one(dec("0.1")))),
    ])
}

fn rows(table: DataTable) -> Vec<Vec<Value>> {
    table.rows().to_vec()
}

mod pg {
    use super::*;

    fn settings() -> Server {
        let port = std::env::var("REPORTER_TEST_DB_PORT").map_or(5460, |p| p.parse().unwrap());
        Server {
            host: "127.0.0.1".into(),
            port,
            database: "reporter".into(),
            user: "reporter".into(),
            tls: Tls::Prefer,
        }
    }

    fn password() -> String {
        std::env::var("REPORTER_DB_PASSWORD").unwrap_or_else(|_| "reporter-dev".into())
    }

    async fn run_with(sql: &str, limits: Limits) -> Result<DataTable, DataError> {
        let tz = chrono_tz::Asia::Kolkata;
        postgres::query(&settings(), &password(), sql, &params(), limits, tz).await
    }

    async fn run(sql: &str) -> Result<DataTable, DataError> {
        run_with(sql, Limits::default()).await
    }

    #[tokio::test]
    async fn types() {
        let table = run("SELECT true AS b, 1::int2 AS i2, 2::int4 AS i4, 3::int8 AS i8, \
             0.1::float4 AS f4, 0.1::float8 AS f8, 1234.50::numeric(10,2) AS n, \
             'x'::varchar AS v, 'c'::bpchar AS c, date '2026-01-02' AS d, \
             timestamp '2026-01-02 03:00' AS ts, timestamptz '2026-01-02 03:30+00' AS tz, \
             time '04:05' AS t, '{\"a\":1}'::jsonb AS j, \
             '6f1b2c3d-0000-4000-8000-000000000000'::uuid AS u, NULL::int AS nothing")
        .await
        .unwrap();
        let expected = [
            Value::Bool(true),
            Value::Int(1),
            Value::Int(2),
            Value::Int(3),
            dec("0.1"),
            dec("0.1"),
            dec("1234.50"),
            text("x"),
            text("c"),
            day(2),
            at(2, 3),
            at(2, 9), // 03:30 UTC is 09:00 in India.
            text("04:05:00"),
            text("{\"a\":1}"),
            text("6f1b2c3d-0000-4000-8000-000000000000"),
            Value::Null,
        ];
        assert_eq!(table.rows()[0], expected);
        assert_eq!(table.columns()[6].data_type, DataType::Decimal);
        // Column types are known even without rows.
        let empty = run("SELECT 1::numeric AS n WHERE false").await.unwrap();
        assert_eq!(empty.columns()[0].data_type, DataType::Decimal);
    }

    /// What a report shows as January 2 must be what it finds for January 2.
    #[tokio::test]
    async fn days_are_those_of_the_report() {
        let sql = "SELECT id, at FROM (VALUES (1, timestamptz '2026-01-01 18:00+00'), \
             (2, timestamptz '2026-01-01 20:00+00'), (3, timestamptz '2026-01-02 20:00+00')) \
             AS t(id, at) WHERE at >= :day AND at < :day + 1";
        let found = rows(run(sql).await.unwrap());
        let shown = NaiveDate::from_ymd_opt(2026, 1, 2).unwrap().and_hms_opt(1, 30, 0).unwrap();
        assert_eq!(found, [vec![Value::Int(2), Value::DateTime(shown)]]);
    }

    #[tokio::test]
    async fn decimals_are_exact_or_refused() {
        for number in [
            "0",
            "-0.05",
            "12345678901234567890.12345678",
            "0.0000000000000000000000000001",
            "79228162514264337593543950335",
            "100000000",
            "10000.0001",
            "1.10",
        ] {
            let table = run(&format!("SELECT {number}::numeric AS n")).await.unwrap();
            assert_eq!(table.rows()[0][0], dec(number), "{number}");
            assert_eq!(table.rows()[0][0].to_plain_text(), number);
        }
        for number in ["1234567890.12345678901234567890123", "1e40", "'NaN'", "'Infinity'"] {
            let error = run(&format!("SELECT {number}::numeric AS n")).await.unwrap_err();
            assert!(error.to_string().starts_with("row 1, column \"n\""), "{number}: {error}");
        }
    }

    #[tokio::test]
    async fn parameters() {
        let list = "(VALUES (1,'a'),(2,'b'),(3,'it''s')) AS t(id, name)";
        for (condition, expected) in [
            ("id = :id", vec![2]),
            ("id = :none", vec![]),
            (":none::int IS NULL AND id = :id", vec![2]),
            ("id = ANY(:ids)", vec![1, 3]),
            ("id = ANY(:empty)", vec![]),
            ("name = ANY(:names)", vec![1, 3]),
            ("name = :evil", vec![]),
            ("id * :rate = 0.2", vec![2]),
            ("date '2026-01-01' + id = :day", vec![1]),
            ("name <> ':id' AND id = :id -- :id", vec![2]),
        ] {
            let table = run(&format!("SELECT id FROM {list} WHERE {condition}\nORDER BY id")).await;
            let found: Vec<_> = rows(table.unwrap_or_else(|e| panic!("{condition}: {e}")));
            let expected: Vec<_> = expected.into_iter().map(|i| vec![Value::Int(i)]).collect();
            assert_eq!(found, expected, "{condition}");
        }
    }

    #[tokio::test]
    async fn writes_and_escapes_are_refused() {
        for sql in [
            "CREATE TABLE reporter_escape (x int)",
            "COMMIT",
            "SELECT 1 AS a; CREATE TABLE reporter_escape (x int)",
            "SELECT 1 AS a; COMMIT; CREATE TABLE reporter_escape (x int)",
            "WITH w AS (SELECT set_config('transaction_read_only', 'off', false)) SELECT * FROM w",
        ] {
            let result = run(sql).await;
            assert!(result.is_err(), "{sql}: {result:?}");
        }
        let left =
            run("SELECT count(*) AS n FROM pg_class WHERE relname = 'reporter_escape'").await;
        assert_eq!(rows(left.unwrap()), [[Value::Int(0)]]);
    }

    #[tokio::test]
    async fn limits() {
        let quick = Limits { timeout: Duration::from_millis(300), ..Default::default() };
        let started = Instant::now();
        let result = run_with("SELECT 1 AS a FROM pg_sleep(20)", quick).await;
        assert!(matches!(result, Err(DataError::TimedOut(_))), "{result:?}");
        assert!(started.elapsed() < Duration::from_secs(5));

        let few = Limits { rows: 10, ..Default::default() };
        let result = run_with("SELECT * FROM generate_series(1, 11) AS n", few).await;
        assert!(matches!(result, Err(DataError::TooManyRows(10))));
        assert!(run_with("SELECT * FROM generate_series(1, 10) AS n", few).await.is_ok());
    }

    #[tokio::test]
    async fn clear_errors() {
        let unsupported = run("SELECT int4range(1, 2) AS r").await.unwrap_err().to_string();
        assert!(unsupported.contains("column \"r\" has the type INT4RANGE"), "{unsupported}");
        let missing = run("SELECT nope").await.unwrap_err().to_string();
        assert!(missing.contains("column \"nope\" does not exist"), "{missing}");
        let twice = run("SELECT 1 AS a, 2 AS a").await.unwrap_err().to_string();
        assert!(twice.contains("appears more than once"), "{twice}");

        let wrong = postgres::test(&settings(), "wrong-password").await.unwrap_err().to_string();
        assert!(!wrong.contains("wrong-password"), "{wrong}");
        assert!(postgres::test(&settings(), &password()).await.is_ok());
        let closed = Server { port: 1, ..settings() };
        assert!(matches!(postgres::test(&closed, "x").await, Err(DataError::Connection(_))));
    }
}

mod lite {
    use super::*;

    fn database(name: &str) -> PathBuf {
        let path = PathBuf::from(env!("CARGO_TARGET_TMPDIR")).join(format!("{name}.sqlite"));
        let _ = std::fs::remove_file(&path);
        let db = rusqlite::Connection::open(&path).unwrap();
        db.execute_batch(
            "CREATE TABLE sales (id INTEGER, name TEXT, price DECIMAL(10,2), sold DATE, ok BOOLEAN, mixed);
             INSERT INTO sales VALUES
               (1, 'a', 0.1, '2026-01-01', 1, 1), (2, 'b', 2, '2026-01-02', 0, 'x'),
               (3, 'it''s', NULL, '2026-01-03', NULL, 2.5);",
        )
        .unwrap();
        path
    }

    fn run(path: &std::path::Path, sql: &str) -> Result<DataTable, DataError> {
        sqlite::query(path, sql, &params(), Limits::default(), Arc::default())
    }

    #[test]
    fn types() {
        let table = run(&database("types"), "SELECT * FROM sales ORDER BY id").unwrap();
        let types: Vec<_> = table.columns().iter().map(|c| c.data_type).collect();
        use DataType::*;
        assert_eq!(types, [Integer, Text, Decimal, Date, Boolean, Text]);
        let first = [Value::Int(1), text("a"), dec("0.1"), day(1), Value::Bool(true), text("1")];
        assert_eq!(table.rows()[0], first);
        assert_eq!(table.rows()[2][2], Value::Null);
    }

    #[test]
    fn parameters() {
        let path = database("parameters");
        for (condition, expected) in [
            ("id = :id", vec![2]),
            ("id = :none", vec![]),
            ("id IN (SELECT value FROM json_each(:ids))", vec![1, 3]),
            ("id IN (SELECT value FROM json_each(:empty))", vec![]),
            ("name IN (SELECT value FROM json_each(:names))", vec![1, 3]),
            ("name = :evil", vec![]),
            ("sold = :day", vec![2]),
            ("price = :rate", vec![1]),
        ] {
            let table = run(&path, &format!("SELECT id FROM sales WHERE {condition} ORDER BY id"));
            let expected: Vec<_> = expected.into_iter().map(|i| vec![Value::Int(i)]).collect();
            assert_eq!(rows(table.unwrap()), expected, "{condition}");
        }
    }

    #[test]
    fn writes_and_escapes_are_refused() {
        let path = database("escapes");
        let other = database("other");
        for sql in [
            "DELETE FROM sales".to_owned(),
            "CREATE TEMP TABLE t (x)".into(),
            format!("ATTACH '{}' AS other", other.display()),
            "PRAGMA table_info(sales)".into(),
            "PRAGMA journal_mode = WAL".into(),
            "SELECT * FROM pragma_table_info('sales')".into(),
            "SELECT load_extension('x')".into(),
            "SELECT 1 AS a; DELETE FROM sales".into(),
            "VACUUM INTO '/tmp/reporter-escape.sqlite'".into(),
            "BEGIN".into(),
        ] {
            let result = run(&path, &sql);
            assert!(result.is_err(), "{sql}: {result:?}");
        }
        assert_eq!(rows(run(&path, "SELECT count(*) AS n FROM sales").unwrap()), [[Value::Int(3)]]);
        assert!(!std::path::Path::new("/tmp/reporter-escape.sqlite").exists());
    }

    #[test]
    fn limits_and_cancellation() {
        const FOREVER: &str = "WITH RECURSIVE n(x) AS (SELECT 1 UNION ALL SELECT x + 1 FROM n) SELECT max(x) AS m FROM n";
        let path = database("limits");
        let quick = Limits { timeout: Duration::from_millis(200), ..Default::default() };
        let result = sqlite::query(&path, FOREVER, &params(), quick, Arc::default());
        assert!(matches!(result, Err(DataError::TimedOut(_))), "{result:?}");

        let control = Arc::new(Control::default());
        let stopper = control.clone();
        let thread = std::thread::spawn(move || {
            std::thread::sleep(Duration::from_millis(100));
            stopper.cancel();
        });
        let result = sqlite::query(&path, FOREVER, &params(), Limits::default(), control);
        assert!(matches!(result, Err(DataError::Cancelled)), "{result:?}");
        thread.join().unwrap();

        let few = Limits { rows: 2, ..Default::default() };
        let result = sqlite::query(&path, "SELECT id FROM sales", &params(), few, Arc::default());
        assert!(matches!(result, Err(DataError::TooManyRows(2))));
    }

    #[test]
    fn other_files_are_refused() {
        let path = PathBuf::from(env!("CARGO_TARGET_TMPDIR")).join("not-a-database.sqlite");
        std::fs::write(&path, "just some text, long enough to be read as a header").unwrap();
        assert!(sqlite::test(&path).is_err());
        assert!(sqlite::test(std::path::Path::new("/nonexistent")).is_err());
        assert!(sqlite::test(&database("fine")).is_ok());
    }
}

#[test]
fn excel() {
    let bytes = include_bytes!("../../../fixtures/sample.xlsx");
    let read = |sheet| files::read(files::FileKind::Xlsx, bytes, sheet, None, Limits::default());
    let table = read(Some("Data")).unwrap();
    use DataType::*;
    let types: Vec<_> = table.columns().iter().map(|c| c.data_type).collect();
    assert_eq!(types, [Text, Integer, Decimal, Date, DateTime, Boolean]);
    let half_past = NaiveDate::from_ymd_opt(2026, 1, 31).unwrap().and_hms_opt(9, 30, 0).unwrap();
    let first = [
        text("A1"),
        Value::Int(3),
        dec("1.1"),
        day(31),
        Value::DateTime(half_past),
        Value::Bool(true),
    ];
    assert_eq!(table.rows()[0], first);
    assert_eq!(table.rows()[1][1], Value::Null);
    assert_eq!(read(None).unwrap().columns()[0].name, "note");
    assert!(read(Some("Nope")).unwrap_err().to_string().contains("found Intro, Data"));
    let text = files::read(files::FileKind::Xlsx, b"nope", None, None, Limits::default());
    assert!(text.is_err());
}

/// `cargo test -- --include-ignored` runs these on the servers at REPORTER_TEST_MYSQL_PORT and
/// REPORTER_TEST_MARIADB_PORT. Each needs a database `reporter` with a user `reporter`, whose
/// password is REPORTER_DB_PASSWORD.
mod my {
    use super::*;

    const PORTS: [&str; 2] = ["REPORTER_TEST_MYSQL_PORT", "REPORTER_TEST_MARIADB_PORT"];

    fn servers() -> Vec<Server> {
        let ports = PORTS.iter().filter_map(|name| std::env::var(name).ok());
        let servers: Vec<_> = ports
            .map(|port| Server {
                host: "127.0.0.1".into(),
                port: port.parse().unwrap(),
                database: "reporter".into(),
                user: "reporter".into(),
                tls: Tls::Prefer,
            })
            .collect();
        assert!(!servers.is_empty(), "set one of {PORTS:?}");
        servers
    }

    fn password() -> String {
        std::env::var("REPORTER_DB_PASSWORD").unwrap_or_else(|_| "reporter-dev".into())
    }

    async fn run_with(s: &Server, sql: &str, limits: Limits) -> Result<DataTable, DataError> {
        mysql::query(s, &password(), sql, &params(), limits, chrono_tz::Asia::Kolkata).await
    }

    async fn run(s: &Server, sql: &str) -> Result<DataTable, DataError> {
        run_with(s, sql, Limits::default()).await
    }

    /// Reports cannot write, so the tests prepare their tables directly.
    async fn prepare(s: &Server, statements: &[&str]) {
        use sqlx::Connection;
        let url = format!("mysql://reporter:{}@127.0.0.1:{}/reporter", password(), s.port);
        let mut db = sqlx::MySqlConnection::connect(&url).await.unwrap();
        for sql in statements {
            sqlx::raw_sql(sqlx::AssertSqlSafe(*sql)).execute(&mut db).await.unwrap();
        }
    }

    #[tokio::test]
    #[ignore = "needs a MySQL or MariaDB server"]
    async fn types() {
        for s in servers() {
            prepare(
                &s,
                &[
                    "DROP TABLE IF EXISTS kinds",
                    "CREATE TABLE kinds (yes TINYINT(1), small TINYINT, big BIGINT, \
                     whole BIGINT UNSIGNED, f FLOAT, d DOUBLE, n DECIMAL(10,2), \
                     v VARCHAR(20), exact VARCHAR(20) COLLATE utf8mb4_bin, t TEXT, \
                     e ENUM('a','b'), day DATE, at DATETIME, stamp TIMESTAMP NULL, \
                     clock TIME, y YEAR, flags BIT(4), j JSON, nothing INT)",
                    "SET time_zone = '+00:00'",
                ],
            )
            .await;
            prepare(
                &s,
                &["SET time_zone = '+00:00'; INSERT INTO kinds VALUES (1, -5, \
                   9223372036854775807, 7, 0.1, 0.1, 1234.50, 'x', 'Größe', 'long', 'b', \
                   '2026-01-02', '2026-01-02 03:00', '2026-01-02 03:30', '-30:05:06', 2026, \
                   b'101', '{\"a\": 1}', NULL)"],
            )
            .await;
            let table = run(&s, "SELECT * FROM kinds").await.unwrap();
            let expected = [
                Value::Bool(true),
                Value::Int(-5),
                Value::Int(i64::MAX),
                Value::Int(7),
                dec("0.1"),
                dec("0.1"),
                dec("1234.50"),
                text("x"),
                text("Größe"),
                text("long"),
                text("b"),
                day(2),
                at(2, 3),
                at(2, 9), // 03:30 UTC is 09:00 in India.
                text("-30:05:06"),
                Value::Int(2026),
                Value::Int(5),
                table.rows()[0][17].clone(),
                Value::Null,
            ];
            assert_eq!(table.rows()[0], expected, "port {}", s.port);
            assert_eq!(table.rows()[0][17].to_plain_text().replace(' ', ""), "{\"a\":1}");
            // Column types are known even without rows, and the same.
            let empty = run(&s, "SELECT * FROM kinds WHERE FALSE").await.unwrap();
            assert_eq!(empty.columns(), table.columns());
        }
    }

    /// What a report shows as January 2 must be what it finds for January 2.
    #[tokio::test]
    #[ignore = "needs a MySQL or MariaDB server"]
    async fn days_are_those_of_the_report() {
        for s in servers() {
            prepare(
                &s,
                &[
                    "DROP TABLE IF EXISTS zoned",
                    "CREATE TABLE zoned (id INT, at TIMESTAMP NULL)",
                    "SET time_zone = '+00:00'; INSERT INTO zoned VALUES \
                     (1, '2026-01-01 18:00'), (2, '2026-01-01 20:00'), (3, '2026-01-02 20:00')",
                ],
            )
            .await;
            let sql = "SELECT id, at FROM zoned WHERE at >= :day AND at < :day + INTERVAL 1 DAY";
            let found = rows(run(&s, sql).await.unwrap());
            let shown = NaiveDate::from_ymd_opt(2026, 1, 2).unwrap().and_hms_opt(1, 30, 0).unwrap();
            assert_eq!(found, [vec![Value::Int(2), Value::DateTime(shown)]], "port {}", s.port);
        }
    }

    #[tokio::test]
    #[ignore = "needs a MySQL or MariaDB server"]
    async fn nothing_is_lost_silently() {
        for s in servers() {
            for number in ["0", "-0.05", "12345678901234567890.12345678", "1.10", "100000000"] {
                let table = run(&s, &format!("SELECT {number} + 0.0 AS n, {number} AS m")).await;
                let table = table.unwrap();
                assert_eq!(table.rows()[0][1].to_plain_text(), number, "{number}");
            }
            for value in [
                "1234567890.12345678901234567890123",
                "CAST(18446744073709551615 AS UNSIGNED)",
                "1e40",
            ] {
                let error = run(&s, &format!("SELECT {value} AS n")).await.unwrap_err();
                assert!(error.to_string().starts_with("row 1, column \"n\""), "{value}: {error}");
            }
            prepare(
                &s,
                &[
                    "DROP TABLE IF EXISTS odd",
                    "CREATE TABLE odd (id INT, flag TINYINT(1), day DATE, bytes BLOB)",
                    "SET sql_mode = ''; INSERT INTO odd VALUES (1, 5, NULL, 'x'), \
                     (2, 0, '0000-00-00', 'x'), (3, 0, '2026-00-00', 'x')",
                ],
            )
            .await;
            let error = run(&s, "SELECT flag FROM odd").await.unwrap_err().to_string();
            assert!(error.contains("5 is not true or false"), "{error}");
            let table = run(&s, "SELECT day FROM odd WHERE id = 2").await.unwrap();
            assert_eq!(table.rows()[0][0], Value::Null);
            assert!(run(&s, "SELECT day FROM odd WHERE id = 3").await.is_err());
            let error = run(&s, "SELECT bytes FROM odd").await.unwrap_err().to_string();
            assert!(error.contains("\"bytes\" has the type BLOB"), "{error}");
        }
    }

    #[tokio::test]
    #[ignore = "needs a MySQL or MariaDB server"]
    async fn parameters() {
        let list = "(SELECT 1 AS id, 'a' AS name UNION ALL SELECT 2, 'b' \
                    UNION ALL SELECT 3, 'it''s') t";
        for s in servers() {
            for (condition, expected) in [
                ("id = :id", vec![2]),
                ("id = :none", vec![]),
                // MySQL 8.4 finds nothing here with its usual optimizer settings.
                (":id = 2 AND id * :rate = 0.2", vec![2]),
                (":none IS NULL AND id = :id AND id = :id", vec![2]),
                ("id IN (:ids)", vec![1, 3]),
                ("id IN (:empty)", vec![]),
                ("id NOT IN (:empty)", vec![1, 2, 3]),
                ("name IN (:names)", vec![1, 3]),
                ("name = :evil", vec![]),
                ("DATE '2026-01-02' = :day AND id * :rate = 0.2", vec![2]),
                ("name <> ':id' AND \"\\\":id\" <> name AND id = :id -- :id", vec![2]),
            ] {
                let sql = format!("SELECT id FROM {list} WHERE {condition}\nORDER BY id");
                let found = rows(run(&s, &sql).await.unwrap_or_else(|e| panic!("{sql}: {e}")));
                let expected: Vec<_> = expected.iter().map(|n| vec![Value::Int(*n)]).collect();
                assert_eq!(found, expected, "{condition}");
            }
            let table = run(&s, "SELECT :id AS i, :evil AS t, :rate AS r, :day AS d").await;
            assert_eq!(table.unwrap().rows()[0][..2], [Value::Int(2), text("x' OR '1'='1")]);
        }
    }

    #[tokio::test]
    #[ignore = "needs a MySQL or MariaDB server"]
    async fn only_reads() {
        for s in servers() {
            prepare(&s, &["CREATE TABLE IF NOT EXISTS kept (id INT)"]).await;
            for sql in [
                "INSERT INTO kept VALUES (1)",
                "DELETE FROM kept",
                "DROP TABLE kept",
                "CREATE TABLE another (id INT)",
                "SELECT 1; DELETE FROM kept",
                "SET @x = 1",
            ] {
                assert!(run(&s, sql).await.is_err(), "{sql}");
            }
            assert!(run(&s, "SELECT * FROM kept").await.unwrap().rows().is_empty());
        }
    }

    #[tokio::test]
    #[ignore = "needs a MySQL or MariaDB server"]
    async fn limits() {
        for s in servers() {
            let limits = Limits { rows: 2, timeout: Duration::from_secs(1), ..Limits::default() };
            let three = "SELECT 1 UNION ALL SELECT 2 UNION ALL SELECT 3";
            let error = run_with(&s, three, limits).await.unwrap_err();
            assert!(matches!(error, DataError::TooManyRows(2)), "{error}");
            let start = Instant::now();
            let slow = "SELECT t.id FROM (SELECT 1 AS id UNION ALL SELECT 2) t \
                        WHERE SLEEP(20) = 0 AND t.id > 0";
            let error = run_with(&s, slow, limits).await.unwrap_err();
            assert!(matches!(error, DataError::TimedOut(_)), "{error}");
            assert!(start.elapsed() < Duration::from_secs(5));
        }
    }

    #[tokio::test]
    #[ignore = "needs a MySQL or MariaDB server"]
    async fn connecting() {
        for s in servers() {
            mysql::test(&s, &password()).await.unwrap();
            let required = Server { tls: Tls::Require, ..s.clone() };
            mysql::test(&required, &password()).await.unwrap();
            // The test servers sign their own certificates.
            let verified = Server { tls: Tls::Verify, ..s.clone() };
            let error = mysql::test(&verified, &password()).await.unwrap_err().to_string();
            assert!(error.contains("certificate could not be verified"), "{error}");
            let wrong = mysql::test(&s, "wrong-password").await.unwrap_err().to_string();
            assert!(wrong.contains("Access denied") && !wrong.contains("wrong-password"));
            let closed = Server { port: 1, ..s.clone() };
            assert!(matches!(mysql::test(&closed, "x").await, Err(DataError::Connection(_))));
        }
    }
}

/// `cargo test -- --include-ignored` runs these on the SQL Server at REPORTER_TEST_MSSQL_PORT.
/// They sign in as `sa` with REPORTER_TEST_MSSQL_PASSWORD, and need a database `reporter`.
mod ms {
    use super::*;

    fn server() -> Server {
        let port = std::env::var("REPORTER_TEST_MSSQL_PORT").expect("REPORTER_TEST_MSSQL_PORT");
        Server {
            host: "127.0.0.1".into(),
            port: port.parse().unwrap(),
            database: "reporter".into(),
            user: "sa".into(),
            tls: Tls::Prefer,
        }
    }

    fn password() -> String {
        std::env::var("REPORTER_TEST_MSSQL_PASSWORD").expect("REPORTER_TEST_MSSQL_PASSWORD")
    }

    async fn run_with(sql: &str, limits: Limits) -> Result<DataTable, DataError> {
        let zone = chrono_tz::Asia::Kolkata;
        sqlserver::query(&server(), &password(), sql, &params(), limits, zone).await
    }

    async fn run(sql: &str) -> Result<DataTable, DataError> {
        run_with(sql, Limits::default()).await
    }

    /// Queries are undone at the end, so the tests prepare their tables directly.
    async fn prepare(sql: &str) {
        use tokio_util::compat::TokioAsyncWriteCompatExt;
        let mut config = tiberius::Config::new();
        config.port(server().port);
        config.database("reporter");
        config.authentication(tiberius::AuthMethod::sql_server("sa", password()));
        config.trust_cert();
        let tcp = tokio::net::TcpStream::connect(config.get_addr()).await.unwrap();
        let mut db = tiberius::Client::connect(config, tcp.compat_write()).await.unwrap();
        db.simple_query(sql).await.unwrap().into_results().await.unwrap();
    }

    #[tokio::test]
    #[ignore = "needs a SQL Server"]
    async fn types() {
        let sql = "SELECT CAST(1 AS bit) AS b, CAST(200 AS tinyint) AS i1, \
             CAST(-2 AS smallint) AS i2, 3 AS i4, CAST(4 AS bigint) AS i8, CAST(0.1 AS real) AS f4, \
             CAST(0.1 AS float) AS f8, CAST(1234.50 AS decimal(10,2)) AS n, \
             CAST(-1234.5678 AS money) AS m, CAST(12.34 AS smallmoney) AS sm, \
             CAST('x' AS varchar(5)) AS v, N'Größe தமிழ்' AS nv, CAST('long' AS nvarchar(max)) AS mx, \
             CAST('2026-01-02' AS date) AS d, CAST('2026-01-02T03:00:00' AS datetime) AS dt, \
             CAST('2026-01-02T03:00:00' AS smalldatetime) AS sd, \
             CAST('2026-01-02T03:00:00' AS datetime2) AS d2, \
             CAST('2026-01-02T03:30:00+00:00' AS datetimeoffset) AS o, CAST('04:05' AS time) AS t, \
             CAST('6f1b2c3d-0000-4000-8000-00000000000a' AS uniqueidentifier) AS u, \
             CAST('<a>1</a>' AS xml) AS x, CAST(NULL AS int) AS nothing, CAST(NULL AS date) AS noday";
        let table = run(sql).await.unwrap();
        let expected = [
            Value::Bool(true),
            Value::Int(200),
            Value::Int(-2),
            Value::Int(3),
            Value::Int(4),
            dec("0.1"),
            dec("0.1"),
            dec("1234.50"),
            dec("-1234.5678"),
            dec("12.34"),
            text("x"),
            text("Größe தமிழ்"),
            text("long"),
            day(2),
            at(2, 3),
            at(2, 3),
            at(2, 3),
            at(2, 9), // 03:30 UTC is 09:00 in India.
            text("04:05:00"),
            text("6F1B2C3D-0000-4000-8000-00000000000A"),
            text("<a>1</a>"),
            Value::Null,
            Value::Null,
        ];
        assert_eq!(table.rows()[0], expected);
        // Column types are known even without rows, and the same.
        let empty = run(&format!("SELECT * FROM ({sql}) q WHERE 1 = 0")).await.unwrap();
        assert_eq!(empty.columns(), table.columns());
    }

    #[tokio::test]
    #[ignore = "needs a SQL Server"]
    async fn nothing_is_lost_silently() {
        for number in ["0", "-0.05", "12345678901234567890.12345678", "1.10", "100000000"] {
            let table = run(&format!("SELECT {number} AS n")).await.unwrap();
            assert_eq!(table.rows()[0][0].to_plain_text(), number);
        }
        for amount in ["899999999999.9999", "-123456789012.3457", "0.0001"] {
            let table = run(&format!("SELECT CAST({amount} AS money) AS n")).await.unwrap();
            assert_eq!(table.rows()[0][0], dec(amount));
        }
        for value in [
            "1234567890.12345678901234567890123",
            "CAST(922337203685477.5807 AS money)",
            "CAST(1e40 AS float)",
        ] {
            let error = run(&format!("SELECT {value} AS n")).await.unwrap_err();
            assert!(error.to_string().starts_with("row 1, column \"n\""), "{value}: {error}");
        }
        for value in [
            "0x01",
            "geography::Point(1, 2, 4326)",
            "CAST(1 AS sql_variant)",
            "hierarchyid::GetRoot()",
        ] {
            let error = run(&format!("SELECT {value} AS odd")).await.unwrap_err();
            assert!(error.to_string().contains("\"odd\" has a type"), "{value}: {error}");
        }
    }

    #[tokio::test]
    #[ignore = "needs a SQL Server"]
    async fn parameters() {
        let list = "(VALUES (1,'a'),(2,'b'),(3,'it''s')) AS t(id, name)";
        for (condition, expected) in [
            ("id = :id", vec![2]),
            ("id = :none", vec![]),
            (":none IS NULL AND id = :id", vec![2]),
            ("id IN (:ids)", vec![1, 3]),
            ("id IN (:empty)", vec![]),
            ("id NOT IN (:empty)", vec![1, 2, 3]),
            ("name IN (:names)", vec![1, 3]),
            ("name = :evil", vec![]),
            ("CAST('2026-01-02' AS date) = :day AND id * :rate = 0.2", vec![2]),
            ("name <> ':id' AND id = :id -- :id", vec![2]),
        ] {
            let sql = format!("SELECT id FROM {list} WHERE {condition}\nORDER BY id");
            let found = rows(run(&sql).await.unwrap_or_else(|e| panic!("{sql}: {e}")));
            let expected: Vec<_> = expected.iter().map(|n| vec![Value::Int(*n)]).collect();
            assert_eq!(found, expected, "{condition}");
        }
        let table = run("SELECT :id AS i, :evil AS t, :rate AS r, :day AS d").await.unwrap();
        let expected = [Value::Int(2), text("x' OR '1'='1"), dec("0.1"), day(2)];
        assert_eq!(table.rows()[0], expected);
        let sql = format!("SELECT id % :id AS k, count(*) AS n FROM {list} GROUP BY id % :id");
        assert_eq!(run(&sql).await.unwrap().rows().len(), 2);
    }

    #[tokio::test]
    #[ignore = "needs a SQL Server"]
    async fn changes_are_undone() {
        prepare(
            "DROP TABLE IF EXISTS kept; CREATE TABLE kept (id int); INSERT INTO kept VALUES (7)",
        )
        .await;
        for sql in [
            "DELETE FROM kept",
            "DELETE FROM kept; SELECT 1 AS n",
            "DROP TABLE kept; SELECT 1 AS n",
            "SELECT 1 AS n; SELECT 2 AS n",
            "SELECT 1 AS n; SELECT 1 / 0 AS n",
        ] {
            let result = run(sql).await;
            assert_eq!(
                result.is_ok(),
                !sql.contains("SELECT 1 AS n; ") && sql.contains(';'),
                "{sql}"
            );
        }
        let kept = run("SELECT * FROM kept").await.unwrap();
        assert_eq!(kept.rows(), [vec![Value::Int(7)]]);
    }

    /// SQL Server has no time zone for a session. This is the filter from the README.
    #[tokio::test]
    #[ignore = "needs a SQL Server"]
    async fn days_are_those_of_the_report() {
        let sql = "SELECT id FROM (VALUES (1, CAST('2026-01-01T18:00:00+00:00' AS datetimeoffset)), \
             (2, '2026-01-01T20:00:00+00:00'), (3, '2026-01-02T20:00:00+00:00')) AS t(id, at) \
             WHERE CAST(at AT TIME ZONE 'India Standard Time' AS date) = :day";
        assert_eq!(rows(run(sql).await.unwrap()), [vec![Value::Int(2)]]);
    }

    /// The login that the README recommends cannot get around the transaction either.
    #[tokio::test]
    #[ignore = "needs a SQL Server"]
    async fn a_reader_only_reads() {
        let secret = format!("Aa1-{}", password());
        prepare(&format!(
            "DROP TABLE IF EXISTS facts; CREATE TABLE facts (id int); INSERT INTO facts VALUES (7); \
             DROP USER IF EXISTS report_reader; \
             IF SUSER_ID('report_reader') IS NOT NULL DROP LOGIN report_reader; \
             CREATE LOGIN report_reader WITH PASSWORD = '{secret}'; \
             CREATE USER report_reader FOR LOGIN report_reader; \
             GRANT SELECT ON SCHEMA::dbo TO report_reader"
        ))
        .await;
        let reader = Server { user: "report_reader".into(), ..server() };
        let query = async |sql: &str| {
            let limits = Limits::default();
            sqlserver::query(&reader, &secret, sql, &params(), limits, chrono_tz::UTC).await
        };
        assert!(query("DELETE FROM facts; COMMIT; SELECT 1 AS n").await.is_err());
        assert_eq!(query("SELECT * FROM facts").await.unwrap().rows(), [vec![Value::Int(7)]]);
    }

    #[tokio::test]
    #[ignore = "needs a SQL Server"]
    async fn limits() {
        let limits = Limits { rows: 2, timeout: Duration::from_secs(1), ..Limits::default() };
        let error = run_with("SELECT * FROM (VALUES (1),(2),(3)) t(n)", limits).await.unwrap_err();
        assert!(matches!(error, DataError::TooManyRows(2)), "{error}");
        let start = Instant::now();
        let error = run_with("WAITFOR DELAY '00:00:25'; SELECT 1 AS n", limits).await.unwrap_err();
        assert!(matches!(error, DataError::TimedOut(_)), "{error}");
        assert!(start.elapsed() < Duration::from_secs(5));
        // Someone cancels a run, which drops its query.
        let slow = run("WAITFOR DELAY '00:00:25'; SELECT 1 AS n");
        assert!(tokio::time::timeout(Duration::from_secs(1), slow).await.is_err());
        tokio::time::sleep(Duration::from_secs(1)).await;
        // The server has stopped working on both.
        let left = "SELECT count(*) AS n FROM sys.dm_exec_requests WHERE wait_type = 'WAITFOR' \
                    AND session_id > 50";
        assert_eq!(run(left).await.unwrap().rows(), [vec![Value::Int(0)]]);
    }

    #[tokio::test]
    #[ignore = "needs a SQL Server"]
    async fn connecting() {
        let with = |tls| Server { tls, ..server() };
        for tls in [Tls::Prefer, Tls::Require, Tls::Disable] {
            sqlserver::test(&with(tls), &password())
                .await
                .unwrap_or_else(|e| panic!("{tls:?}: {e}"));
        }
        // The test server signs its own certificate.
        let error = sqlserver::test(&with(Tls::Verify), &password()).await.unwrap_err().to_string();
        assert!(error.contains("certificate could not be verified"), "{error}");
        let wrong = sqlserver::test(&server(), "wrong-password").await.unwrap_err().to_string();
        assert!(wrong.contains("Login failed") && !wrong.contains("wrong-password"), "{wrong}");
        let closed = Server { port: 1, ..server() };
        assert!(matches!(sqlserver::test(&closed, "x").await, Err(DataError::Connection(_))));
    }

    /// Runs the query of a report from SSRS, after its conversion.
    async fn from_ssrs(
        kind: &str,
        command: &str,
        names: &[(&str, &str)],
    ) -> Result<DataTable, DataError> {
        let parameter = |(from, to): &(&str, &str)| {
            format!(
                "<QueryParameter Name=\"{from}\"><Value>=Parameters!{to}.Value</Value></QueryParameter>"
            )
        };
        let declared = |(_, name): &(&str, &str)| {
            let many = if *name == "ids" { "<MultiValue>true</MultiValue>" } else { "" };
            format!("<ReportParameter Name=\"{name}\"><Prompt>x</Prompt>{many}</ReportParameter>")
        };
        let rdl = format!(
            "<Report xmlns=\"http://schemas.microsoft.com/sqlserver/reporting/2016/01/reportdefinition\">\
             <DataSets><DataSet Name=\"D\"><Query><DataSourceName>S</DataSourceName><CommandType>{kind}\
             </CommandType><QueryParameters>{}</QueryParameters><CommandText><![CDATA[{command}]]>\
             </CommandText></Query></DataSet></DataSets><ReportParameters>{}</ReportParameters></Report>",
            names.iter().map(parameter).collect::<String>(),
            names.iter().map(declared).collect::<String>(),
        );
        let report = reporter_rdl::import(rdl.as_bytes(), "R", &[]).unwrap().report;
        let Some(reporter_engine::model::Source::Query { sql, .. }) = &report.datasets[0].source
        else {
            panic!("no query")
        };
        run(sql).await
    }

    #[tokio::test]
    #[ignore = "needs a SQL Server"]
    async fn queries_from_ssrs() {
        prepare(
            "DROP PROCEDURE IF EXISTS dbo.ssrs_sales; DROP PROCEDURE IF EXISTS dbo.[ssrs two];
             DROP TABLE IF EXISTS dbo.ssrs_orders;
             CREATE TABLE dbo.ssrs_orders (id int, sold datetime, customer nvarchar(20));
             INSERT INTO dbo.ssrs_orders VALUES (1, '2026-01-01T10:00:00', N'a'),
             (2, '2026-01-02T00:00:00', N'it''s'), (3, '2026-01-02T18:00:00', NULL)",
        )
        .await;
        // With messages, a temporary table and row counts before the result.
        prepare(
            "CREATE PROCEDURE dbo.ssrs_sales @From datetime, @Id int = NULL, @Rate decimal(9, 4) = 1 AS
             BEGIN
               PRINT 'starting';
               SELECT id, sold INTO #t FROM dbo.ssrs_orders WHERE sold >= @From;
               UPDATE #t SET id = id + 0;
               IF @Id IS NOT NULL DELETE FROM #t WHERE id <> @Id;
               SELECT id, id * @Rate AS part FROM #t ORDER BY id;
             END",
        )
        .await;
        prepare("CREATE PROCEDURE dbo.[ssrs two] AS SELECT 1 AS a; SELECT 2 AS b").await;

        let ids = |table: DataTable| -> Vec<Value> {
            table.rows().iter().map(|r| r[0].clone()).collect()
        };
        let both = [Value::Int(2), Value::Int(3)];
        let from = ("@From", "day");

        let table = from_ssrs("StoredProcedure", "dbo.ssrs_sales", &[from, ("@Rate", "rate")])
            .await
            .unwrap();
        assert_eq!(table.rows()[0], [Value::Int(2), dec("0.2000")]);
        assert_eq!(ids(table), both);
        let one = [from, ("@Id", "id")];
        assert_eq!(ids(from_ssrs("StoredProcedure", "ssrs_sales", &one).await.unwrap()), both[..1]);
        let null = [from, ("@Id", "none")];
        assert_eq!(ids(from_ssrs("StoredProcedure", "ssrs_sales", &null).await.unwrap()), both);
        let missing =
            from_ssrs("StoredProcedure", "ssrs_sales", &[]).await.unwrap_err().to_string();
        assert!(missing.contains("@From"), "{missing}");
        let two = from_ssrs("StoredProcedure", "[dbo].[ssrs two]", &[]).await.unwrap_err();
        assert!(two.to_string().contains("more than one result"), "{two}");

        for command in [
            "DECLARE @Start datetime = @From, @n int;\nSET @n = 0; -- @From is a day\n\
             SELECT id FROM dbo.ssrs_orders WHERE sold >= @Start AND id > @n ORDER BY id",
            "SET NOCOUNT ON;\nIF OBJECT_ID('tempdb..#s') IS NOT NULL DROP TABLE #s;\n\
             CREATE TABLE #s (id int);\nINSERT INTO #s SELECT id FROM dbo.ssrs_orders WHERE sold >= @From;\n\
             SELECT id FROM #s ORDER BY id;\nDROP TABLE #s;",
            "DECLARE @t TABLE (id int);\nINSERT @t SELECT id FROM dbo.ssrs_orders WHERE sold >= @from;\n\
             SELECT id FROM @t ORDER BY id",
            ";WITH late AS (SELECT id FROM dbo.ssrs_orders WHERE sold >= @From)\n\
             SELECT id FROM late ORDER BY id",
            "DECLARE @sql nvarchar(max) = N'SELECT id FROM dbo.ssrs_orders WHERE sold >= @p ORDER BY id';\n\
             EXEC sp_executesql @sql, N'@p datetime', @p = @From",
            "SELECT id FROM dbo.ssrs_orders WHERE sold >= @From AND CONVERT(varchar(5), sold, 108) <> '12:30' ORDER BY id",
        ] {
            let table = from_ssrs("Text", command, &[from]).await;
            assert_eq!(ids(table.unwrap_or_else(|e| panic!("{command}\n{e}"))), both, "{command}");
        }
        let list = "SELECT id FROM dbo.ssrs_orders WHERE id IN (@ids) ORDER BY id";
        let table = from_ssrs("Text", list, &[("@ids", "ids")]).await.unwrap();
        assert_eq!(ids(table), [Value::Int(1), Value::Int(3)]);
        let table = from_ssrs("TableDirect", "dbo.ssrs_orders", &[]).await.unwrap();
        assert_eq!(table.rows().len(), 3);
        prepare("DROP PROCEDURE dbo.ssrs_sales; DROP PROCEDURE dbo.[ssrs two]; DROP TABLE dbo.ssrs_orders").await;
    }
}
