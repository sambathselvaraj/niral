//! Queries that were chosen from lists give the same rows on every database. The tests for
//! MySQL, MariaDB and SQL Server need servers of their own, like those in `databases.rs`.

use reporter_data::browse::{Place, TableDetails, TableName};
use reporter_data::{DataError, Dialect, Limits, Param, Params, Server, Tls, build};
use reporter_data::{mysql, postgres, sqlite, sqlserver};
use reporter_engine::ParamValue;
use reporter_engine::model::{DataType, TableQuery};
use reporter_engine::value::Value;
use serde_json::{Value as Json, json};
use std::path::PathBuf;

const ZONE: chrono_tz::Tz = chrono_tz::Asia::Kolkata;

enum Database {
    Server { dialect: Dialect, server: Server, password: String },
    File(PathBuf),
}

impl Database {
    fn dialect(&self) -> Dialect {
        match self {
            Database::Server { dialect, .. } => *dialect,
            Database::File(_) => Dialect::Sqlite,
        }
    }

    fn place(&self) -> Place<'_> {
        match self {
            Database::Server { dialect, server, password } => {
                Place::Server { dialect: *dialect, server, password }
            }
            Database::File(path) => Place::File(path),
        }
    }

    async fn sql(&self, sql: &str, params: &Params) -> Result<Vec<Vec<Value>>, DataError> {
        let limits = Limits::default();
        let table = match self {
            Database::File(path) => sqlite::query(path, sql, params, limits, Default::default()),
            Database::Server { dialect, server, password } => match dialect {
                Dialect::Mysql => mysql::query(server, password, sql, params, limits, ZONE).await,
                Dialect::Sqlserver => {
                    sqlserver::query(server, password, sql, params, limits, ZONE).await
                }
                _ => postgres::query(server, password, sql, params, limits, ZONE).await,
            },
        }?;
        Ok(table.rows().to_vec())
    }

    /// The rows as text, with a bar between the columns.
    async fn rows(&self, query: Json, params: &Params) -> Result<Vec<String>, String> {
        let query: TableQuery = serde_json::from_value(query).unwrap();
        let built = build(&query, params, self.dialect(), ZONE);
        let (sql, values) = built.map_err(|e| e.to_string())?;
        let rows = self.sql(&sql, &values).await.map_err(|e| format!("{e}\n{sql}"))?;
        // A decimal keeps the zeros that the database gives it.
        let plain = |v: &Value| match v {
            Value::Decimal(d) => d.normalize().to_string(),
            v => v.to_plain_text(),
        };
        Ok(rows.iter().map(|r| r.iter().map(plain).collect::<Vec<_>>().join("|")).collect())
    }

    async fn table(&self, name: &str) -> TableDetails {
        let schema = self.schema().map(str::to_owned);
        self.place().table(&TableName { schema, name: name.into() }).await.unwrap()
    }

    fn schema(&self) -> Option<&'static str> {
        match self.dialect() {
            Dialect::Postgres | Dialect::Sqlserver => Some("shop"),
            _ => None,
        }
    }
}

/// `{}` stands for the prefix of a schema.
const TABLES: [&str; 11] = [
    "CREATE TABLE {}regions (id int PRIMARY KEY, name varchar(50))",
    "CREATE TABLE {}customers (id int PRIMARY KEY, name varchar(50) NOT NULL,
        region_id int, FOREIGN KEY (region_id) REFERENCES {}regions (id))",
    "CREATE TABLE {}orders (id int PRIMARY KEY, customer_id int NOT NULL, ordered date,
        made <time>, total decimal(10, 2), paid <flag>, data <binary>,
        FOREIGN KEY (customer_id) REFERENCES {}customers (id))",
    "CREATE TABLE {}parcels (order_id int, nr int, PRIMARY KEY (order_id, nr))",
    "CREATE TABLE {}scans (id int PRIMARY KEY, order_id int, nr int,
        FOREIGN KEY (order_id, nr) REFERENCES {}parcels (order_id, nr))",
    "INSERT INTO {}regions VALUES (1, 'North'), (2, 'South')",
    "INSERT INTO {}customers VALUES (1, 'Asha 100%', 1), (2, 'Bo_b', 2), (3, '[Chitra]', 1),
        (4, 'Dev!', NULL)",
    "INSERT INTO {}orders VALUES
        (1, 1, '2026-01-01', '2026-01-01 23:59:59', 10.5, <yes>, NULL),
        (2, 1, '2026-01-02', '2026-01-02 00:00:00', 20, <no>, NULL),
        (3, 2, '2026-01-02', '2026-01-02 23:30:00', 30, <yes>, NULL),
        (4, 3, '2026-01-03', '2026-01-03 00:00:00', 40, <no>, NULL),
        (5, 4, NULL, NULL, NULL, NULL, NULL)",
    "INSERT INTO {}parcels VALUES (1, 1), (1, 2), (3, 1)",
    "INSERT INTO {}scans VALUES (1, 1, 2), (2, 3, 1)",
    "CREATE VIEW {}paid_orders AS SELECT id, total FROM {}orders WHERE paid = <yes>",
];

