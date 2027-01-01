//! Tables, matrices and charts.

use crate::convert::{Group, Kind, Place, Table};
use crate::report::{Importer, blocked, group_expressions, value};
use crate::xml::{Xml, find, is_true, list, name, text};
use reporter_engine::model::{
    self, Cell, Chart, ChartForm, ChartValue, Item, ItemKind, Legend, Member, PageBreak, Rectangle,
    Sort, Tablix, TablixRow,
};
use reporter_engine::units::Um;

/// The narrowest column Niral has.
const NARROWEST: Um = Um(1000);

fn length(node: Xml, path: &str) -> Option<Um> {
    crate::names::size(text(node, path)?)
}

fn members<'a>(node: Xml<'a>) -> Vec<Xml<'a>> {
    list(node, "TablixMembers", "TablixMember")
}

fn is_group(member: Xml) -> bool {
    find(member, "Group").is_some()
}

fn has_group(member: Xml) -> bool {
    is_group(member) || members(member).into_iter().any(has_group)
}

/// The place of each body row or column: the groups around it.
fn leaves(node: Xml, around: &[Group], out: &mut Vec<Vec<Group>>, depth: usize) {
    for m in members(node) {
        let inner = within(m, around);
        if members(m).is_empty() || depth > 30 {
            out.push(inner);
        } else {
            leaves(m, &inner, out, depth + 1);
        }
    }
}

fn within(member: Xml, around: &[Group]) -> Vec<Group> {
    let mut groups = around.to_vec();
    if let Some(g) = find(member, "Group") {
        let detail = group_expressions(member).is_empty();
        groups.push(Group { name: name(g).into(), detail });
    }
    groups
}

/// Sizes of the header levels, along the branch that has the most of them.
fn header_sizes(node: Xml, depth: usize) -> Vec<Um> {
    if depth > 30 {
        return Vec::new();
    }
    let branch = |m: Xml| {
        let own = length(m, "TablixHeader/Size");
        own.into_iter().chain(header_sizes(m, depth + 1)).collect::<Vec<_>>()
    };
    // The first of the longest, where `max_by_key` would take the last.
    members(node).into_iter().map(branch).rev().max_by_key(Vec::len).unwrap_or_default()
}

