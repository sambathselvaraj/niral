use crate::value::{DataTable, Value};
use rhai::Dynamic;
use std::collections::HashMap;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex};

/// A named set of rows that aggregates can run over: a dataset, a group instance, or the
/// intersection behind one matrix cell.
#[derive(Debug)]
pub struct RowScope {
    pub(super) id: u64,
    pub(super) name: Option<String>,
    pub(super) table: Arc<DataTable>,
    /// Row numbers in display order.
    pub(super) rows: Arc<[u32]>,
    /// One instance per row. Aggregates without a scope look past it, to the group around it.
    pub(super) detail: bool,
}

impl RowScope {
    pub fn new(
        name: Option<&str>,
        table: Arc<DataTable>,
        rows: Arc<[u32]>,
        detail: bool,
    ) -> Arc<Self> {
        static NEXT: AtomicU64 = AtomicU64::new(0);
        Arc::new(RowScope {
            id: NEXT.fetch_add(1, Ordering::Relaxed),
            name: name.map(str::to_owned),
            table,
            rows,
            detail,
        })
    }

    pub fn whole(name: &str, table: Arc<DataTable>) -> Arc<Self> {
        let rows = (0..table.rows().len() as u32).collect();
        Self::new(Some(name), table, rows, false)
    }

    pub fn rows(&self) -> &Arc<[u32]> {
        &self.rows
    }

    pub fn is_detail(&self) -> bool {
        self.detail
    }

    pub fn table(&self) -> &Arc<DataTable> {
        &self.table
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub(super) struct CacheKey {
    pub unit: u32,
    pub keyword: &'static str,
    pub line: usize,
    pub column: usize,
    pub scope: u64,
}

#[derive(Clone)]
pub(super) enum Cached {
    One(Dynamic),
    /// The running value at each row.
    PerRow(Arc<HashMap<u32, Dynamic>>),
}

pub(super) type LookupIndex = HashMap<Value, u32>;

/// All loaded datasets, plus results reused between evaluations.
#[derive(Default)]
pub struct DataSets {
    pub(super) scopes: HashMap<String, Arc<RowScope>>,
    pub(super) cache: Mutex<HashMap<CacheKey, Cached>>,
    pub(super) lookups: Mutex<HashMap<(String, String), Arc<LookupIndex>>>,
}

impl DataSets {
    pub fn new(tables: impl IntoIterator<Item = (String, Arc<DataTable>)>) -> Self {
        let scopes = tables
            .into_iter()
            .map(|(name, table)| {
                let scope = RowScope::whole(&name, table);
                (name, scope)
            })
            .collect();
        DataSets { scopes, ..Default::default() }
    }

    pub fn get(&self, name: &str) -> Option<&Arc<RowScope>> {
        self.scopes.get(name)
    }
}

/// Where in the report an expression is being evaluated.
#[derive(Clone)]
pub struct Context {
    pub data: Arc<DataSets>,
    /// Outermost first.
    pub scopes: Vec<Arc<RowScope>>,
    /// The row that `fields` refers to. Defaults to the first row of the innermost scope.
    pub row: Option<u32>,
    /// Page number and page count, in page headers and footers.
    pub page: Option<(u32, u32)>,
}

impl Context {
    pub fn new(data: Arc<DataSets>, dataset: Option<&str>) -> Self {
        let scopes = dataset.and_then(|d| data.get(d)).cloned().into_iter().collect();
        Context { data, scopes, row: None, page: None }
    }

    pub fn within(&self, scope: Arc<RowScope>) -> Self {
        let mut inner = self.clone();
        inner.row = scope.rows.first().copied();
        inner.scopes.push(scope);
        inner
    }

    pub(super) fn current(&self) -> Option<RowRef> {
        let scope = self.scopes.last()?;
        let row = self.row.or_else(|| scope.rows.first().copied());
        Some(RowRef { table: scope.table.clone(), row })
    }

    /// The row of the table around this one, if that is about another dataset.
    pub(super) fn outer(&self) -> Option<RowRef> {
        let inner = self.scopes.last()?;
        let scope = self.scopes.iter().rev().find(|s| !Arc::ptr_eq(&s.table, &inner.table))?;
        Some(RowRef { table: scope.table.clone(), row: scope.rows.first().copied() })
    }

    pub(super) fn default_scope(&self) -> Option<&Arc<RowScope>> {
        self.scopes.iter().rev().find(|s| !s.detail)
    }

    pub(super) fn named_scope(&self, name: &str) -> Option<&Arc<RowScope>> {
        self.scopes
            .iter()
            .rev()
            .find(|s| s.name.as_deref() == Some(name))
            .or_else(|| self.data.get(name))
    }
}

/// The value of `fields`. With no row, every field is null.
#[derive(Clone)]
pub(crate) struct RowRef {
    pub table: Arc<DataTable>,
    pub row: Option<u32>,
}