fn statements(dialect: Dialect) -> Vec<String> {
    let (time, flag, binary, yes, no) = match dialect {
        Dialect::Postgres => ("timestamp", "boolean", "bytea", "true", "false"),
        Dialect::Sqlserver => ("datetime2", "bit", "varbinary(10)", "1", "0"),
        Dialect::Mysql => ("datetime", "boolean", "varbinary(10)", "1", "0"),
        Dialect::Sqlite => ("datetime", "boolean", "blob", "1", "0"),
    };
    let prefix = match dialect {
        Dialect::Postgres | Dialect::Sqlserver => "shop.",
        _ => "",
    };
    let fill = |sql: &str| {
        sql.replace("{}", prefix)
            .replace("<time>", time)
            .replace("<flag>", flag)
            .replace("<binary>", binary)
            .replace("<yes>", yes)
            .replace("<no>", no)
    };
    TABLES.iter().map(|sql| fill(sql)).collect()
}

fn params() -> Params {
    let one = |data_type, value| Param { data_type, value: ParamValue::One(value) };
    let date = |d| Value::Date(chrono::NaiveDate::from_ymd_opt(2026, 1, d).unwrap());
    Params::from([
        ("day".into(), one(DataType::Date, date(2))),
        ("late".into(), {
            let time = Value::Text("2026-01-02T23:30:00".into());
            one(DataType::DateTime, time.convert(DataType::DateTime).unwrap())
        }),
        ("nothing".into(), one(DataType::Text, Value::Null)),
        ("half".into(), one(DataType::Decimal, Value::Decimal("2.5".parse().unwrap()))),
        (
            "ids".into(),
            Param {
                data_type: DataType::Integer,
                value: ParamValue::Many(vec![Value::Int(1), Value::Int(3)]),
            },
        ),
        ("no_ids".into(), Param { data_type: DataType::Integer, value: ParamValue::Many(vec![]) }),
        // Not a name that could be in SQL.
        ("x) OR (1=1".into(), one(DataType::Integer, Value::Int(4))),
    ])
}

/// Tables `o` for orders and `c` for customers, and the ids of the orders found.
fn orders(database: &Database, filters: Json) -> Json {
    let schema = database.schema();
    json!({
        "connection": "",
        "tables": [
            {"id": "o", "schema": schema, "name": "orders"},
            {"id": "c", "schema": schema, "name": "customers", "join":
                {"on": [{"column": "id", "to": {"table": "o", "column": "customer_id"}}]}},
        ],
        "columns": [{"table": "o", "column": "id", "name": "id"}],
        "filters": filters,
        "sort": [{"table": "o", "column": "id"}],
    })
}