impl<'a> Importer<'a> {
    pub fn tablix(&mut self, node: Xml<'a>, item: &str, around: &Place) -> ItemKind {
        let outer = around.table.as_ref();
        let dataset = match (text(node, "DataSetName"), outer, &self.names.datasets[..]) {
            (Some(name), ..) => name.trim().to_owned(),
            (None, Some(outer), _) => outer.dataset.clone(),
            // It may be left out if there is only one.
            (None, None, [only]) => only.name.clone(),
            _ => return self.placeholder(item, "A table without a dataset"),
        };
        if outer.is_some_and(|o| o.dataset != dataset) {
            self.must_fix(
                item,
                "This table shows another dataset than the table around it. Niral shows all of its \
                 rows each time. Pick those that belong there with a condition such as \
                 fields.order_id == outer.order_id.",
                None,
            );
        }
        let column_root = find(node, "TablixColumnHierarchy");
        let row_root = find(node, "TablixRowHierarchy");
        let (Some(column_root), Some(row_root)) = (column_root, row_root) else {
            return self.placeholder(item, "A table without rows or columns");
        };
        let matrix = members(column_root).into_iter().any(has_group);
        let table = Table {
            name: name(node).into(),
            dataset: dataset.clone(),
            filtered: find(node, "Filters").is_some(),
            matrix,
        };
        let outer = outer.is_some().then(|| Box::new(around.clone()));
        let place = Place { table: Some(table), groups: Vec::new(), outer };

        let (filter, top) = self.region_filter(node, item, &place, &dataset, true);
        let sorts = self.sorts(node, item, &place);
        if !sorts.is_empty() && (matrix || self.has_unsorted_group(row_root)) {
            self.must_fix(
                item,
                "SSRS sorts all rows of this table before it groups them. Niral sorts each group. \
                 Set the order on the groups.",
                None,
            );
        }

        let mut columns: Vec<Um> = list(node, "TablixBody/TablixColumns", "TablixColumn")
            .into_iter()
            .map(|c| length(c, "Width").unwrap_or(Um(25_400)))
            .collect();
        for width in &mut columns {
            *width = (*width).max(NARROWEST);
        }

        let (mut row_places, mut column_places) = (Vec::new(), Vec::new());
        leaves(row_root, &[], &mut row_places, 0);
        leaves(column_root, &[], &mut column_places, 0);
        let mut rows = Vec::new();
        for (r, row) in list(node, "TablixBody/TablixRows", "TablixRow").into_iter().enumerate() {
            let height = length(row, "Height").unwrap_or(Um::ZERO).max(Um::ZERO);
            let mut cells = Vec::new();
            for (c, cell) in list(row, "TablixCells", "TablixCell").into_iter().enumerate() {
                let mut place = place.clone();
                // In a matrix the row's groups come first, and the column's inside them.
                place.groups = row_places.get(r).cloned().unwrap_or_default();
                place.groups.extend(column_places.get(c).cloned().unwrap_or_default());
                let width = columns.get(c).copied().unwrap_or(NARROWEST);
                cells.push(self.cell(cell, &place, width, height));
            }
            rows.push(TablixRow { height, cells });
        }

        let detail_sorts = if matrix { Vec::new() } else { sorts };
        let row_groups = self.members(row_root, item, &place, true, &detail_sorts, 0);
        let mut column_groups = self.members(column_root, item, &place, false, &[], 0);
        // Ordinary columns need no description.
        if column_groups.iter().all(|m| *m == Member::default()) {
            column_groups.clear();
        }
        if let Some(style) = find(node, "Style")
            && self.borders(style, item, &place) != model::Borders::default()
        {
            self.check(
                item,
                "The line around the whole table was left out. Use the borders of its cells.",
                None,
            );
        }

        ItemKind::Tablix(Box::new(Tablix {
            dataset,
            filter,
            top,
            columns,
            rows,
            row_groups,
            column_groups,
            row_header_widths: header_sizes(row_root, 0)
                .into_iter()
                .map(|w| w.max(NARROWEST))
                .collect(),
            column_header_heights: header_sizes(column_root, 0),
            corner: self.corner(node, item, &place),
            no_rows_text: self.fixed_text(node, "NoRowsMessage", item),
        }))
    }

    fn fixed_text(&mut self, node: Xml, path: &str, item: &str) -> Option<String> {
        let source = text(node, path)?;
        if source.starts_with('=') {
            self.check(
                item,
                "The text for no data is worked out by an expression, which was left out.",
                Some(source),
            );
            return None;
        }
        Some(source.to_owned())
    }

    fn has_unsorted_group(&self, root: Xml) -> bool {
        members(root).into_iter().any(|m| {
            let unsorted = !group_expressions(m).is_empty() && find(m, "SortExpressions").is_none();
            unsorted || self.has_unsorted_group(m)
        })
    }

    fn sorts(&mut self, node: Xml, item: &str, place: &Place) -> Vec<Sort> {
        let mut out = Vec::new();
        for s in list(node, "SortExpressions", "SortExpression") {
            let source = text(s, "Value").unwrap_or_default();
            match value(source, None).and_then(|ast| self.convert(&ast, place)) {
                Ok(code) => out.push(Sort {
                    by: code.text,
                    descending: text(s, "Direction") == Some("Descending"),
                }),
                Err(reason) => {
                    let message = format!("An order was left out: {reason}. Set it again.");
                    self.must_fix(item, &message, Some(source));
                }
            }
        }
        out
    }

