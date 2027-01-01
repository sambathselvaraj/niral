# How Niral reports are written

A report has parameters, datasets and components on pages. It is written in one of two formats:

- **definition**: JSON. People can go on with it by drag and drop. Use this unless something below needs a script.
- **script**: a program in Rhai that makes the report each time it runs. It can loop over the data and use conditions, for
  example to give each customer a page with several tables. Drag and drop is turned off for such a report.

Work in this order: look at the tables, write the datasets, check them with get_sample_data, write the components, and
look at the result with preview_report.

## Definition

```json
{
    "schema_version": 1,
    "name": "Sales by customer",
    "page": {"width": 210000, "height": 297000, "margin_top": 15000, "margin_right": 15000, "margin_bottom": 15000, "margin_left": 15000},
    "locale": {"language": "en-US", "currency": "USD", "time_zone": "UTC"},
    "parameters": [
        {"name": "minimum", "label": "Smallest amount", "type": "decimal", "default": 0}
    ],
    "datasets": [
        {"name": "Sales", "source": {"type": "manual",
            "columns": [{"name": "customer", "type": "text"}, {"name": "item", "type": "text"}, {"name": "sold_on", "type": "date"}, {"name": "amount", "type": "decimal"}],
            "rows": [["Anna", "Paper", "2026-01-05", 125.5], ["Ben", "Ink", "2026-01-09", 60], ["Anna", "Pens", "2026-02-11", 37.25]]}}
    ],
    "body": {
        "height": 130000,
        "items": [
            {"type": "text", "name": "Title", "width": 180000, "height": 10000, "text": "=globals.report_name", "style": {"size": 18, "bold": true}},
            {"type": "tablix", "name": "Sales table", "y": 14000, "width": 180000, "height": 30000, "dataset": "Sales",
                "filter": "fields.amount >= params.minimum",
                "columns": [100000, 40000, 40000],
                "rows": [
                    {"height": 7000, "cells": [
                        {"content": {"type": "text", "text": "Item", "style": {"bold": true, "background": "#e8eaf5"}}},
                        {"content": {"type": "text", "text": "Date", "style": {"bold": true, "background": "#e8eaf5"}}},
                        {"content": {"type": "text", "text": "Amount", "style": {"bold": true, "background": "#e8eaf5", "align": "right"}}}]},
                    {"height": 7000, "cells": [
                        {"col_span": 2, "content": {"type": "text", "text": "=fields.customer", "style": {"bold": true}}},
                        {},
                        {"content": {"type": "text", "text": "=sum(fields.amount)", "format": "N2", "style": {"bold": true}}}]},
                    {"height": 6000, "cells": [
                        {"content": {"type": "text", "text": "=fields.item"}},
                        {"content": {"type": "text", "text": "=fields.sold_on", "format": "d"}},
                        {"content": {"type": "text", "text": "=fields.amount", "format": "N2"}}]},
                    {"height": 7000, "cells": [
                        {"col_span": 2, "content": {"type": "text", "text": "Total", "style": {"bold": true}}},
                        {},
                        {"content": {"type": "text", "text": "=sum(fields.amount)", "format": "N2", "style": {"bold": true, "border": {"top": {"width": 300, "color": "#000000"}}}}}]}
                ],
                "row_groups": [
                    {"repeat": true},
                    {"group": {"name": "Customer", "by": ["fields.customer"], "sort": [{"by": "fields.customer"}]}, "keep_together": true,
                        "children": [{}, {"group": {"name": "Sale", "sort": [{"by": "fields.sold_on"}]}}]},
                    {}
                ],
                "no_rows_text": "There are no sales."},
            {"type": "chart", "name": "Sales chart", "y": 60000, "width": 180000, "height": 70000, "dataset": "Sales", "form": "column",
                "category": "fields.customer", "values": [{"value": "sum(fields.amount)", "label": "Amount"}], "format": "N0", "title": "Sales by customer"}
        ]
    },
    "page_footer": {
        "height": 10000,
        "items": [
            {"type": "text", "name": "Page number", "y": 3000, "width": 180000, "height": 6000,
                "text": "=`Page ${globals.page} of ${globals.total_pages}`", "style": {"size": 8, "align": "right", "color": "#666666"}}
        ]
    }
}
```

- **Lengths are micrometres**: 1 mm is 1000. This applies to every position, size, margin, padding, border width and thickness. Only `size` and
  `text_size` are points.