async fn check(database: &Database) {
    let p = |name: &str| json!({"parameter": name});
    let f = |value: Json| json!({"fixed": value});
    let params = params();
    let nothing = f(json!(null));
    for (column, kind, test, value, expected) in [
        ("o.id", "integer", "is", f(json!(2)), "2"),
        ("o.id", "integer", "is", f(json!("2")), "2"),
        ("o.id", "integer", "is_not", f(json!(2)), "1345"),
        ("o.id", "integer", "is", p("x) OR (1=1"), "4"),
        ("o.id", "integer", "at_least", p("half"), "345"),
        ("o.id", "integer", "one_of", p("ids"), "13"),
        ("o.id", "integer", "one_of", p("half"), ""),
        ("o.id", "integer", "not_one_of", p("ids"), "245"),
        ("o.id", "integer", "one_of", p("no_ids"), ""),
        ("o.id", "integer", "not_one_of", p("no_ids"), "12345"),
        ("o.id", "integer", "one_of", f(json!([1, "2", 2.5])), "12"),
        ("o.total", "decimal", "is", f(json!("10.50")), "1"),
        ("o.total", "decimal", "more_than", f(json!(20)), "34"),
        ("o.total", "decimal", "at_most", f(json!(20)), "12"),
        // An empty amount is not 10.5 either.
        ("o.total", "decimal", "is_not", f(json!(10.5)), "2345"),
        ("o.total", "decimal", "empty", json!(null), "5"),
        ("o.total", "decimal", "not_empty", json!(null), "1234"),
        ("o.paid", "boolean", "is", f(json!(true)), "13"),
        ("o.paid", "boolean", "is_not", f(json!("yes")), "245"),
        // A day covers all of its times.
        ("o.made", "date_time", "is", p("day"), "23"),
        ("o.made", "date_time", "is", f(json!("2026-01-02")), "23"),
        ("o.made", "date_time", "is_not", p("day"), "145"),
        ("o.made", "date_time", "one_of", f(json!(["2026-01-01", "2026-01-03"])), "14"),
        ("o.made", "date_time", "less_than", p("day"), "1"),
        ("o.made", "date_time", "at_most", p("day"), "123"),
        ("o.made", "date_time", "more_than", p("day"), "4"),
        ("o.made", "date_time", "at_least", p("day"), "234"),
        ("o.made", "date_time", "at_least", p("late"), "34"),
        ("o.made", "date_time", "is", p("late"), "3"),
        ("o.made", "date_time", "more_than", p("late"), "4"),
        ("o.ordered", "date", "is", p("day"), "23"),
        ("o.ordered", "date", "at_most", p("late"), "123"),
        ("o.ordered", "date", "more_than", p("day"), "4"),
        ("o.ordered", "date", "one_of", f(json!(["2026-01-01", "2026-01-03"])), "14"),
        ("c.name", "text", "is", f(json!("Bo_b")), "3"),
        ("c.name", "text", "is_not", f(json!("Bo_b")), "1245"),
        ("c.name", "text", "one_of", f(json!(["Bo_b", "Dev!"])), "35"),
        ("c.name", "text", "contains", f(json!("ASHA")), "12"),
        // Characters that mean something in a pattern are found as they are.
        ("c.name", "text", "contains", f(json!("%")), "12"),
        ("c.name", "text", "contains", f(json!("_")), "3"),
        ("c.name", "text", "contains", f(json!("[")), "4"),
        ("c.name", "text", "contains", f(json!("!")), "5"),
        ("c.name", "text", "contains", f(json!("\\")), ""),
        ("c.name", "text", "starts_with", f(json!("[c")), "4"),
        ("c.name", "text", "starts_with", f(json!("hitra")), ""),
        ("c.name", "text", "is", f(json!("' OR 1=1 --")), ""),
        // A missing value finds nothing.
        ("o.id", "integer", "is", p("nothing"), ""),
        ("o.id", "integer", "is", nothing.clone(), ""),
        ("c.name", "text", "contains", p("nothing"), ""),
    ] {
        let (table, name) = column.split_once('.').unwrap();
        let mut filter = json!({"table": table, "column": name, "type": kind, "test": test});
        if !value.is_null() {
            filter["value"] = value.clone();
        }
        let found = database.rows(orders(database, json!([filter])), &params).await;
        assert_eq!(found.map(|r| r.concat()).as_deref(), Ok(expected), "{column} {test} {value}");
    }

    // Left out when there is no value, if the filter says so.
    let region = json!({"table": "o", "column": "id", "type": "integer", "test": "is", "value": p("nothing"), "optional": true});
    let paid = json!({"table": "o", "column": "paid", "type": "boolean", "test": "is", "value": f(json!(true))});
    let first = json!({"table": "o", "column": "id", "type": "integer", "test": "at_most", "value": f(json!(2))});
    let mut query = orders(database, json!([region]));
    assert_eq!(database.rows(query.clone(), &params).await.unwrap().concat(), "12345");
    query["filters"] = json!([region, paid, first]);
    assert_eq!(database.rows(query.clone(), &params).await.unwrap().concat(), "1");
    query["any"] = json!(true);
    assert_eq!(database.rows(query, &params).await.unwrap().concat(), "123");

    // Rows without a match stay, unless a match is required. Empty values sort first.
    let schema = database.schema();
    let mut query = json!({
        "connection": "",
        "tables": [
            {"id": "a", "schema": schema, "name": "customers"},
            {"id": "b", "schema": schema, "name": "regions", "join":
                {"on": [{"column": "id", "to": {"table": "a", "column": "region_id"}}]}},
        ],
        "columns": [
            {"table": "b", "column": "name", "name": "region"},
            {"table": "a", "column": "name", "name": "It's \"the\" `name` [x]] :day"},
        ],
        "sort": [{"table": "b", "column": "name"}, {"table": "a", "column": "id", "descending": true}],
    });
    let all = ["|Dev!", "North|[Chitra]", "North|Asha 100%", "South|Bo_b"];
    assert_eq!(database.rows(query.clone(), &params).await.unwrap(), all);
    query["tables"][1]["join"]["required"] = json!(true);
    assert_eq!(database.rows(query.clone(), &params).await.unwrap(), all[1..]);
    query["sort"][0]["descending"] = json!(true);
    query["tables"][1]["join"]["required"] = json!(false);
    let turned = ["South|Bo_b", "North|[Chitra]", "North|Asha 100%", "|Dev!"];
    assert_eq!(database.rows(query.clone(), &params).await.unwrap(), turned);

    // For the choices of a parameter.
    query["columns"].as_array_mut().unwrap().pop();
    query["distinct"] = json!(true);
    let wrong = database.rows(query.clone(), &params).await.unwrap_err();
    assert!(wrong.contains("sort only by chosen columns"), "{wrong}");
    query["sort"].as_array_mut().unwrap().pop();
    assert_eq!(database.rows(query, &params).await.unwrap(), ["South", "North", ""]);

    // The same table twice, and a link of two columns.
    let query = json!({
        "connection": "",
        "tables": [
            {"id": "s", "schema": schema, "name": "scans"},
            {"id": "p", "schema": schema, "name": "parcels", "join": {"required": true, "on": [
                {"column": "order_id", "to": {"table": "s", "column": "order_id"}},
                {"column": "nr", "to": {"table": "s", "column": "nr"}}]}},
            {"id": "q", "schema": schema, "name": "parcels", "join": {"on": [
                {"column": "order_id", "to": {"table": "p", "column": "order_id"}}]}},
        ],
        "columns": [{"table": "s", "column": "id", "name": "scan"}, {"table": "q", "column": "nr", "name": "nr"}],
        "sort": [{"table": "s", "column": "id"}, {"table": "q", "column": "nr"}],
    });
    assert_eq!(database.rows(query, &params).await.unwrap(), ["1|1", "1|2", "2|1"]);

    // A name is only ever a name.
    for name in ["orders; DROP TABLE x", "orders\" t0--", "orders` t0-- ", "orders] t0--", "no:day"]
    {
        let mut query = orders(database, json!([]));
        query["tables"][0]["name"] = json!(name);
        let message = database.rows(query, &params).await.unwrap_err().to_lowercase();
        let missing = ["does not exist", "doesn't exist", "no such table", "invalid object name"];
        // MySQL does not tell users who may read only some tables which others exist, and no
        // name may end with a space there.
        let refused = ["select command denied to user", "incorrect table name"];
        let answer = message.lines().next().unwrap();
        let whole = answer.contains(&name.to_lowercase());
        assert!(
            missing.iter().any(|m| message.contains(m))
                || whole && refused.iter().any(|m| answer.contains(m)),
            "{name}: {message}"
        );
    }
    let mut query = orders(database, json!([]));
    query["columns"][0]["column"] = json!("no such column");
    let message = database.rows(query, &params).await.unwrap_err();
    assert!(message.contains("no such column"), "{message}");
}