    fn members(
        &mut self,
        node: Xml<'a>,
        item: &str,
        around: &Place,
        is_row: bool,
        detail_sorts: &[Sort],
        depth: usize,
    ) -> Vec<Member> {
        if depth > 30 {
            return Vec::new();
        }
        let mut out = Vec::new();
        for m in members(node) {
            let mut place = around.clone();
            place.groups = within(m, &around.groups);
            let header = find(m, "TablixHeader").map(|h| {
                let along = length(h, "Size").unwrap_or(NARROWEST);
                // How long the header is across the other way depends on the data.
                let (width, height) = if is_row { (along, Um::ZERO) } else { (Um(25_400), along) };
                self.cell(h, &place, width, height)
            });
            let visible = find(m, "Visibility").map(|_| self.visible(m, item, &place));
            let mut group = None;
            let mut page_break = PageBreak::None;
            if let Some(g) = find(m, "Group") {
                let group_name = name(g).to_owned();
                let mut by = Vec::new();
                for source in group_expressions(m) {
                    match value(source, None).and_then(|ast| self.convert(&ast, around)) {
                        Ok(code) => by.push(code.text),
                        Err(reason) => {
                            let message = format!(
                                "What the group {group_name} goes by was not converted: {reason}. \
                                 The report does not run until you replace it."
                            );
                            self.must_fix(item, &message, Some(source));
                            by.push(blocked(source));
                        }
                    }
                }
                let mut sort = self.sorts(m, item, &place);
                if by.is_empty() {
                    sort.extend_from_slice(detail_sorts);
                }
                let (filter, top) = self.group_filter(g, item, &place);
                if find(g, "Parent").is_some() {
                    self.must_fix(
                        item,
                        "The group puts records below their parents, such as staff below their \
                         manager. Niral lists them without that.",
                        text(g, "Parent"),
                    );
                }
                page_break = self.page_break(g, item, is_row);
                group = Some(model::Group { name: group_name, by, sort, filter, top });
            }
            let children = self.members(m, item, &place, is_row, detail_sorts, depth + 1);
            let repeat = is_row && !has_group(m) && is_true(m, "RepeatOnNewPage");
            let repeat = repeat && text(m, "KeepWithGroup") != Some("Before");
            if is_row && !repeat && is_true(m, "RepeatOnNewPage") && group.is_none() {
                self.check(
                    item,
                    "Rows printed at the end of each page are now printed once.",
                    None,
                );
            }
            out.push(Member {
                keep_together: is_row && group.is_some() && is_true(m, "KeepTogether"),
                group,
                header,
                children,
                visible,
                repeat,
                page_break,
            });
        }
        out
    }

    fn page_break(&mut self, group: Xml, item: &str, is_row: bool) -> PageBreak {
        let Some(place) = text(group, "PageBreak/BreakLocation") else { return PageBreak::None };
        if !is_row {
            self.check(item, "A page break between groups of columns was left out.", None);
            return PageBreak::None;
        }
        if find(group, "PageBreak/Disabled").is_some() {
            self.check(
                item,
                "The page break could be turned off by a rule. Niral always breaks here.",
                text(group, "PageBreak/Disabled"),
            );
        }
        if is_true(group, "PageBreak/ResetPageNumber") {
            self.check(item, "Page numbers started again with each group. Niral counts on.", None);
        }
        match place.trim() {
            "Between" => PageBreak::Between,
            "Start" => PageBreak::Before,
            "End" => PageBreak::After,
            "StartAndEnd" => {
                self.check(item, "The page break after the last group was left out.", None);
                PageBreak::Before
            }
            _ => PageBreak::None,
        }
    }

    /// The content of a body cell, a group header or the corner.
    fn cell(&mut self, node: Xml<'a>, place: &Place, width: Um, height: Um) -> Cell {
        let Some(contents) = find(node, "CellContents") else { return Cell::default() };
        let col_span = text(contents, "ColSpan").and_then(|s| s.trim().parse().ok()).unwrap_or(1);
        Cell { col_span, content: self.contents(contents, place, width, height) }
    }

    fn contents(
        &mut self,
        contents: Xml<'a>,
        place: &Place,
        width: Um,
        height: Um,
    ) -> Option<ItemKind> {
        for node in contents.children().filter(|n| n.is_element()) {
            let item = self.unique(name(node));
            // What is directly in a cell has no name in Niral, so notes name the table too.
            let table = place.table.as_ref().map_or("", |t| &t.name);
            let label = format!("{item} (in {table})");
            let Some(kind) = self.kind(node, &label, place, 1) else { continue };
            let visible = self.visible(node, &label, place);
            let direct =
                matches!(kind, ItemKind::Text(_) | ItemKind::Image(_) | ItemKind::Rectangle(_));
            if direct && visible == true.into() {
                return Some(kind);
            }
            // A cell has no rule for hiding what is in it, and takes no lines or charts. A table
            // can only be edited with a name of its own.
            let inner = Item {
                name: self.unique(&format!("{item}_content")),
                x: Um::ZERO,
                y: Um::ZERO,
                width,
                height,
                visible,
                new_page: false,
                kind,
            };
            return Some(ItemKind::Rectangle(Rectangle {
                items: vec![inner],
                ..Default::default()
            }));
        }
        None
    }

