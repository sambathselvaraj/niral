//! The data of a run, as `layout` sees it. Rows are read where they are and not copied.

use super::Fallible;
use crate::expr::{RowRef, failure, to_dynamic, to_value};
use crate::value::{DataTable, Value};
use rhai::{Array, Dynamic, Engine, ImmutableString};
use std::collections::HashMap;
use std::sync::{Arc, Mutex, PoisonError};

/// Every dataset by its name.
#[derive(Clone)]
pub(super) struct Data(Arc<HashMap<String, Rows>>);

impl Data {
    pub fn new(tables: &[(String, Arc<DataTable>)]) -> Self {
        let rows = |table: &Arc<DataTable>| {
            Rows::new(table.clone(), (0..table.rows().len() as u32).collect())
        };
        Data(Arc::new(tables.iter().map(|(name, table)| (name.clone(), rows(table))).collect()))
    }
}

/// Some or all rows of a dataset.
#[derive(Clone)]
pub(super) struct Rows {
    table: Arc<DataTable>,
    rows: Arc<[u32]>,
    /// By column. Going through all values and picking the rows of each is the usual way to
    /// make one page per customer, and must not read every row for every customer.
    groups: Arc<Mutex<HashMap<usize, Arc<Groups>>>>,
}

struct Groups {
    /// In order of first appearance.
    values: Vec<Value>,
    rows: HashMap<Value, Arc<[u32]>>,
}

impl Rows {
    fn new(table: Arc<DataTable>, rows: Arc<[u32]>) -> Self {
        Rows { table, rows, groups: Arc::default() }
    }

    fn row(&self, at: usize) -> Option<RowRef> {
        Some(RowRef { table: self.table.clone(), row: Some(*self.rows.get(at)?) })
    }

    fn groups(&self, column: &str) -> Fallible<Arc<Groups>> {
        let at = self.table.columns().iter().position(|c| c.name == column);
        let at = at.ok_or_else(|| failure(format!("there is no field \"{column}\"")))?;
        let mut groups = self.groups.lock().unwrap_or_else(PoisonError::into_inner);
        let made = groups.entry(at).or_insert_with(|| {
            let mut values = Vec::new();
            let mut rows: HashMap<Value, Vec<u32>> = HashMap::new();
            for &row in self.rows.iter() {
                let value = &self.table.rows()[row as usize][at];
                let found = rows.entry(value.clone().group_key()).or_insert_with(|| {
                    values.push(value.clone());
                    Vec::new()
                });
                found.push(row);
            }
            let rows = rows.into_iter().map(|(value, rows)| (value, rows.into())).collect();
            Arc::new(Groups { values, rows })
        });
        Ok(made.clone())
    }
}

pub(super) struct Iter {
    rows: Rows,
    next: usize,
}

impl Iterator for Iter {
    type Item = RowRef;

    fn next(&mut self) -> Option<RowRef> {
        self.next += 1;
        self.rows.row(self.next - 1)
    }
}

impl IntoIterator for Rows {
    type Item = RowRef;
    type IntoIter = Iter;

    fn into_iter(self) -> Iter {
        Iter { rows: self, next: 0 }
    }
}

pub(super) fn register(engine: &mut Engine) {
    engine.register_type_with_name::<Data>("data").register_indexer_get(
        |data: &mut Data, name: ImmutableString| {
            let rows = data.0.get(name.as_str()).cloned();
            rows.ok_or_else(|| failure(format!("there is no dataset \"{name}\"")))
        },
    );
    engine.register_type_with_name::<Rows>("rows").register_iterator::<Rows>();
    engine.register_indexer_get(|rows: &mut Rows, at: i64| -> Fallible<RowRef> {
        let row = usize::try_from(at).ok().and_then(|at| rows.row(at));
        row.ok_or_else(|| failure(format!("there is no row {at}; the first one is 0")))
    });
    engine.register_get("len", |rows: &mut Rows| rows.rows.len() as i64);
    engine.register_fn("len", |rows: &mut Rows| rows.rows.len() as i64);
    engine.register_fn("is_empty", |rows: &mut Rows| rows.rows.is_empty());
    engine.register_fn("distinct", |rows: &mut Rows, column: &str| -> Fallible<Array> {
        Ok(rows.groups(column)?.values.iter().map(to_dynamic).collect())
    });
    engine.register_fn(
        "matching",
        |rows: &mut Rows, column: &str, value: Dynamic| -> Fallible<Rows> {
            let value = to_value(value).map_err(|e| failure(e.message))?;
            let found = rows.groups(column)?.rows.get(&value.group_key()).cloned();
            Ok(Rows::new(rows.table.clone(), found.unwrap_or_default()))
        },
    );
}