/// What someone who may only read these tables sees of them.
async fn browse(database: &Database) {
    let list = database.place().tables().await.unwrap();
    assert!(!list.cut_off);
    let names: Vec<_> = list
        .tables
        .iter()
        .filter(|t| t.schema.as_deref() == database.schema())
        .map(|t| t.name.as_str())
        .collect();
    assert_eq!(names, ["customers", "orders", "paid_orders", "parcels", "regions", "scans"]);

    let orders = database.table("orders").await;
    use DataType::*;
    let columns: Vec<_> =
        orders.columns.iter().map(|c| (c.name.as_str(), c.data_type, c.key)).collect();
    assert_eq!(
        columns,
        [
            ("id", Some(Integer), true),
            ("customer_id", Some(Integer), false),
            ("ordered", Some(Date), false),
            ("made", Some(DateTime), false),
            ("total", Some(Decimal), false),
            ("paid", Some(Boolean), false),
            ("data", None, false),
        ]
    );
    let links = |t: &TableDetails| -> Vec<String> {
        let mut links: Vec<_> = t
            .links
            .iter()
            .map(|l| {
                assert_eq!(l.to.schema.as_deref(), database.schema());
                let on: Vec<_> = l.on.iter().map(|p| format!("{}={}", p.column, p.to)).collect();
                format!("{} {}", l.to.name, on.join(","))
            })
            .collect();
        links.sort();
        links
    };
    assert_eq!(links(&orders), ["customers customer_id=id"]);
    let customers = database.table("customers").await;
    assert_eq!(links(&customers), ["orders id=customer_id", "regions region_id=id"]);
    let pair = "order_id=order_id,nr=nr";
    assert_eq!(links(&database.table("scans").await), [format!("parcels {pair}")]);
    let parcels = database.table("parcels").await;
    assert_eq!(links(&parcels), [format!("scans {pair}")]);
    assert!(parcels.columns.iter().all(|c| c.key));
    let view = database.table("paid_orders").await;
    assert_eq!((view.columns.len(), view.links.len()), (2, 0));

    let missing = TableName { schema: database.schema().map(str::to_owned), name: "secret".into() };
    let message = database.place().table(&missing).await.unwrap_err().to_string();
    assert!(message.contains("may not read it"), "{message}");
}

