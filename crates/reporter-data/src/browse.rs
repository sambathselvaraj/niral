//! Lists the tables of a database, their columns and how they are linked, as far as the
//! connection's user may read them.

use crate::{DataError, Dialect, Limits, Param, Params};
use reporter_engine::ParamValue;
use reporter_engine::model::DataType;
use reporter_engine::value::{DataTable, Value};
use serde::{Deserialize, Serialize};
use std::path::Path;
use std::time::Duration;

/// More tables than this are not listed.
const MOST_TABLES: usize = 5_000;

pub(crate) const LIMITS: Limits =
    Limits { rows: 100_000, text: 50_000_000, timeout: Duration::from_secs(20) };

#[cfg_attr(feature = "types", derive(ts_rs::TS))]
#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct TableList {
    pub tables: Vec<TableName>,
    /// The database has more tables than are listed.
    pub cut_off: bool,
}

#[cfg_attr(feature = "types", derive(ts_rs::TS))]
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct TableName {
    pub schema: Option<String>,
    pub name: String,
}

#[cfg_attr(feature = "types", derive(ts_rs::TS))]
#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct TableDetails {
    pub columns: Vec<TableColumn>,
    pub links: Vec<Link>,
}

#[cfg_attr(feature = "types", derive(ts_rs::TS))]
#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct TableColumn {
    pub name: String,
    /// `None` if reports cannot use it.
    #[serde(rename = "type")]
    pub data_type: Option<DataType>,
    /// The database's own name for the type.
    pub stored_as: String,
    /// Stores a time zone.
    pub zoned: bool,
    /// Part of the primary key.
    pub key: bool,
}

/// A foreign key, in either direction.
#[cfg_attr(feature = "types", derive(ts_rs::TS))]
#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct Link {
    pub to: TableName,
    pub on: Vec<LinkPair>,
}

#[cfg_attr(feature = "types", derive(ts_rs::TS))]
#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct LinkPair {
    pub column: String,
    /// In the other table.
    pub to: String,
}

/// The questions for one kind of database server. Each may use `:schema` and `:name`, and
/// selects its columns in the order that the functions below read them.
struct Questions {
    /// Schema, name.
    tables: &'static str,
    /// Name, type, length of a MySQL `tinyint`, whether it is in the primary key.
    columns: &'static str,
    /// An id for each link, the other table's schema and name, this column, the other column.
    links: &'static str,
}

const POSTGRES: Questions = Questions {
    // Not from information_schema, which leaves out materialized views and hides the
    // constraints from those who may only read.
    tables: "SELECT n.nspname::text AS a, c.relname::text AS b
        FROM pg_catalog.pg_class c JOIN pg_catalog.pg_namespace n ON n.oid = c.relnamespace
        WHERE c.relkind IN ('r', 'p', 'v', 'm', 'f') AND NOT c.relispartition
            AND n.nspname <> 'information_schema' AND n.nspname !~ '^pg_'
            AND has_schema_privilege(n.oid, 'USAGE')
            AND (has_table_privilege(c.oid, 'SELECT') OR has_any_column_privilege(c.oid, 'SELECT'))
        ORDER BY n.nspname <> 'public', 1, 2 LIMIT 5001",
    columns: "SELECT a.attname::text AS a,
            CASE WHEN b.typtype = 'e' THEN 'enum' ELSE b.typname::text END AS b,
            0 AS c,
            EXISTS (SELECT FROM pg_catalog.pg_index i
                    WHERE i.indrelid = c.oid AND i.indisprimary AND a.attnum = ANY (i.indkey)) AS d
        FROM pg_catalog.pg_class c JOIN pg_catalog.pg_namespace n ON n.oid = c.relnamespace
        JOIN pg_catalog.pg_attribute a ON a.attrelid = c.oid
        JOIN pg_catalog.pg_type t ON t.oid = a.atttypid
        JOIN pg_catalog.pg_type b
            ON b.oid = CASE WHEN t.typtype = 'd' THEN t.typbasetype ELSE t.oid END
        WHERE n.nspname = :schema AND c.relname = :name AND a.attnum > 0 AND NOT a.attisdropped
            AND has_column_privilege(c.oid, a.attnum, 'SELECT')
        ORDER BY a.attnum",
    links: "WITH this AS (
            SELECT c.oid FROM pg_catalog.pg_class c
            JOIN pg_catalog.pg_namespace n ON n.oid = c.relnamespace
            WHERE n.nspname = :schema AND c.relname = :name
        ), keys AS (
            SELECT 'out' || k.oid AS id, k.conrelid AS here, k.confrelid AS there,
                k.conkey AS here_keys, k.confkey AS there_keys
            FROM pg_catalog.pg_constraint k WHERE k.contype = 'f' AND k.conparentid = 0
            UNION ALL
            SELECT 'in' || k.oid, k.confrelid, k.conrelid, k.confkey, k.conkey
            FROM pg_catalog.pg_constraint k WHERE k.contype = 'f' AND k.conparentid = 0
        )
        SELECT k.id AS a, n.nspname::text AS b, c.relname::text AS c, h.attname::text AS d,
            t.attname::text AS e
        FROM this JOIN keys k ON k.here = this.oid
        JOIN pg_catalog.pg_class c ON c.oid = k.there
        JOIN pg_catalog.pg_namespace n ON n.oid = c.relnamespace
        CROSS JOIN LATERAL unnest(k.here_keys, k.there_keys) WITH ORDINALITY AS p (h, t, at)
        JOIN pg_catalog.pg_attribute h ON h.attrelid = k.here AND h.attnum = p.h
        JOIN pg_catalog.pg_attribute t ON t.attrelid = k.there AND t.attnum = p.t
        WHERE has_schema_privilege(n.oid, 'USAGE') AND has_column_privilege(c.oid, t.attnum, 'SELECT')
        ORDER BY k.id DESC, p.at",
};