    /// SSRS divides the corner into cells, and Niral has one.
    fn corner(&mut self, node: Xml<'a>, item: &str, place: &Place) -> Cell {
        let heights = find(node, "TablixColumnHierarchy").map(|n| header_sizes(n, 0));
        let widths = find(node, "TablixRowHierarchy").map(|n| header_sizes(n, 0));
        let (heights, widths) = (heights.unwrap_or_default(), widths.unwrap_or_default());
        let sum = |sizes: &[Um], from: usize, count: usize| -> Um {
            sizes.iter().skip(from).take(count).copied().sum()
        };
        let mut found = Vec::new();
        for (r, row) in
            list(node, "TablixCorner/TablixCornerRows", "TablixCornerRow").into_iter().enumerate()
        {
            for (c, cell) in crate::xml::children(row, "TablixCornerCell").enumerate() {
                let Some(contents) = find(cell, "CellContents") else { continue };
                let span = |path| -> usize {
                    text(contents, path).and_then(|s| s.trim().parse().ok()).unwrap_or(1)
                };
                let (width, height) =
                    (sum(&widths, c, span("ColSpan")), sum(&heights, r, span("RowSpan")));
                if let Some(kind) = self.contents(contents, place, width, height) {
                    found.push((sum(&widths, 0, c), sum(&heights, 0, r), width, height, kind));
                }
            }
        }
        let content = match found.len() {
            0 => None,
            1 if found[0].0 == Um::ZERO && found[0].1 == Um::ZERO => found.pop().map(|f| f.4),
            _ => {
                let items = found
                    .into_iter()
                    .map(|(x, y, width, height, kind)| Item {
                        name: self.unique(&format!("{item}_corner")),
                        x,
                        y,
                        width,
                        height,
                        visible: true.into(),
                        new_page: false,
                        kind,
                    })
                    .collect();
                Some(ItemKind::Rectangle(Rectangle { items, ..Default::default() }))
            }
        };
        Cell { col_span: 1, content }
    }

    // Charts.

    pub fn chart(&mut self, node: Xml, item: &str) -> ItemKind {
        match self.simple_chart(node, item) {
            Ok(chart) => ItemKind::Chart(Box::new(chart)),
            Err(reason) => self.placeholder(item, &format!("A chart ({reason})")),
        }
    }