- Positions count from the top left corner inside the margins. A4 with margins of 15 mm leaves a width of 180000.
- It is JSON, so quotes inside an expression are written `\"`: `"=sum(fields.amount, \"Sales\")"`.
- Leave out what has its usual value. A name that does not exist is an error.
- `page_header` and `page_footer` have a fixed `height` and are printed on every page. The `body` grows over as many pages as it needs.
- When a table or text grows, everything below it moves down. So give a table the height of its `rows` together, and place what follows below that.
  Only components that stand beside it stay.
- `script` holds helper functions in Rhai, `fn net(a) { … }`, that all expressions can call.

## Components

Every component in `items` has `type`, a `name` of its own, `width` and `height`. Optional are `x`, `y`, `visible` (true, false or an
expression) and, directly in the body only, `new_page`: true, which starts a new page with it and everything at or below its top.

| type | Properties |
| --- | --- |
| text | `text`, `format`, `style`. Grows downwards when it does not fit. For several looks in one text, leave out `text` and `format` and give `parts`: `[{"text": "Total: "}, {"text": "=sum(fields.amount)", "format": "N2", "bold": true}]`. Each part can have `font`, `size`, `bold`, `italic` and `color`; the rest comes from `style`. `\n` starts a new line |
| line | `thickness`, `color`. From its top left to its bottom right corner, so a horizontal line has `height` 0 |
| rectangle | `background`, `border`, `items`: components placed from its corner |
| image | `source`: the id of an uploaded picture, a `data:` address, or an expression. `fit`: "contain" or "stretch" |
| barcode | `value`, `symbology`: "code128", "code39", "ean13" or "qr" |
| chart | see Charts |
| subreport | another report: `report` is the id of a published one, and `parameters` has a fixed text or an expression for its parameters: `{"customer": "=fields.id"}`. get_report_parameters lists them. What is left out gets the default of that report. It grows downwards, and its page header and footer are not shown. Not in a page header or footer |
| tablix | a table or matrix, see Tables |

**style**: `font` ("sans", "serif", "mono"), `size` in points (9), `bold`, `italic`, `color`, `background`, `align` ("auto" puts numbers right; "left",
"center", "right", "justify"), `valign` ("top", "middle", "bottom"), `padding` (700), `border` with `top`, `right`, `bottom`, `left`, each
`{"width": 200, "color": "#999999"}`. `size`, `bold`, `italic` and all colors can be expressions.

## Tables

A `tablix` is a grid. `columns` are the widths. `rows` lists every kind of row once, with its `height` and exactly one cell for each column.

- A cell is `{"content": {"type": "text", …}}`, or `{}` if it is empty. The content is a component without name, position and size. With `col_span` 2, the next cell
  is covered, but must still be there as `{}`.
- A cell can hold text, an image, a barcode, a subreport or a rectangle. For a chart, line or tablix in a cell, put it into the `items` of a rectangle.
- A tablix in a cell, such as the items of each order, needs rows of its own. With another dataset, its `filter` picks them by comparing with the row
  around it, which is `outer`: `"filter": "fields.order_id == outer.id"`. With the same dataset it gets the rows of the group around it. Give its row the
  height of the inner `rows` together; it grows by itself. `page_break` has no effect in it.
- `row_groups` says how the rows repeat. Its innermost entries stand for the `rows`, in the same order and number.
  - `{}` is a row that is there once. `{"repeat": true}` is a heading that is printed again on every page.
  - `{"group": {"name": "Sale"}}` repeats for every record.
  - `{"group": {"name": "Customer", "by": ["fields.customer"], "sort": [{"by": "fields.customer", "descending": false}]}, "children": […]}` repeats for every
    customer. `children` has the rows inside, such as a heading, the records and a subtotal.
  - `visible`, `keep_together` and `page_break` ("none", "before", "between", "after") belong next to `group`.
  - Inside `group`, `filter` leaves out groups: `"filter": "sum(fields.amount) > 1000"`. `top` keeps the largest: `"top": {"by": "sum(fields.amount)", "count": 10}`,
    optionally with `"smallest": true`, or `"percent": true` for a share. Equal ones at the end are all kept. `sort` is separate. Totals outside the group still
    count what is left out.
- Group names are different from each other, also between tables.
- `filter` is an expression that picks rows for this table only, and `top` keeps only the largest of them. `no_rows_text` is shown if there are none.

**A matrix** also has columns that repeat. Its row and column headings are `header` cells of the groups:

```json
{"type": "tablix", "name": "Matrix", "width": 180000, "height": 14000, "dataset": "Sales",
    "columns": [30000], "row_header_widths": [40000], "column_header_heights": [7000],
    "corner": {"content": {"type": "text", "text": "Customer"}},
    "rows": [{"height": 7000, "cells": [{"content": {"type": "text", "text": "=sum(fields.amount)", "format": "N0"}}]}],
    "row_groups": [{"group": {"name": "Matrix customer", "by": ["fields.customer"]}, "header": {"content": {"type": "text", "text": "=fields.customer"}}}],
    "column_groups": [{"group": {"name": "Matrix month", "by": ["start_of_month(fields.sold_on)"], "sort": [{"by": "start_of_month(fields.sold_on)"}]},
        "header": {"content": {"type": "text", "text": "=fields.sold_on", "format": "MMM yyyy"}}}]}
```

## Charts

`dataset`, `form` ("column", "bar", "line", "pie"), `category` and `values` are needed. Several `values` make one series each, named by their `label`.
Or give one value and split it with `series`, an expression. Optional: `filter`, `sort` (`[{"by": "sum(fields.amount)", "descending": true}]`), `top` (the largest categories, as in a group),
`category_filter` (categories for which it is not true are left out), `category_format`,
`format`, `title`, `legend` ("bottom", "right", "none"), `stacked`, `show_values`, `other_label`, `colors`, `text_size`, `no_rows_text`. More than seven series or six
slices are combined into "Other", so a pie suits few categories.

## Parameters

`name`, `label` (the question people see), `type`, `required`, `multi` (several values), `default` (a value, a list, or an expression such as
`"=start_of_month(today())"`), `default_from` in place of `default` (`{"dataset": "Cities", "value": "id"}`: the first value in that
column, or all with `multi`), `hidden` and `options`:

- `{"from": "list", "items": [{"value": "N", "label": "North"}]}`
- `{"from": "dataset", "dataset": "Regions", "value": "id", "label": "name"}`. That dataset can use only parameters declared before this one,
  for example to list the cities of a country.

With `"hidden": true` nobody is asked, and only people who can change the report can set another value. A hidden parameter with the default
`"=globals.username"`, used in the SQL, shows people only their own rows.

Types are `text`, `integer`, `decimal`, `boolean`, `date` and `date_time`.

## Datasets

`name`, `source`, and if needed `column_types` (`[{"name": "code", "type": "text"}]`, to correct a type) and `transform`, a script
that receives `rows` and ends with the rows to use, such as `rows.filter(|r| r.amount > params.minimum)`.

- **SQL**: `{"type": "query", "connection": "<id>", "sql": "SELECT …"}`. Write parameters as `:name`, never inside quotes, and declare each in `parameters`. For a parameter
  with `multi`: `id = ANY(:ids)` in PostgreSQL, `id IN (:ids)` in MySQL and SQL Server, `id IN (SELECT value FROM json_each(:ids))` in SQLite. Only reading works.
  Give calculated columns a name with AS. Leave grouping and totals to the report unless there are very many rows. People need the permission to write SQL.
- **Chosen tables**, for people without that permission:

```json
{"type": "tables", "connection": "<id>",
    "tables": [
        {"id": "o", "schema": "public", "name": "orders"},
        {"id": "c", "schema": "public", "name": "customers", "join": {"required": true, "on": [{"column": "id", "to": {"table": "o", "column": "customer_id"}}]}}],
    "columns": [{"table": "o", "column": "amount", "name": "amount"}, {"table": "c", "column": "name", "name": "customer"}],
    "filters": [{"table": "o", "column": "ordered_on", "type": "date", "test": "at_least", "value": {"parameter": "from"}, "optional": true},
        {"table": "o", "column": "status", "type": "text", "test": "one_of", "value": {"fixed": ["paid", "sent"]}}],
    "any": false, "distinct": false, "sort": [{"table": "o", "column": "ordered_on", "descending": false}]}
```

  Tests: is, is_not, one_of, not_one_of, contains, starts_with, more_than, at_least, less_than, at_most, empty, not_empty. Set `zoned` if describe_table does. With
  `any`, one matching filter is enough.
- **A shared dataset**: `{"type": "shared", "id": "<id>"}`. **An uploaded file**: `{"type": "file", "id": "<id>"}`, with `sheet` for Excel or `path` to the list in JSON.
- **Typed in**: `manual`, as in the example above.

When a heading is joined to its lines, its own amounts repeat for each line, and a sum counts them several times. Sum the amounts of the lines.

## Expressions

Texts, colors, titles, image sources, `visible` and defaults are expressions if they start with `=`. `filter`, `by`, `category`, `series` and the `value` of a chart always
are, and need no `=`. The language is Rhai.