#[tokio::test]
async fn on_sqlite() {
    let path = PathBuf::from(env!("CARGO_TARGET_TMPDIR")).join("tables.sqlite");
    let _ = std::fs::remove_file(&path);
    let db = rusqlite::Connection::open(&path).unwrap();
    db.execute_batch(&statements(Dialect::Sqlite).join(";")).unwrap();
    // Other ways to write a date, and a link that does not name the column.
    db.execute_batch(
        "CREATE TABLE notes (id INTEGER PRIMARY KEY, order_id REFERENCES orders, at DATETIME, day DATE);
         INSERT INTO notes VALUES (1, 1, '2026-01-02T05:00:00', '2026-01-02 00:00:00'),
            (2, 1, '2026-01-02', '2026-01-02'), (3, 1, '2026-01-03T00:00:00', '2026-01-03');",
    )
    .unwrap();
    let database = Database::File(path.clone());
    check(&database).await;
    for (column, kind, test, value, expected) in [
        ("at", "date_time", "is", "2026-01-02", "12"),
        ("at", "date_time", "at_least", "2026-01-02 05:00:00", "13"),
        ("day", "date", "is", "2026-01-02", "12"),
        ("day", "date", "more_than", "2026-01-02", "3"),
    ] {
        let query = json!({"connection": "", "tables": [{"id": "n", "name": "notes"}],
            "columns": [{"table": "n", "column": "id", "name": "id"}],
            "filters": [{"table": "n", "column": column, "type": kind, "test": test, "value": {"fixed": value}}],
            "sort": [{"table": "n", "column": "id"}]});
        let found = database.rows(query, &params()).await.unwrap().concat();
        assert_eq!(found, expected, "{column} {test} {value}");
    }
    let link = &database.table("notes").await.links[0];
    assert_eq!((link.to.name.as_str(), link.on[0].to.as_str()), ("orders", "id"));
    // Columns without a type can hold numbers, which are compared as text.
    db.execute_batch(
        "CREATE TABLE loose (id INTEGER, code); INSERT INTO loose VALUES (1, 5), (2, '5'), (3, 'x'), (4, 5), (5, NULL);
         CREATE VIEW counted AS SELECT code AS id, count(*) AS n FROM loose GROUP BY code;",
    )
    .unwrap();
    assert_eq!(database.table("counted").await.columns[1].data_type, Some(DataType::Text));
    for (table, column, test, value, expected) in [
        ("loose", "code", "is", json!("5"), "124"),
        ("loose", "code", "is", json!(5), "124"),
        ("loose", "code", "is_not", json!("5"), "35"),
        ("loose", "code", "one_of", json!(["5", "x"]), "1234"),
        ("loose", "code", "starts_with", json!("5"), "124"),
        ("counted", "n", "is", json!("2"), "5"),
        ("counted", "n", "is_not", json!("1"), "5"),
    ] {
        let query = json!({"connection": "", "tables": [{"id": "l", "name": table}],
            "columns": [{"table": "l", "column": "id", "name": "id"}],
            "filters": [{"table": "l", "column": column, "type": "text", "test": test, "value": {"fixed": value}}],
            "sort": [{"table": "l", "column": "id"}]});
        let found = database.rows(query, &params()).await.unwrap().concat();
        assert_eq!(found, expected, "{table}.{column} {test} {value}");
    }
    db.execute_batch("DROP TABLE notes; DROP VIEW counted; DROP TABLE loose").unwrap();
    browse(&database).await;

    // Queries still may not ask about the tables themselves.
    let asked = sqlite::query(
        &path,
        "SELECT * FROM pragma_table_xinfo('orders')",
        &Params::new(),
        Limits::default(),
        Default::default(),
    );
    assert!(asked.is_err());
}

