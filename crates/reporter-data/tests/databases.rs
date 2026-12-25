//! Runs against real databases. PostgreSQL comes from `docker compose up -d`, or from
//! REPORTER_TEST_DB_PORT and REPORTER_DB_PASSWORD.

use chrono::NaiveDate;
use reporter_data::postgres::{Settings, Tls};
use reporter_data::{DataError, Limits, Param, Params, files, postgres, sqlite};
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

    fn settings() -> Settings {
        let port = std::env::var("REPORTER_TEST_DB_PORT").map_or(5460, |p| p.parse().unwrap());
        Settings {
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
        let closed = Settings { port: 1, ..settings() };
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