| Write | To get |
| --- | --- |
| `fields.amount`, `fields["Unit Price"]` | a field of the current row |
| `outer.id` | in a tablix in a cell: a field of the row around it, if that is of another dataset |
| `params.year` | a parameter |
| `globals.page`, `globals.total_pages` | page numbers, only in page header and footer |
| `globals.run_at`, `globals.report_name`, `globals.user`, `globals.username`, `globals.groups` | facts about this run |
| `sum`, `avg`, `min`, `max`, `count()`, `count_distinct`, `first`, `last` | a summary of the rows of the group it stands in |
| `sum(fields.amount, "Customer")` | the same for a group further out, by its name, or for a whole dataset |
| `running_sum(fields.amount)`, `row_number()` | values that build up |
| `lookup(fields.id, "Customers", "id", "name")` | a value from another dataset |
| `format(x, "N2")`, `round(x, 2)`, `text(x)`, `number("12")` | conversions |
| `today()`, `now()`, `date("2026-01-31")`, `add_days(d, 30)`, `add_months(d, 1)`, `start_of_month(d)`, `days_between(a, b)`, `d.year`, `d.quarter`, `d.month`, `d.day`, `d.weekday` | dates |
| `if a > b { "more" } else { "less" }` | a choice. There is no `? :` |
| `` `${fields.first} ${fields.last}` `` | text with values in it |
| `join(params.regions, ", ")` | a list as text |
| `like(fields.code, "A##*")` | whether a text fits a pattern: `*` any text, `?` one character, `#` a digit, `[a-f]` or `[!a-f]` one in the list or not |

- **Outside a table there is no current row.** Use a summary with the name of the dataset: `=first(fields.name, "Company")`.
- Division by zero is an error. Write `if x == 0 { () } else { a / x }`. `()` is an empty value, and calculating with an empty value gives an empty value.
- `format`: `N0`, `N2`, `C2` (currency), `P1` (0.256 as 25.6%), `d`, `D`, `t`, `g`, or a pattern such as `dd MMM yyyy` or `#,##0.000`. Prefer the property `format` to the function, so that
  Excel gets numbers.

## Script

The same property names are used, but as a program:

```rust
report.page = #{ width: mm(210), height: mm(297) };
report.add_parameter(#{ name: "year", type: "integer", label: "Year", "default": 2026 });
report.add_dataset(#{ name: "Orders", source: #{
    type: "manual",
    columns: [#{ name: "customer", type: "text" }, #{ name: "item", type: "text" }, #{ name: "amount", type: "decimal" }],
    rows: [["Anna", "Paper", 125.5], ["Ben", "Ink", 60], ["Anna", "Pens", 37.25]],
} });

fn layout(report, params, data) {
    report.page_footer.height = mm(10);
    report.page_footer.add(#{ type: "text", y: mm(3), width: mm(180), height: mm(6),
        text: expr("`Page ${globals.page} of ${globals.total_pages}`") });
    let y = 0;
    for customer in data.Orders.distinct("customer") {
        report.body.add(#{ type: "text", y: y, width: mm(180), height: mm(10), new_page: true,
            text: `${customer}, ${params.year}`, style: #{ size: 16, bold: true } });
        report.body.add(#{
            type: "tablix", name: `Orders of ${customer}`, y: y + mm(14), width: mm(120), height: mm(12), dataset: "Orders",
            filter: expr("fields.customer == " + quoted(customer)),
            columns: [mm(80), mm(40)],
            rows: [
                #{ height: mm(6), cells: [cell("Item", true), cell("Amount", true)] },
                #{ height: mm(6), cells: [cell(expr("fields.item"), false), cell(expr("fields.amount"), false)] },
            ],
            row_groups: [#{ repeat: true }, #{ group: #{ name: `Rows of ${customer}` } }],
        });
        y += mm(40);
    }
}

fn cell(text, bold) { #{ content: #{ type: "text", text: text, style: #{ bold: bold } } } }
```

- The top level declares parameters, datasets, `report.page` and `report.locale`. It runs when the report is saved, and has no `params` and no `data`.
- `layout` runs with every run and fills `report.page_header`, `report.body` and `report.page_footer`.
- **Lengths are written with `mm(…)`**, not in micrometres.
- **Expressions are written with `expr("…")`**, without `=`. Any other text is printed as it is, also if it starts with `=`. `category`, `series`, every `filter`, chart values and every `by`
  must be `expr`. Put a value from the script into an expression only with `quoted(value)`.
- `data.Orders` can be looped over, and has `.len()`, `.is_empty()`, `[0]`, `.distinct("column")` and `.matching("column", value)`. Fields are `row.amount` or `row["Unit Price"]`.
- `default` is a word of the language and needs quotes as a name: `"default": 5`.
- A function sees only what is passed to it, so pass `report` along if it adds something.
- Names of components can be left out. Names that you give, also those of groups, must all be different.
- Ids of pictures must be written out in the script.