#[tokio::test]
async fn on_postgres() {
    use sqlx::{AssertSqlSafe, Connection, PgConnection};
    let port = std::env::var("REPORTER_TEST_DB_PORT").map_or(5460, |p| p.parse().unwrap());
    let password = std::env::var("REPORTER_DB_PASSWORD").unwrap_or_else(|_| "reporter-dev".into());
    let base = format!("postgres://reporter:{password}@127.0.0.1:{port}");
    let mut admin = PgConnection::connect(&format!("{base}/reporter")).await.unwrap();
    for sql in [
        "DROP DATABASE IF EXISTS reporter_test_browse WITH (FORCE)",
        "CREATE DATABASE reporter_test_browse",
        "DROP ROLE IF EXISTS reporter_test_browse_reader",
        "CREATE ROLE reporter_test_browse_reader LOGIN PASSWORD 'reader-dev'",
    ] {
        sqlx::raw_sql(AssertSqlSafe(sql)).execute(&mut admin).await.unwrap();
    }
    let mut owner = PgConnection::connect(&format!("{base}/reporter_test_browse")).await.unwrap();
    let setup = format!(
        "CREATE SCHEMA shop; {}; GRANT USAGE ON SCHEMA shop TO reporter_test_browse_reader;
         GRANT SELECT ON ALL TABLES IN SCHEMA shop TO reporter_test_browse_reader;
         CREATE TABLE shop.secret (id int);
         CREATE TYPE mood AS ENUM ('calm', 'busy'); CREATE DOMAIN code AS varchar(10);
         CREATE TABLE public.kinds (id uuid, mood mood, code code, at timestamptz, tags text[], hidden int);
         INSERT INTO public.kinds VALUES
            ('0b0e7f3e-4a3c-4b39-9b9c-0a4c1f0f7a11', 'calm', 'a', '2026-01-01 18:29:59Z', NULL, 1),
            ('0b0e7f3e-4a3c-4b39-9b9c-0a4c1f0f7a12', 'busy', 'b', '2026-01-01 18:30:00Z', NULL, 1);
         GRANT SELECT (id, mood, code, at, tags) ON public.kinds TO reporter_test_browse_reader;
         CREATE MATERIALIZED VIEW public.kept AS SELECT 1 AS one;
         GRANT SELECT ON public.kept TO reporter_test_browse_reader",
        statements(Dialect::Postgres).join(";")
    );
    sqlx::raw_sql(AssertSqlSafe(setup)).execute(&mut owner).await.unwrap();
    let database = Database::Server {
        dialect: Dialect::Postgres,
        server: Server {
            host: "127.0.0.1".into(),
            port,
            database: "reporter_test_browse".into(),
            user: "reporter_test_browse_reader".into(),
            tls: Tls::Prefer,
        },
        password: "reader-dev".into(),
    };
    check(&database).await;
    browse(&database).await;

    let list = database.place().tables().await.unwrap().tables;
    let public: Vec<_> = list.iter().take(2).map(|t| t.name.as_str()).collect();
    assert_eq!(public, ["kept", "kinds"]);
    let kinds = TableName { schema: Some("public".into()), name: "kinds".into() };
    let kinds = database.place().table(&kinds).await.unwrap();
    use DataType::*;
    let types: Vec<_> =
        kinds.columns.iter().map(|c| (c.name.as_str(), c.data_type, c.zoned)).collect();
    let expected = [
        ("id", Some(Text), false),
        ("mood", Some(Text), false),
        ("code", Some(Text), false),
        ("at", Some(DateTime), true),
        ("tags", None, false),
    ];
    assert_eq!(types, expected);
    for (column, kind, test, value, expected) in [
        ("id", "text", "is", json!("0b0e7f3e-4a3c-4b39-9b9c-0a4c1f0f7a11"), "a"),
        ("id", "text", "contains", json!("7a12"), "b"),
        ("mood", "text", "one_of", json!(["busy", "unknown"]), "b"),
        ("code", "text", "is_not", json!("a"), "b"),
        // The day of the report, not of the server.
        ("at", "date_time", "is", json!("2026-01-02"), "b"),
        ("at", "date_time", "less_than", json!("2026-01-02"), "a"),
    ] {
        let query = json!({"connection": "", "tables": [{"id": "k", "schema": "public", "name": "kinds"}],
            "columns": [{"table": "k", "column": "code", "name": "code"}],
            "filters": [{"table": "k", "column": column, "type": kind, "zoned": column == "at", "test": test, "value": {"fixed": value}}]});
        let found = database.rows(query, &params()).await.unwrap().concat();
        assert_eq!(found, expected, "{column} {test} {value}");
    }
}