const MYSQL: Questions = Questions {
    tables: "SELECT CAST(NULL AS CHAR) AS a, CAST(table_name AS CHAR) AS b
        FROM information_schema.tables WHERE table_schema = DATABASE()
        ORDER BY 2 LIMIT 5001",
    columns: "SELECT CAST(column_name AS CHAR) AS a, CAST(data_type AS CHAR) AS b,
            CASE WHEN column_type LIKE 'tinyint(1)%' THEN 1 ELSE 0 END AS c,
            CASE WHEN column_key = 'PRI' THEN 1 ELSE 0 END AS d
        FROM information_schema.columns
        WHERE table_schema = DATABASE() AND table_name = :name
        ORDER BY ordinal_position",
    links: "SELECT CONCAT('out', constraint_name) AS a, CAST(NULL AS CHAR) AS b,
            CAST(referenced_table_name AS CHAR) AS c, CAST(column_name AS CHAR) AS d,
            CAST(referenced_column_name AS CHAR) AS e, ordinal_position AS f
        FROM information_schema.key_column_usage
        WHERE table_schema = DATABASE() AND table_name = :name
            AND referenced_table_schema = DATABASE()
        UNION ALL
        SELECT CONCAT('in', table_name, '.', constraint_name), CAST(NULL AS CHAR),
            CAST(table_name AS CHAR), CAST(referenced_column_name AS CHAR),
            CAST(column_name AS CHAR), ordinal_position
        FROM information_schema.key_column_usage
        WHERE referenced_table_schema = DATABASE() AND referenced_table_name = :name
            AND table_schema = DATABASE()
        ORDER BY 1 DESC, 6",
};

const SQLSERVER: Questions = Questions {
    tables: "SELECT TOP 5001 s.name AS a, o.name AS b
        FROM sys.objects o JOIN sys.schemas s ON s.schema_id = o.schema_id
        WHERE o.type IN ('U', 'V') AND o.is_ms_shipped = 0
            AND HAS_PERMS_BY_NAME(QUOTENAME(s.name) + '.' + QUOTENAME(o.name), 'OBJECT', 'SELECT') = 1
        ORDER BY CASE WHEN s.name = 'dbo' THEN 0 ELSE 1 END, s.name, o.name",
    columns: "SELECT c.name AS a, COALESCE(TYPE_NAME(c.system_type_id), 'other') AS b, 0 AS c,
            CASE WHEN EXISTS (
                SELECT 1 FROM sys.indexes i JOIN sys.index_columns k
                    ON k.object_id = i.object_id AND k.index_id = i.index_id
                WHERE i.object_id = o.object_id AND i.is_primary_key = 1
                    AND k.column_id = c.column_id
            ) THEN 1 ELSE 0 END AS d
        FROM sys.objects o JOIN sys.schemas s ON s.schema_id = o.schema_id
        JOIN sys.columns c ON c.object_id = o.object_id
        WHERE s.name = :schema AND o.name = :name AND o.type IN ('U', 'V')
        ORDER BY c.column_id",
    links: "WITH keys AS (
            SELECT 'out' + CAST(constraint_object_id AS varchar(20)) AS id,
                parent_object_id AS here, parent_column_id AS here_key,
                referenced_object_id AS there, referenced_column_id AS there_key,
                constraint_column_id AS at
            FROM sys.foreign_key_columns
            UNION ALL
            SELECT 'in' + CAST(constraint_object_id AS varchar(20)), referenced_object_id,
                referenced_column_id, parent_object_id, parent_column_id, constraint_column_id
            FROM sys.foreign_key_columns
        )
        SELECT k.id AS a, os.name AS b, o.name AS c, h.name AS d, t.name AS e
        FROM keys k
        JOIN sys.objects this ON this.object_id = k.here
        JOIN sys.schemas s ON s.schema_id = this.schema_id
        JOIN sys.objects o ON o.object_id = k.there
        JOIN sys.schemas os ON os.schema_id = o.schema_id
        JOIN sys.columns h ON h.object_id = k.here AND h.column_id = k.here_key
        JOIN sys.columns t ON t.object_id = k.there AND t.column_id = k.there_key
        WHERE s.name = :schema AND this.name = :name
            AND HAS_PERMS_BY_NAME(QUOTENAME(os.name) + '.' + QUOTENAME(o.name), 'OBJECT', 'SELECT') = 1
        ORDER BY k.id DESC, k.at",
};