    fn simple_chart(&mut self, node: Xml, item: &str) -> Result<Chart, String> {
        let dataset = match (text(node, "DataSetName"), &self.names.datasets[..]) {
            (Some(name), _) => name.trim().to_owned(),
            (None, [only]) => only.name.clone(),
            _ => return Err("it has no dataset".into()),
        };
        let place = Place {
            table: Some(Table {
                name: name(node).into(),
                dataset: dataset.clone(),
                filtered: find(node, "Filters").is_some(),
                matrix: false,
            }),
            groups: Vec::new(),
            outer: None,
        };
        let series = list(node, "ChartData/ChartSeriesCollection", "ChartSeries");
        let form_of = |s: &Xml| {
            let subtype = text(*s, "Subtype").unwrap_or("Plain");
            let stacked = subtype == "Stacked";
            Some(match (text(*s, "Type").unwrap_or("Column"), subtype) {
                ("Column", "Plain" | "Stacked") => (ChartForm::Column, stacked),
                ("Bar", "Plain" | "Stacked") => (ChartForm::Bar, stacked),
                ("Line", "Plain") => (ChartForm::Line, false),
                ("Shape", "Pie" | "ExplodedPie" | "Plain") => (ChartForm::Pie, false),
                _ => return None,
            })
        };
        let (form, stacked) = series.first().and_then(form_of).ok_or("Niral has no such kind")?;
        if series.iter().any(|s| form_of(s) != Some((form, stacked))) {
            return Err("it mixes several kinds".into());
        }

        let chart_members = |path: &'static str| list(node, path, "ChartMember");
        let categories = chart_members("ChartCategoryHierarchy/ChartMembers");
        let [category] = &categories[..] else { return Err("it has several categories".into()) };
        let splits = chart_members("ChartSeriesHierarchy/ChartMembers");
        let deeper = |m: &Xml| find(*m, "ChartMembers").is_some();
        if deeper(category) || splits.iter().any(deeper) {
            return Err("its groups are nested".into());
        }

        let code = |i: &mut Self, source: &str| {
            value(source, None).and_then(|ast| i.convert(&ast, &place)).map(|c| (c.text, c.kind))
        };
        // Grouped by one thing and named after another, so the names decide.
        let grouping = |i: &mut Self, m: Xml| -> Result<Option<(String, Kind)>, String> {
            let by = group_expressions(m);
            let [by] = by[..] else {
                return if by.is_empty() {
                    Ok(None)
                } else {
                    Err("it groups by several values".into())
                };
            };
            let label = text(m, "Label").filter(|l| l.starts_with('=') && l.trim() != by.trim());
            if label.is_some() {
                i.check(item, "The chart now groups by the names it shows. Two groups with the same name become one.", Some(by));
            }
            code(i, label.unwrap_or(by)).map(Some)
        };
        let (category_code, category_kind) =
            grouping(self, *category)?.ok_or("it has no categories")?;
        let split = match &splits[..] {
            [one] => grouping(self, *one)?,
            _ => None,
        };
        let labels: Vec<_> = splits.iter().map(|m| text(*m, "Label").unwrap_or_default()).collect();

        let mut values = Vec::new();
        for (n, s) in series.iter().enumerate() {
            let points = list(*s, "ChartDataPoints", "ChartDataPoint");
            let y = points.first().and_then(|p| text(*p, "ChartDataPointValues/Y"));
            let source = y.ok_or("it has no values")?;
            let (value, _) = code(self, source)?;
            let label = labels.get(n).copied().filter(|l| !l.is_empty() && !l.starts_with('='));
            values.push(ChartValue { value, label: label.unwrap_or(name(*s)).into() });
        }
        if split.is_some() && values.len() > 1
            || form == ChartForm::Pie && (values.len() > 1 || split.is_some())
        {
            return Err("it splits several values into series".into());
        }

        let (filter, _) = self.region_filter(node, item, &place, &dataset, false);
        let (category_filter, top) = match find(*category, "Group") {
            Some(group) => self.group_filter(group, item, &place),
            None => (None, None),
        };
        if splits.iter().any(|m| find(*m, "Group/Filters").is_some()) {
            return Err("its series have a filter of their own".into());
        }
        let title =
            list(node, "ChartTitles", "ChartTitle").into_iter().find_map(|t| text(t, "Caption"));
        let title = match title {
            Some(t) if t.starts_with('=') => {
                match value(t, None).and_then(|a| self.convert(&a, &place)) {
                    Ok(code) => format!("={}", code.text),
                    Err(reason) => {
                        self.check(item, &format!("The title was left out: {reason}."), Some(t));
                        String::new()
                    }
                }
            }
            Some(t) => t.trim().to_owned(),
            None => String::new(),
        };
        let shows_values = series.iter().any(|s| {
            is_true(*s, "ChartDataLabel/Visible")
                || list(*s, "ChartDataPoints", "ChartDataPoint")
                    .iter()
                    .any(|p| is_true(*p, "ChartDataLabel/Visible"))
        });
        let legends = list(node, "ChartLegends", "ChartLegend");
        let has_legend = legends.iter().any(|l| !is_true(*l, "Hidden"));
        self.check(
            item,
            "The chart keeps its data and kind. Colours, axes and fonts are Niral's own.",
            None,
        );
        let sort = self.sorts(*category, item, &place);
        Ok(Chart {
            dataset,
            filter,
            form,
            category: category_code,
            category_filter,
            top,
            category_format: (category_kind == Kind::Date).then(|| "d".into()),
            sort,
            series: split.map(|s| s.0),
            values,
            format: None,
            title,
            legend: if has_legend { Legend::Bottom } else { Legend::None },
            stacked,
            show_values: shows_values,
            other_label: "Other".into(),
            colors: Vec::new(),
            text_size: 8.0,
            no_rows_text: self.fixed_text(node, "ChartNoDataMessage/Caption", item),
        })
    }
}