fn test_password() -> String {
    std::env::var("REPORTER_DB_PASSWORD").unwrap_or_else(|_| "reporter-dev".into())
}

/// Needs the password of `root` to be that of the tests.
#[tokio::test]
#[ignore = "needs a MySQL or MariaDB server"]
async fn on_mysql() {
    use sqlx::{AssertSqlSafe, Connection, MySqlConnection};
    let ports = ["REPORTER_TEST_MYSQL_PORT", "REPORTER_TEST_MARIADB_PORT"];
    let ports: Vec<String> = ports.iter().filter_map(|n| std::env::var(n).ok()).collect();
    assert!(!ports.is_empty(), "set REPORTER_TEST_MYSQL_PORT or REPORTER_TEST_MARIADB_PORT");
    for port in ports {
        let url = format!("mysql://root:{}@127.0.0.1:{port}/mysql", test_password());
        let mut root = MySqlConnection::connect(&url).await.unwrap();
        let mut setup: Vec<String> = [
            "DROP DATABASE IF EXISTS reporter_test_browse",
            "CREATE DATABASE reporter_test_browse",
            "USE reporter_test_browse",
        ]
        .map(str::to_owned)
        .into();
        setup.extend(statements(Dialect::Mysql));
        setup.push("CREATE TABLE secret (id int)".into());
        setup.push("DROP USER IF EXISTS tables_reader".into());
        setup.push("CREATE USER tables_reader IDENTIFIED BY 'reader-dev'".into());
        for table in ["customers", "orders", "paid_orders", "parcels", "regions", "scans"] {
            setup.push(format!("GRANT SELECT ON reporter_test_browse.{table} TO tables_reader"));
        }
        for sql in setup {
            sqlx::raw_sql(AssertSqlSafe(sql)).execute(&mut root).await.unwrap();
        }
        let database = Database::Server {
            dialect: Dialect::Mysql,
            server: Server {
                host: "127.0.0.1".into(),
                port: port.parse().unwrap(),
                database: "reporter_test_browse".into(),
                user: "tables_reader".into(),
                tls: Tls::Prefer,
            },
            password: "reader-dev".into(),
        };
        check(&database).await;
        browse(&database).await;
    }
}

#[tokio::test]
#[ignore = "needs a SQL Server"]
async fn on_sqlserver() {
    use tokio_util::compat::TokioAsyncWriteCompatExt;
    let port: u16 = std::env::var("REPORTER_TEST_MSSQL_PORT").unwrap().parse().unwrap();
    let password = std::env::var("REPORTER_TEST_MSSQL_PASSWORD").unwrap();
    let reader = format!("Aa1-{password}");
    let mut config = tiberius::Config::new();
    config.port(port);
    config.authentication(tiberius::AuthMethod::sql_server("sa", &password));
    config.trust_cert();
    let tcp = tokio::net::TcpStream::connect(config.get_addr()).await.unwrap();
    let mut db = tiberius::Client::connect(config, tcp.compat_write()).await.unwrap();
    let mut setup: Vec<String> = vec![
        "DROP DATABASE IF EXISTS reporter_test_browse".into(),
        "CREATE DATABASE reporter_test_browse".into(),
        "USE reporter_test_browse".into(),
        "CREATE SCHEMA shop".into(),
    ];
    setup.extend(statements(Dialect::Sqlserver));
    setup.extend([
        "CREATE TABLE dbo.secret (id int)".into(),
        "CREATE TABLE dbo.moments (id int, at datetimeoffset, code uniqueidentifier, place geography)".into(),
        "INSERT INTO dbo.moments VALUES (1, '2026-01-01 18:29:59 +00:00', '0B0E7F3E-4A3C-4B39-9B9C-0A4C1F0F7A11', NULL),
            (2, '2026-01-02 00:00:00 +05:30', '0B0E7F3E-4A3C-4B39-9B9C-0A4C1F0F7A12', NULL)".into(),
        "IF SUSER_ID('tables_reader') IS NOT NULL DROP LOGIN tables_reader".into(),
        format!("CREATE LOGIN tables_reader WITH PASSWORD = '{reader}'"),
        "CREATE USER tables_reader FOR LOGIN tables_reader".into(),
        "GRANT SELECT ON SCHEMA::shop TO tables_reader".into(),
        "GRANT SELECT ON dbo.moments TO tables_reader".into(),
    ]);
    for sql in setup {
        db.simple_query(sql).await.unwrap().into_results().await.unwrap();
    }
    let database = Database::Server {
        dialect: Dialect::Sqlserver,
        server: Server {
            host: "127.0.0.1".into(),
            port,
            database: "reporter_test_browse".into(),
            user: "tables_reader".into(),
            tls: Tls::Prefer,
        },
        password: reader,
    };
    check(&database).await;
    browse(&database).await;

    let list = database.place().tables().await.unwrap().tables;
    assert_eq!(list[0].name, "moments");
    let moments = database.place().table(&list[0]).await.unwrap();
    let types: Vec<_> = moments.columns.iter().map(|c| (c.data_type, c.zoned)).collect();
    use DataType::*;
    assert_eq!(
        types,
        [(Some(Integer), false), (Some(DateTime), true), (Some(Text), false), (None, false)]
    );
    for (column, kind, test, value, expected) in [
        ("at", "date_time", "is", "2026-01-02", "2"),
        ("at", "date_time", "less_than", "2026-01-02", "1"),
        ("at", "date_time", "at_least", "2026-01-02 00:00:00", "2"),
        ("code", "text", "is", "0b0e7f3e-4a3c-4b39-9b9c-0a4c1f0f7a11", "1"),
        ("code", "text", "contains", "7A12", "2"),
    ] {
        let query = json!({"connection": "", "tables": [{"id": "m", "schema": "dbo", "name": "moments"}],
            "columns": [{"table": "m", "column": "id", "name": "id"}],
            "filters": [{"table": "m", "column": column, "type": kind, "zoned": column == "at", "test": test, "value": {"fixed": value}}]});
        let found = database.rows(query, &params()).await.unwrap().concat();
        assert_eq!(found, expected, "{column} {test} {value}");
    }
}