const SQLITE: Questions = Questions {
    tables: r"SELECT NULL AS a, name AS b FROM sqlite_schema
        WHERE type IN ('table', 'view') AND name NOT LIKE 'sqlite\_%' ESCAPE '\'
        ORDER BY 2 LIMIT 5001",
    columns: "SELECT name AS a, type AS b, 0 AS c, pk > 0 AS d
        FROM pragma_table_xinfo(:name) WHERE hidden <> 1 ORDER BY cid",
    // A link that names no columns means the primary key of the other table.
    links: r#"SELECT 'out' || f.id AS a, NULL AS b, f."table" AS c, f."from" AS d,
            coalesce(f."to", (SELECT k.name FROM pragma_table_xinfo(f."table") k
                              WHERE k.pk = f.seq + 1)) AS e, f.seq AS f
        FROM pragma_foreign_key_list(:name) f
        UNION ALL
        SELECT 'in' || m.name || '.' || f.id, NULL, m.name,
            coalesce(f."to", (SELECT k.name FROM pragma_table_xinfo(f."table") k
                              WHERE k.pk = f.seq + 1)), f."from", f.seq
        FROM sqlite_schema m JOIN pragma_foreign_key_list(m.name) f
        WHERE m.type = 'table' AND f."table" = :name COLLATE NOCASE
        ORDER BY 1 DESC, 6"#,
};

/// A database to ask.
#[derive(Clone, Copy)]
pub enum Place<'a> {
    Server {
        dialect: Dialect,
        server: &'a crate::Server,
        password: &'a str,
    },
    /// Blocks while it reads.
    File(&'a Path),
}

impl Place<'_> {
    fn dialect(&self) -> Dialect {
        match self {
            Place::Server { dialect, .. } => *dialect,
            Place::File(_) => Dialect::Sqlite,
        }
    }

    fn questions(&self) -> &'static Questions {
        match self.dialect() {
            Dialect::Postgres => &POSTGRES,
            Dialect::Mysql => &MYSQL,
            Dialect::Sqlserver => &SQLSERVER,
            Dialect::Sqlite => &SQLITE,
        }
    }

    async fn ask(&self, sql: &str, params: &Params) -> Result<DataTable, DataError> {
        let zone = chrono_tz::UTC;
        match *self {
            Place::File(path) => crate::sqlite::describe(path, sql, params),
            Place::Server { dialect, server, password } => match dialect {
                Dialect::Mysql => {
                    crate::mysql::query(server, password, sql, params, LIMITS, zone).await
                }
                Dialect::Sqlserver => {
                    crate::sqlserver::query(server, password, sql, params, LIMITS, zone).await
                }
                Dialect::Postgres | Dialect::Sqlite => {
                    crate::postgres::query(server, password, sql, params, LIMITS, zone).await
                }
            },
        }
    }

    pub async fn tables(&self) -> Result<TableList, DataError> {
        let found = self.ask(self.questions().tables, &Params::new()).await?;
        let mut tables: Vec<_> = found
            .rows()
            .iter()
            .map(|row| TableName { schema: optional(&row[0]), name: row[1].to_plain_text() })
            .collect();
        let cut_off = tables.len() > MOST_TABLES;
        tables.truncate(MOST_TABLES);
        Ok(TableList { tables, cut_off })
    }

    pub async fn table(&self, table: &TableName) -> Result<TableDetails, DataError> {
        let text = |t: &str| Param {
            data_type: DataType::Text,
            value: ParamValue::One(Value::Text(t.into())),
        };
        let params = Params::from([
            ("schema".to_owned(), text(table.schema.as_deref().unwrap_or_default())),
            ("name".to_owned(), text(&table.name)),
        ]);
        let questions = self.questions();
        let (columns, links) = match self {
            Place::File(_) => (
                self.ask(questions.columns, &params).await?,
                self.ask(questions.links, &params).await?,
            ),
            Place::Server { .. } => tokio::try_join!(
                self.ask(questions.columns, &params),
                self.ask(questions.links, &params)
            )?,
        };
        if columns.rows().is_empty() {
            return Err(DataError::Invalid(format!(
                "the table \"{}\" does not exist, or this connection may not read it",
                table.name
            )));
        }
        let columns = columns.rows().iter().map(|row| {
            let stored_as = row[1].to_plain_text().to_lowercase();
            TableColumn {
                name: row[0].to_plain_text(),
                data_type: data_type(self.dialect(), &stored_as, row[2] == Value::Int(1)),
                zoned: matches!(stored_as.as_str(), "timestamptz" | "datetimeoffset"),
                stored_as,
                key: matches!(row[3], Value::Bool(true) | Value::Int(1)),
            }
        });
        Ok(TableDetails { columns: columns.collect(), links: group(&links) })
    }
}

/// Puts the pairs of columns of each link together.
fn group(found: &DataTable) -> Vec<Link> {
    let mut links: Vec<(&Value, Link)> = Vec::new();
    for row in found.rows() {
        // Links to a table that is not there have no column to join.
        if row[4].is_null() {
            continue;
        }
        let pair = LinkPair { column: row[3].to_plain_text(), to: row[4].to_plain_text() };
        match links.last_mut().filter(|(id, _)| **id == row[0]) {
            Some((_, link)) => link.on.push(pair),
            None => {
                let to = TableName { schema: optional(&row[1]), name: row[2].to_plain_text() };
                links.push((&row[0], Link { to, on: vec![pair] }));
            }
        }
    }
    links.into_iter().map(|(_, link)| link).collect()
}

fn optional(value: &Value) -> Option<String> {
    (!value.is_null()).then(|| value.to_plain_text())
}

fn data_type(dialect: Dialect, name: &str, is_flag: bool) -> Option<DataType> {
    if dialect == Dialect::Sqlite {
        return affinity(name);
    }
    Some(match name {
        "bool" | "bit" if dialect != Dialect::Mysql => DataType::Boolean,
        "tinyint" if is_flag => DataType::Boolean,
        "int2" | "int4" | "int8" | "tinyint" | "smallint" | "mediumint" | "int" | "bigint"
        | "year" | "bit" => DataType::Integer,
        "float4" | "float8" | "numeric" | "decimal" | "float" | "double" | "real" => {
            DataType::Decimal
        }
        // PostgreSQL has a type of the same name that depends on the server's settings.
        "money" | "smallmoney" if dialect == Dialect::Sqlserver => DataType::Decimal,
        "date" => DataType::Date,
        "timestamp" if dialect == Dialect::Sqlserver => return None,
        "timestamp" | "timestamptz" | "datetime" | "datetime2" | "smalldatetime"
        | "datetimeoffset" => DataType::DateTime,
        "text" | "varchar" | "char" | "bpchar" | "name" | "citext" | "enum" | "uuid" | "json"
        | "jsonb" | "time" | "nvarchar" | "nchar" | "ntext" | "uniqueidentifier" | "xml"
        | "tinytext" | "mediumtext" | "longtext" | "set" => DataType::Text,
        _ => return None,
    })
}

/// SQLite takes any word for a type. This follows its own rules for what they mean.
fn affinity(name: &str) -> Option<DataType> {
    let name = name.to_ascii_uppercase();
    let has = |parts: &[&str]| parts.iter().any(|p| name.contains(p));
    crate::sqlite::declared(&name).or_else(|| {
        if has(&["INT"]) {
            Some(DataType::Integer)
        } else if name.is_empty() || has(&["CHAR", "CLOB", "TEXT"]) {
            Some(DataType::Text)
        } else if has(&["BLOB", "BINARY"]) {
            None
        } else if has(&["REAL", "FLOA", "DOUB", "DEC", "NUM"]) {
            Some(DataType::Decimal)
        } else {
            Some(DataType::Text)
        }
    })
}