#[test]
fn mistakes_are_explained() {
    let base = json!({"connection": "", "tables": [{"id": "a", "name": "t"}, {"id": "b", "name": "u",
            "join": {"on": [{"column": "x", "to": {"table": "a", "column": "x"}}]}}],
        "columns": [{"table": "a", "column": "x", "name": "x"}]});
    let filter = |test: &str, value: Json| json!([{"table": "a", "column": "x", "type": "integer", "test": test, "value": value}]);
    for (path, value, expected) in [
        ("/tables", json!([]), "no table"),
        ("/columns", json!([]), "no columns"),
        ("/tables/1/join/on", json!([]), "how the table \"u\" is linked"),
        ("/tables/1/join/on/0/to/table", json!("b"), "linked to one above it"),
        ("/tables/1/id", json!("a"), "same id"),
        ("/columns/0/table", json!("gone"), "was removed"),
        ("/columns/0/name", json!(" "), "must have 1 to 63"),
        ("/columns/0/name", json!("é".repeat(32)), "must have 1 to 63"),
        (
            "/columns",
            json!([{"table": "a", "column": "x", "name": "N"}, {"table": "a", "column": "y", "name": "n"}]),
            "two columns",
        ),
        ("/tables/0/name", json!("a\0b"), "unusual characters"),
        ("/filters", filter("is", json!({"parameter": "missing"})), "not a parameter"),
        ("/filters", filter("is", json!({"parameter": "ids"})), "is one of"),
        ("/filters", filter("is", json!({"fixed": "abc"})), "\"abc\" cannot be compared"),
        ("/filters", filter("is", json!({"fixed": true})), "cannot be compared"),
        ("/filters", filter("contains", json!({"fixed": 1})), "does not hold text"),
        (
            "/filters",
            json!([{"table": "a", "column": "x", "type": "integer", "test": "is"}]),
            "has no value",
        ),
    ] {
        let mut query = base.clone();
        query["filters"] = json!([]);
        *query.pointer_mut(path).unwrap() = value.clone();
        let query: TableQuery = serde_json::from_value(query).unwrap();
        for dialect in [Dialect::Postgres, Dialect::Sqlite, Dialect::Mysql, Dialect::Sqlserver] {
            let error = build(&query, &params(), dialect, ZONE).unwrap_err().to_string();
            assert!(error.contains(expected), "{path} {value}: {error}");
        }
    }
    for sort in ["ASC; DROP", "drop"] {
        let mut query = base.clone();
        query["sort"] = json!([{"table": "a", "column": "x", "descending": sort}]);
        assert!(serde_json::from_value::<TableQuery>(query).is_err());
    }
}
