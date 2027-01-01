# User guide

How to make a report in Niral, from the first dataset to the PDF in somebody's inbox. Start with the
[ten-minute tutorial](#your-first-report), then look up what you need.

## The steps

| Step | Where | Result |
| --- | --- | --- |
| 1. Get the data | *Data* in the designer | a dataset with fields |
| 2. Ask questions | *Parameters* in the designer | values such as a year or a customer |
| 3. Lay out the page | *Design*, or *Script* for full control | text, tables, charts and images |
| 4. Try it | *Preview* | the real PDF |
| 5. Share it | *Publish* | everyone [invited to the folder](#who-can-use-a-report) can run it |
| 6. Send it | the clock next to the report | an email every day, week or month |

There are two ways to do step 3, and every report can start with the first and change to the second:

- **Drag and drop** is right for most reports. Any property can also be an [expression](#expressions).
- **A [design script](#design-scripts)** makes the whole report in code. Use it when the layout itself depends on the data,
  such as several tables for each customer.

If it is turned on, you can also [let AI do it](#build-reports-with-ai), and change the result yourself.

## What you need

- **A folder you can design in.** Reports live in folders. An administrator, or somebody who manages a folder,
  [invites you](#who-can-use-a-report).
- **A place to get data from:** a database connection, a file, or rows you type in.

What you can do depends on your account, and on what you may do in the folder:

| | Viewer | Designer | Designer with *write code* | Administrator |
| --- | --- | --- | --- | --- |
| Run published reports | yes | yes | yes | yes |
| Design by drag and drop, with expressions | | yes | yes | yes |
| Choose database tables from a list | | yes | yes | yes |
| Write SQL and scripts | | | yes | yes |
| Manage connections, people and groups | | | | yes |

If a button described here is missing, your account or folder does not allow it. Ask an administrator, or somebody who
manages the folder.

## Your first report

This makes a list of sales with a subtotal for each customer. It needs no database and no code.

**1. Upload the data.** Save this as `sales.csv`, open your folder and choose *Upload a file*.

```csv
date,customer,region,item,quantity,amount
2026-01-05,Anna,North,Paper,10,125.50
2026-01-09,Ben,South,Ink,2,60.00
2026-01-20,Anna,North,Pens,25,37.25
2026-02-02,Carla,North,Paper,4,50.20
2026-02-11,Ben,South,Paper,8,100.40
2026-02-23,Carla,North,Desk lamp,1,89.00
2026-03-03,Anna,North,Ink,3,90.00
2026-03-17,Ben,South,Pens,12,17.88
```

**2. Make the report.** Choose *New report*. Click its name in the dark bar and type `Sales by customer`.

**3. Add the data.** Under *Data* on the left, choose the plus sign (*Add a dataset*).

- Set *Where the data comes from* to *File*, then choose `sales.csv`.
- *Show the data* lists the first rows, so you can see that dates and numbers were understood.
- Choose *Add dataset*. Its fields appear on the left.

**4. Insert a table.** Click *Table*. Set *Group rows by* to `customer`, turn on *Add totals* and choose *Insert*. You get a heading row, a
row for each sale, a subtotal for each customer and a total.

**5. Add a title.** Drag the table down a little, then drag *Text* above it. On the right, type
`Sales by customer` as its text, make it bold and set its size to 16. Drag its right edge
until the title fits on one line.

**6. Look at it.** Choose *Preview*. This is the PDF that others will get.

**7. Save and publish.** *Save* keeps your work, visible only to those who can design in the folder. *Publish* makes this version
available to everyone who can see the folder. *Publish* is there when you [manage the folder](#who-can-use-a-report). If it is
missing, save the report and ask somebody who does.

## The designer

- **The dark bar** has the name of the report, whether it is saved, the views *Design*, *Script* and *Preview*, and *Save* and
  *Publish*.
- **On the left** are the components, the data and the parameters. Drag them onto the page, or click them.
- **In the middle** is the page, with a page header, a body and a page footer.
- **On the right** are the properties of whatever is selected. With nothing selected, they are those of the report: paper, margins,
  language, currency and time zone.
- **Below the page**, a list of problems appears when something has to be fixed before publishing. Click one to go there.

| Key | Does |
| --- | --- |
| Ctrl+S | saves |
| Ctrl+Z, Ctrl+Y | undoes, redoes |
| Ctrl+C, Ctrl+X, Ctrl+V | copies, cuts, pastes |
| Ctrl+D | duplicates |
| Ctrl+A | selects everything |
| Arrow keys | move by 1 mm, with Shift by 5 mm, with Alt by 0.1 mm. In a table they move to the next cell |
| Delete | deletes the component, or empties the cell |
| Esc | selects the table around a cell, then nothing |

## Data

A report can have several datasets. Each has a name, and rows with named fields.

| Source | Use it for |
| --- | --- |
| *Database tables* | tables and columns chosen from lists, without SQL |
| *Database query (SQL)* | anything else in a database. Needs *write code* |
| *Shared dataset* | data that somebody prepared once for many reports |
| *File* | an uploaded CSV, Excel or JSON file, up to 50 MB, 2,000 columns and 10 million cells |
| *Typed in by hand* | short lists. You can paste cells from a spreadsheet |

Always choose *Show the data* before you go on. If a column has the wrong type, such as a number that was read as text, change the
type above the column.

### Database tables

1. Choose the connection and the table to start from.
2. Add linked tables. Tables with a foreign key are offered first. For others, choose which columns belong together.
3. Choose the columns, filters and order.

A filter compares a column with a fixed value or with a parameter. The parameter is added to the report for you. *Leave this filter out
when no value is given* makes it optional.

**Take care with totals.** When one order has several lines, a table that links both repeats the order for each line. Adding up
the order's own amount then counts it several times. Niral warns about this. Add up the amounts of the lines instead.

### SQL

Write parameters as `:name`. They are passed separately and never pasted into the SQL, so they are safe.

```sql
SELECT o.ordered_at, c.name AS customer, o.amount
FROM orders o JOIN customers c ON c.id = o.customer_id
WHERE o.ordered_at >= :from AND o.ordered_at < :until
ORDER BY c.name, o.ordered_at
```

- Names that the report does not know yet are added to it as parameters. Choose their type below the query.
- Give calculated columns a name with `AS`. That is what the report calls the field.
- For a parameter with several values, write `id = ANY(:ids)` in PostgreSQL, `id IN (:ids)` in MySQL, MariaDB and SQL Server, and
  `id IN (SELECT value FROM json_each(:ids))` in SQLite.
- Let the database filter and join. Leave grouping and totals to the report, so that it can show both rows and sums.

### Change the rows with a script

Below each source, *Change the rows with a script* works on the rows before the report sees them. It receives `rows` and ends with the
rows to use. Needs *write code*.

```rust
rows.filter(|r| r.amount > params.minimum)
```

The script also knows who runs the report. See [Show people only their own data](#show-people-only-their-own-data).

### Shared datasets

*New shared dataset* in a folder makes one that many reports can use. Designers who may not write SQL can use it, and a
correction reaches all of those reports.

## Parameters

Parameters are the questions somebody answers before the report runs. Choose the plus sign next to *Parameters*.

| Setting | Meaning |
| --- | --- |
| *Name* | used in the report as `params.name`, and in SQL as `:name` |
| *Question* | what people see, such as *Which year?* |
| *Type* | text, number, date and so on |
| *Start with* | what is filled in already: a value, an expression such as `=today()`, or values from a dataset |
| *A value is needed* | the report does not run without it |
| *Several values can be given* | the parameter is a list |
| *Choices* | any value, a fixed list, or values from a dataset |
| *Hide it from people who run the report* | nobody is asked, and the value to start with counts |

- Write a fixed list with one choice per line. `N = North` stores `N` and shows *North*.
- *Leave out repeated rows* helps to make a dataset for the choices.
- **Choices can depend on another parameter,** such as the cities of a country. Use the country in the dataset of the cities, for example
  `WHERE country = :country`. The country has to be above the cities in the list of parameters, and the arrow there moves one up.
- **A hidden parameter can only be set by people who can change the report,** for example in a schedule or with their API key. Everybody
  else gets its value to start with.
- **A schedule follows the value to start with.** Give a monthly report `=start_of_month(today())`, and it is right every month.

## The page

- **Page header and footer** are printed on every page and always have the height you give them. Drag their edge to change it.
- **The body** grows with its content and continues on as many pages as it needs. A line shows where the first page ends.
- When a table or text grows, everything below it moves down. What stands beside it stays.

| Component | Notes |
| --- | --- |
| Text | fixed text or an expression. Grows downwards when it does not fit |
| Table, Matrix | rows from a dataset. See [Tables](#tables) |
| Chart | see [Charts](#charts) |
| Image | an uploaded PNG or JPEG. Choose *Upload an image*, or give its source as an expression |
| Barcode | Code 128, Code 39, EAN-13 or a QR code |
| Rectangle | a colored or framed area that other components can stand in |
| Line | horizontal, vertical or slanted |
| Subreport | another report. See [A report inside a report](#a-report-inside-a-report) |

**Mix several looks in one text,** such as one bold word, with *Mix several looks*. Each part has its own text or expression, color, size,
and bold or italic type. What a part does not set comes from the text style.

**Page numbers** go into the page header or footer, as an expression:

```text
="Page " + globals.page + " of " + globals.total_pages
```

**Hide a component** with *Visible*. It can be an expression, such as `=params.show_details`.

## Tables

A table has fixed rows, such as its heading, and rows that repeat for each record or group. Click a cell to see its row, its
column and the groups around it on the right.

| To | Do this |
| --- | --- |
| Show a field | drag it into a cell |
| Add a row or column | *Above*, *Below*, *Left* or *Right* |
| Group rows | *Group rows by…*. The new group goes around the existing ones |
| Sort | *Add sorting* in the group, or in *Every record* for single rows |
| Repeat the heading on every page | *Repeat on every page*, for the heading row |
| Leave out some groups | *Only where* in the group, such as `sum(fields.amount) > 1000` |
| Show only the largest ten | *Keep*: *The largest*, in the group or in *Every record*. *Compared by* says largest in what |
| Start each group on a new page | *Page break*: *Between groups* |
| Keep a group in one piece | *Keep together on a page* |
| Leave rows out | *Only rows where*, for the whole table |
| Say something when there are no rows | *If empty, show* |

**What a group leaves out still counts in the totals around it.** With only the ten largest customers, the last row is still the total of
all. To leave rows out everywhere, use *Only rows where* and *Keep rows* of the table. If the tenth and the eleventh are equal, both are
shown.

**Totals depend on where they stand.** `=sum(fields.amount)` adds up the rows of the group around the cell. In a customer's row
it is the total of that customer, and in the last row of the table the total of everything. To reach further, name the group or dataset:

```text
=sum(fields.amount) / sum(fields.amount, "sales")
```

That is the share of a customer in all sales. Use the format *Percent*.

**A matrix** has columns that come from the data, such as one for each month. *Matrix* asks for the rows, the columns and the value.

**A chart or image can stand in a cell.** For several components in one cell, set *Content* to *Free layout*.

### A table inside a table

Each order with its own list of items: drop a table into an empty cell of the table of orders, or into a cell with *Free layout*. What it
shows depends on its dataset:

- **Another dataset,** such as the items of all orders: *Rows that belong together* says which fields have to be equal, for example
  `order_id` here and `id` in the orders. Niral suggests them. For other conditions, write them into *Only rows where*. There, `outer` is
  the row around the table: `fields.order_id == outer.id && fields.amount > 0`.
- **The same dataset:** the table shows the rows of the group around it. So put it into a row of a group, not into one that repeats for
  every record.

Its heading is printed again when it goes on over the next page. Page breaks between groups work only in tables that stand directly on the
page. In Excel and CSV files, the inner tables come after the outer one, all of them together in one list that starts with the order.

If a page for each customer should have several tables below each other, a
[design script](#a-page-with-several-tables-for-each-customer) can do it too.

## A report inside a report

*Subreport* shows a published report inside this one, such as the same address block in every letter, or the details of each customer.

1. Publish the report that goes inside.
2. Put a *Subreport* on the page, into an empty cell of a table, or into a cell with *Free layout*. Choose its *Folder* and the *Report*.
3. Fill in *Values for its parameters*. In the row of a table, `=fields.id` gives each row its own. What you leave empty gets the default of the
   other report.

- **It grows like a table,** goes on over pages, and moves down what is below it. Its page header, footer and margins are not used.
- **It has data, functions, language and currency of its own.** Give it everything else through its parameters.
- **The published version is shown.** When somebody publishes a new one, every report around it changes too.
- **An expression without a value is passed on as empty.** It does not turn into the default, which could show more than you meant. If the other
  report needs a value, this one stops with a message.
- **For many rows, a [table inside a table](#a-table-inside-a-table) is faster.** A subreport reads its data again for each different value.
- In Excel and CSV files, its tables come after those around them.
- Reports can be inside each other up to five deep.

**Everybody who can run the outer report sees the inner one in it,** also without access to its folder. It still runs as the person who runs the
report, so what shows [people only their own data](#show-people-only-their-own-data) works as before. To put a report into another one you have to be
able to run it. To set its hidden parameters, you have to be able to design in its folder.

## Charts

*Chart* asks for the kind, the category and the value. Dates can be combined by day, month, quarter or year.

- **Columns** compare a few categories, **bars** suit long names, **lines** show a course over time, and a **pie** shows shares of a whole.
- *One color for each* splits the values into series, such as one line per region.
- *Keep*: *The largest* draws only the ten largest categories, for example. Without it, a pie combines the rest into *Other*.
- Inside a table, a chart covers the rows of its group. This gives each customer a small chart.
- Up to seven series or six slices get a color of their own. The smallest of the rest are combined into *Other*.

## Expressions

An expression starts with `=` and is worked out while the page is filled. The **Σ** button next to a property opens an
editor with the fields, parameters and functions, and tells you about mistakes.

```text
=fields.quantity * fields.price
=if fields.due < today() { "Overdue" } else { "" }
="Report for " + params.customer
=`${fields.first_name} ${fields.last_name}`
```

| Write | To get |
| --- | --- |
| `fields.amount`, `fields["Unit Price"]` | a field of the current row |
| `outer.id` | in a [table inside a table](#a-table-inside-a-table): a field of the row around it, if that is of another dataset |
| `params.year` | a parameter |
| `globals.page`, `globals.total_pages` | page numbers, only in page headers and footers |
| `globals.run_at`, `globals.report_name` | facts about this run |
| `globals.user` | the name of the person running the report, to print it |
| `globals.username`, `globals.groups` | the username and the groups of that person, for [conditions](#show-people-only-their-own-data) |
| `sum`, `avg`, `min`, `max`, `count()`, `count_distinct`, `first`, `last` | a summary of the group |
| `running_sum(fields.amount)`, `row_number()` | a value that builds up row by row |
| `lookup(fields.id, "Customers", "id", "name")` | a value from another dataset |
| `format(x, "N2")`, `round(x, 2)` | text in the report's language, a rounded number |
| `today()`, `add_days(d, 30)`, `add_months(d, 1)`, `start_of_month(d)`, `days_between(a, b)` | dates |
| `d.year`, `d.quarter`, `d.month`, `d.day`, `d.weekday` | parts of a date |
| `join(params.regions, ", ")` | a list as text |
| `like(fields.code, "A##*")` | whether a text fits a pattern: `*` stands for any text, `?` for one character, `#` for a digit, `[a-f]` for one in the list and `[!a-f]` for one that is not |

- **Outside a table there is no current row.** Use a summary, and name the dataset: `=first(fields.name, "Company")`.
- **An empty value stays empty.** Anything calculated with it is empty too, and summaries skip it.
- **Colors can be expressions.** `=if fields.amount < 0 { "#b3261e" } else { "#000000" }` prints negative amounts in red.
- When an expression fails, that place prints `#Error`, and the run shows a warning that names the component.

### Formats

A format changes how a value looks, not the value. Prefer it to `format(…)`, so that Excel gets real numbers and dates.

| Format | Example |
| --- | --- |
| `N0`, `N2` | 1,235 and 1,234.50 |
| `C2` | the same with the report's currency |
| `P1` | 0.256 as 25.6% |
| `d`, `D`, `t`, `g` | short date, long date, time, date and time |
| `dd MMM yyyy`, `#,##0.000` | your own pattern |

Separators, month names and the order of dates follow *Language* in the report's properties.

### Functions of your own

*Write a script* in the report's properties holds functions that every expression in this report can call. They see only what you
pass to them. Needs *write code*.

```rust
fn with_tax(amount, rate) { amount * (1 + rate / 100) }
```

Then write `=with_tax(fields.amount, params.rate)`.

## Design scripts

*Script*, next to *Design*, shows the script that makes the same report as your design. This is also the best way to learn:
design something, open *Script*, and see how it is written.

To write it yourself, choose *Edit as script*. This needs *write code*.

- **From then on the script makes the report**, and drag and drop is turned off for it.
- *Turn back into drag and drop*, in the *Design* view, goes on with what the script made with the values of your last preview. Its loops and
  conditions are lost, and text it took from the rows no longer changes with them. You can undo it until you leave the designer.

The list on the right inserts ready-made pieces: components, loops, fields, datasets on your connections, and images.

### The two parts of a script

```rust
// 1. Declared when the report is saved. There are no values and no rows here.
report.add_parameter(#{ name: "greeting", type: "text", label: "Greeting", "default": "Hello" });
report.add_dataset(#{ name: "People", source: #{
    type: "manual",
    columns: [#{ name: "name", type: "text" }],
    rows: [["Anna"], ["Ben"]],
} });

// 2. Runs every time the report runs.
fn layout(report, params, data) {
    let y = 0;
    for person in data.People {
        report.body.add(#{ type: "text", x: 0, y: y, width: mm(80), height: mm(8),
            text: `${params.greeting}, ${person.name}!` });
        y += mm(10);
    }
}
```

**The top** declares parameters, datasets, `report.page` and `report.locale`. It cannot use `params` or `data`.

**`layout`** fills `report.page_header`, `report.body` and `report.page_footer` with `.add(…)`.

### The language

Scripts are written in [Rhai](https://rhai.rs/book/), which looks like JavaScript and Rust.

```rust
let total = 0;                          // a variable
total += 5;
let name = `Total: ${total}`;           // text with values in it
let list = [1, 2, 3];                   // a list
let item = #{ type: "text", y: 0 };     // a map: this is how components are written
if total > 3 { total = 3; } else { total = 0; }
for number in list { total += number; }
fn double(x) { x * 2 }                  // a function gives back its last value
```

- Numbers are exact, so `1 / 4` is `0.25` and money adds up.
- `()` is an empty value.
- `default` is a word of the language, so it needs quotes as a name: `"default": 5`.
- A function sees only what is passed to it. Pass `report` along when it should add something.

### Values and expressions

| Write | To get |
| --- | --- |
| `mm(12.5)` | a length. All positions, sizes, paddings and thicknesses need it |
| `params.year` | the value of a parameter |
| `data.Sales`, `data["My rows"]` | the rows of a dataset |
| `for row in data.Sales { … }` | each row. Fields are `row.amount` or `row["Unit Price"]` |
| `data.Sales[0]`, `.len()`, `.is_empty()` | the first row, the number of rows, whether there are none |
| `data.Sales.distinct("customer")` | each customer once |
| `data.Sales.matching("customer", "Anna")` | only the rows of Anna |
| `expr("sum(fields.amount)")` | an [expression](#expressions), written without the `=` |
| `quoted(value)` | a value inside an expression |

There are two ways to print a value from the data, and it helps to know which one you are using:

- **In the script**, `row.amount` is the value itself, known while `layout` runs. Use it for loops, conditions and texts.
- **In `expr(…)`**, `fields.amount` is worked out later, for each row that a table prints. Use it inside tables and charts.

**Text that starts with `=` is only text here.** Only `expr(…)` makes an expression, so names from a database can never run as code.

To use a value from the script in an expression, always wrap it in `quoted`:

```rust
filter: expr("fields.customer == " + quoted(customer))
```

### Properties of components

Every component has `type`, `width` and `height`. These are optional: `x`, `y`, `name`, `visible`, and `new_page` for components
directly in the body.

| `type` | Properties |
| --- | --- |
| `"text"` | `text`, `format`, `style`. For several looks, `parts` in place of `text` and `format`: `[#{ text: "Total: " }, #{ text: expr("sum(fields.amount)"), bold: true }]`. Each part can have `format`, `font`, `size`, `bold`, `italic` and `color` |
| `"line"` | `thickness`, `color` |
| `"rectangle"` | `background`, `border`, `items` (a list of components, placed from its corner) |
| `"image"` | `source`, `fit`: `"contain"` or `"stretch"` |
| `"barcode"` | `value`, `symbology`: `"code128"`, `"code39"`, `"ean13"` or `"qr"` |
| `"subreport"` | `report`: the id of a published report, `parameters`: `#{ "customer": expr("fields.id") }` |
| `"chart"` | `dataset`, `form`: `"column"`, `"bar"`, `"line"` or `"pie"`, `category`, `values`, `series`, `filter`, `sort`, `category_filter`, `top`, `title`, `format`, `category_format`, `legend`: `"bottom"`, `"right"` or `"none"`, `stacked`, `show_values`, `colors`, `text_size`, `no_rows_text` |
| `"tablix"` | a table or matrix: `dataset`, `columns`, `rows`, `row_groups`, `filter`, `top`, `no_rows_text`, and for a matrix `column_groups`, `row_header_widths`, `column_header_heights`, `corner` |

A `style` can have these:

| Property | Values |
| --- | --- |
| `font` | `"sans"`, `"serif"`, `"mono"` or the name of an installed font |
| `size` | in points. 9 if left out |
| `bold`, `italic` | `true` or `false` |
| `color`, `background` | such as `"#3142c4"` |
| `align` | `"auto"`, `"left"`, `"center"`, `"right"` or `"justify"` |
| `valign` | `"top"`, `"middle"` or `"bottom"` |
| `padding` | a length |
| `border` | `#{ bottom: #{ width: mm(0.3), color: "#000000" } }`, and the same for `top`, `left` and `right` |

`category`, `series`, `filter`, `category_filter`, `values`, and the `by` of groups, sorting and `top` always have to be `expr(…)`. A name that does not exist, such as `colour`, is
reported with its line.

### How a table is written

- `columns` lists the widths.
- `rows` lists every kind of row once, with its `height` and one cell for each column. A cell is `#{ content: #{ type: "text", … } }`.
- `row_groups` says how those rows repeat, in the same order. `#{}` is a row that appears once. With `group`, the rows in it repeat.
  A group without `by` repeats for every record. `children` lists what is inside a group.
- For a table in a cell, give the cell a `rectangle` with the table in its `items`. Its filter can compare with the row around it:
  `filter: expr("fields.order_id == outer.id")`.
- A group can have a `filter`, and a `top` such as `#{ by: expr("sum(fields.amount)"), count: 10 }`. With `percent: true`, `count` is a
  share of all, and `smallest: true` keeps the smallest. Tables and charts have a `top` too.

This is the table of [your first report](#your-first-report) as a script, with a chart, page numbers and a heading that repeats:

```rust
report.add_dataset(#{ name: "Sales", source: #{
    type: "manual",
    columns: [#{ name: "customer", type: "text" }, #{ name: "item", type: "text" }, #{ name: "amount", type: "decimal" }],
    rows: [["Anna", "Paper", 125.5], ["Ben", "Ink", 60], ["Anna", "Pens", 37.25], ["Ben", "Paper", 100.4]],
} });

fn layout(report, params, data) {
    report.page_footer.height = mm(10);
    report.page_footer.add(#{ type: "text", y: mm(3), width: mm(180), height: mm(6),
        text: expr("`Page ${globals.page} of ${globals.total_pages}`"), style: #{ align: "right" } });

    report.body.add(#{ type: "text", width: mm(180), height: mm(10), text: report.name, style: #{ size: 16, bold: true } });

    let heading = #{ bold: true, background: "#e8eaf5" };
    report.body.add(#{
        type: "tablix", y: mm(14), width: mm(120), height: mm(30), dataset: "Sales",
        columns: [mm(80), mm(40)],
        rows: [
            row(cell("Item", heading), cell("Amount", heading + #{ align: "right" })),
            row(cell(expr("fields.customer"), #{ bold: true }), #{}),
            row(cell(expr("fields.item"), #{}), money(expr("fields.amount"), #{})),
            row(cell("Subtotal", #{ italic: true }), money(expr("sum(fields.amount)"), #{ italic: true })),
            row(cell("Total", heading), money(expr("sum(fields.amount)"), heading)),
        ],
        row_groups: [
            #{ repeat: true },
            #{ group: #{ name: "Customer", by: [expr("fields.customer")], sort: [#{ by: expr("fields.customer") }] },
               keep_together: true,
               children: [#{}, #{ group: #{ name: "Sale" } }, #{}] },
            #{},
        ],
    });

    report.body.add(#{
        type: "chart", y: mm(50), width: mm(120), height: mm(60), dataset: "Sales",
        form: "column", category: expr("fields.customer"), title: "Sales by customer",
        values: [#{ value: expr("sum(fields.amount)"), label: "Amount" }], format: "N0",
    });
}

fn row(a, b) { #{ height: mm(6), cells: [a, b] } }
fn cell(text, style) { #{ content: #{ type: "text", text: text, style: style } } }
fn money(text, style) { #{ content: #{ type: "text", text: text, format: "N2", style: style } } }
```

Small functions such as `row` and `cell` keep a script short, and change the look in one place.

### A page with several tables for each customer

The script adds one set of components for each customer, and each table shows only that customer's rows.

```rust
report.add_parameter(#{ name: "year", type: "integer", label: "Year", "default": 2026 });
report.add_dataset(#{ name: "Orders", source: #{
    type: "manual",
    columns: [#{ name: "customer", type: "text" }, #{ name: "item", type: "text" }, #{ name: "amount", type: "decimal" }],
    rows: [["Anna", "Paper", 125.5], ["Ben", "Ink", 60], ["Anna", "Pens", 37.25]],
} });
report.add_dataset(#{ name: "Payments", source: #{
    type: "manual",
    columns: [#{ name: "customer", type: "text" }, #{ name: "paid_on", type: "date" }, #{ name: "amount", type: "decimal" }],
    rows: [["Anna", "2026-01-31", 100], ["Anna", "2026-02-15", 62.75]],
} });

fn layout(report, params, data) {
    let y = 0;
    for customer in data.Orders.distinct("customer") {
        report.body.add(#{ type: "text", y: y, width: mm(180), height: mm(10), new_page: true,
            text: `${customer}, ${params.year}`, style: #{ size: 16, bold: true } });

        report.body.add(list("Orders", customer, "fields.item", y + mm(14)));

        if data.Payments.matching("customer", customer).is_empty() {
            report.body.add(#{ type: "text", y: y + mm(30), width: mm(120), height: mm(6),
                text: "Nothing has been paid yet.", style: #{ color: "#b3261e" } });
        } else {
            report.body.add(list("Payments", customer, "fields.paid_on", y + mm(30)));
        }
        y += mm(50);
    }
}

fn list(dataset, customer, first, y) {
    #{
        type: "tablix", name: `${dataset} of ${customer}`, y: y, width: mm(120), height: mm(12),
        dataset: dataset, filter: expr("fields.customer == " + quoted(customer)),
        columns: [mm(80), mm(40)],
        rows: [
            #{ height: mm(6), cells: [text(dataset, true), text("Amount", true)] },
            #{ height: mm(6), cells: [text(expr(first), false), text(expr("fields.amount"), false)] },
        ],
        row_groups: [#{ repeat: true }, #{ group: #{ name: `${dataset} rows of ${customer}` } }],
    }
}

fn text(value, bold) { #{ content: #{ type: "text", text: value, style: #{ bold: bold } } } }
```

- **`new_page: true`** puts a component, and everything at or below its top, on a new page. The first one does not leave an empty page.
- **Positions count on from page to page.** Give each customer a place of its own, here 50 mm. Tables that grow move what is below them.
- **Names have to be different** when you set them yourself, for components as well as for groups.

### A different layout for each choice

```rust
report.add_parameter(#{ name: "show", type: "text", label: "Show as", "default": "Table",
    options: #{ from: "list", items: [#{ value: "Table", label: "Table" }, #{ value: "Chart", label: "Chart" }] } });
report.add_dataset(#{ name: "Sales", source: #{
    type: "manual",
    columns: [#{ name: "month", type: "date" }, #{ name: "region", type: "text" }, #{ name: "amount", type: "decimal" }],
    rows: [["2026-01-01", "North", 162.75], ["2026-01-01", "South", 60], ["2026-02-01", "North", 139.2], ["2026-02-01", "South", 100.4]],
} });

fn layout(report, params, data) {
    if params.show == "Chart" {
        report.body.add(#{ type: "chart", width: mm(180), height: mm(90), dataset: "Sales", form: "line",
            category: expr("fields.month"), category_format: "MMM yyyy", series: expr("fields.region"),
            values: [#{ value: expr("sum(fields.amount)") }] });
        return;
    }
    // A matrix: a row for each region and a column for each month.
    report.body.add(#{ type: "tablix", width: mm(120), height: mm(12), dataset: "Sales",
        columns: [mm(30)], row_header_widths: [mm(40)], column_header_heights: [mm(6)],
        rows: [#{ height: mm(6), cells: [text(expr("sum(fields.amount)"), "N2")] }],
        row_groups: [#{ group: #{ name: "Region", by: [expr("fields.region")] }, header: text(expr("fields.region"), ()) }],
        column_groups: [#{ group: #{ name: "Month", by: [expr("fields.month")] }, header: text(expr("fields.month"), "MMM yyyy") }],
        corner: text("Region", ()) });
}

fn text(value, format) { #{ content: #{ type: "text", text: value, format: format } } }
```

### Data in a script

The list on the right inserts these with the right id:

```rust
report.add_dataset(#{ name: "Orders", source: #{
    type: "query",
    connection: "the id of the connection",
    sql: `SELECT customer, amount FROM orders WHERE year = :year`,
} });
report.add_parameter(#{ name: "from", type: "date", required: true, "default": expr("start_of_month(today())") });
```

- Types are `text`, `integer`, `decimal`, `boolean`, `date` and `date_time`.
- `today()` at the top is the day on which you save. In `expr(…)` it is the day of the run.
- An image has to be named by its id in the script. An id that is put together from parts is not found.

## Build reports with AI

There are two ways, and an administrator can turn on each of them. Both work on reports in the same way as you do, and can
do nothing that you cannot do yourself. **Check what they make**, above all the totals and which rows are counted.

### The assistant in the designer

Choose *Assistant* in the dark bar, and say what you want: *Build a sales report by month and region, with a chart and
totals.* It looks for the tables, changes the report in front of you, and tries it out.

- On smaller screens it takes the place of the properties. Close it to see them again.
- **While it works**, the report is locked. *Stop* ends it, and keeps what is done until then.
- **Nothing is saved** until you choose *Save*. *Undo* takes back everything one message changed.
- ***Revert to last saved version*** drops all changes since you last saved, yours too. *Undo* brings them back.
- **Go on in small steps**, such as *Make the first column wider*. It sees what you changed yourself in between.
- **For complicated reports** it can write a [design script](#design-scripts), which locks drag and drop for that report. It
  needs the right to *write code*, as you do.
- The conversation is not stored. It is forgotten when you leave the designer.

The note under the box says which provider gets your messages and the report, and whether it also gets rows of data.
Rows that you typed into the report are a part of it, and always go along.

### Your own AI tools

Claude Code, Codex, Antigravity and other tools that speak MCP (Model Context Protocol) can work on reports from outside
the app. *AI tools* in the menu shows the commands to connect them.

- **Sign in with the browser.** The tool opens Niral, and you agree there. Only agree if you have just started it
  yourself.
- **Or make an API key** with *New API key*, for computers without a browser. It is shown once. Keep it like a password:
  whoever has it can work on reports as you.

Then ask in the tool, for example: *Make a report in Niral with the open orders of each customer.* It can find tables, and
create, change, preview, publish and delete reports. Each change is saved as a new version. **Deleting cannot be undone**, so
read what the tool asks before you allow it.

If you sign in with Google, Microsoft or Zoho and have no password, tools and keys work for 12 hours after each time you sign in
to Niral. After that, sign in again in the browser, and they go on.

*AI tools* also lists what is connected, and ends its access. Changing your password ends all of it.

These keys are only for AI tools. A program that just runs reports needs
[another kind of key](#run-reports-from-other-programs).

## Preview, save and publish

- **Preview** runs the report as it is on the screen, saved or not. When it asks for values, the layout is shown first, with names such
  as `[customer]` in place of data.
- **Warnings** above the pages name what printed `#Error`, did not fit or had characters without a font. Look at them before you publish.
- **Save** keeps a new version. Those who can only run reports do not see it.
- **Publish** saves, checks, and makes this version the one that everybody runs. It is refused as long as there are problems.
- After more changes, the report is marked *Published, with newer changes*. Others keep the published version until you publish again.

If somebody else saved the same report in the meantime, your save is refused, so nothing is overwritten.

## Run and export

Open a published report from its folder, fill in the values and choose *Run report*.

- *PDF* saves exactly what you see.
- *Excel* saves the tables, one sheet for each, with real numbers and dates.
- *CSV* saves the tables as plain values for other programs.
- *My runs* keeps finished reports for a while, so you can download them again.
- Other programs can do the same with an [API key](#run-reports-from-other-programs).

Excel and CSV hold only tables. A report that has none cannot be exported to them.

## Who can use a report

Reports are shared by folder. Whoever is invited to a folder can run every published report in it, and in the folders
inside. They do not need access to the database behind it.

Choose *Who can use this folder* at the top of a folder, and give each person or group one of these:

| Access | What it allows |
| --- | --- |
| *Can run reports* | run the published reports |
| *Can design reports* | also make, change, preview and schedule reports, shared datasets and files |
| *Can publish and invite* | also publish and delete reports, and invite others to the folder |

- **The button is there when you have *Can publish and invite*,** which this guide calls managing the folder.
  Administrators can do everything in every folder.
- **The strongest access counts,** whether it is a person's own, that of a group, or comes from a folder above. To take
  access away, look in all three places.
- **Viewers can only run reports,** also when their group can do more. An administrator can make them designers.

**Groups** save you from inviting the same people to every folder. An administrator makes them under *Groups*. Whoever is
added to a group gets its folders at once, and whoever is taken out loses them. A database connection can be opened to a
group too, for the designers in it.

## Show people only their own data

Everyone who runs a report with the same values gets the same data. Niral does not filter it by itself, because your
databases do not know the people in Niral. When a report should show different things to different people, add a condition
to it. These two say who runs the report, and nobody can change them for themselves:

| Write | To get |
| --- | --- |
| `globals.username` | the name somebody signs in with, such as `asha`. Everyone has a different one |
| `globals.groups` | the names of their groups, as a list |

### Only some of the rows

Open the dataset, choose *Change the rows with a script*, and keep the rows that belong to the person. This needs *write
code*. Here the column `sales_rep` holds usernames:

```rust
rows.filter(|r| r.sales_rep == globals.username)
```

With groups named like the regions in your data, everyone sees the regions of their groups:

```rust
rows.filter(|r| r.region in globals.groups)
```

And here the group *Finance* sees everything, and everyone else only their own rows:

```rust
if "Finance" in globals.groups { rows } else { rows.filter(|r| r.sales_rep == globals.username) }
```

The script applies to the whole report: its tables, charts, totals and the Excel file.

### Only some of the page

Give a component this condition as its *Visible*, for example to show margins only to one group:

```text
="Finance" in globals.groups
```

### In a design script

`globals` is not known in `fn layout` itself. Give the dataset a `transform`, and write conditions for components with `expr(…)`:

```rust
report.add_dataset(#{ name: "Orders",
    source: #{ type: "shared", id: "…" },
    transform: "rows.filter(|r| r.sales_rep == globals.username)" });
```

```rust
visible: expr("\"Finance\" in globals.groups")
```

### What to know

- **Use the script of the dataset to protect data.** *Only rows where* in a table leaves the rows out of that table, but
  totals elsewhere still count them. A component whose *Visible* condition fails with an error is shown.
- **A parameter protects data only when it is hidden.** One that starts with `=globals.username` and is used in the SQL, such as
  `WHERE sales_rep = :me`, gives each person their own rows, and the database does not even send the others. Without *Hide it from people who
  run the report*, people can change it.
- **People who can design in the folder can see all the data,** because they can use the dataset or the file in a report of
  their own. Removing or changing the script of a dataset needs *write code*.
- **Capital letters count,** in usernames as well as in the names of groups. When an administrator renames a group,
  change the conditions that name it.
- **Finished reports stay under *My runs* for a while,** also for somebody who has lost access to the folder since.
- **All rows are read first,** and count towards the [limit](#limits). With very many rows, also filter in the database.
- **A report sent by email shows what its sender may see,** and not what the people who receive it may see. To send
  people only their own data, use [a parameter and a list](#send-everyone-their-own-copy).
- **Try it.** *Preview* shows what you would see yourself. Ask somebody from each group to run the published report.

## Send it by email

Choose the clock next to a published report in its folder. It is there when an administrator has set up a mail server.

1. *When*: every day, on some weekdays or once a month, with a time and a time zone.
2. *Who gets it*: up to 20 addresses for the same file, or [a copy of their own](#send-everyone-their-own-copy) for each
   person on a list.
3. *Values*: leave a value alone, and each run works it out again. Change it, and it is always that value.
4. *Email*: the subject, message and format.

*Schedules* shows when each was last sent, and why it failed if it did. A schedule runs with your rights, so it stops when you lose access to
the report or its data. Conditions on [who runs it](#show-people-only-their-own-data) see you, and not the people who receive it.

### Send everyone their own copy

One schedule can send each customer their own statement, or each manager the numbers of their own region. The report needs:

- **a [parameter](#parameters) that chooses what a person sees**, such as `customer_id`, and
- **a dataset with the people**: a row for each copy, with a column for the email address and one for that value.

In the schedule, choose *A copy of their own for each person on a list*, then the dataset and its columns. *Show who gets what*
lists every address with its values, and *Send a test* sends one of these copies to you instead. **Do both before you
save**, because a mistake here shows people the data of others.

- **The list is read again each time.** Who is added to the data gets the next one.
- **One doubtful row stops all of it.** When an address is missing, wrong or not allowed, or a value is empty, nobody gets
  anything, and *Schedules* names the row. An empty value could otherwise mean all customers.
- **A person can have several rows**, and gets an email for each. The same address with the same values gets only one.
- **Up to 500 copies** can go out at a time. Your mail provider may allow fewer in a day.
- **The value has to do something.** Niral cannot see whether the report uses it, so look at the test.

*Who got it* under *Schedules* shows how it went for each person the last time. While it is going out, *Stop sending* there stops
what is left.

| State | Meaning |
| --- | --- |
| *Sent* | the mail server took it. It can still be returned later, or be in the spam folder |
| *Not sent* | the reason is below the address. *Send the … that failed again* leaves out everybody who has theirs |
| *Not certain* | Niral stopped at that very moment. It is not sent again by itself, so ask the person, or choose *Send again* |

*Send now* starts from the beginning, for everybody. A copy that failed is tried again with the values it had. If those were
wrong, correct the data and use *Send now*, or wait for the next time.

## Run reports from other programs

A program of your own can run published reports and collect the files, for example every night or from a button in another
system. It needs an API key, which everybody can make under *API keys* in the menu.

- **The key acts as you.** It runs every published report that you can run, or only those in the folders you choose, with the
  folders inside them. A report that shows [people only their own data](#show-people-only-their-own-data) shows yours.
- **It can do nothing else,** apart from [showing a report on your website](#show-a-report-on-your-website). It cannot change
  anything, and sees only the reports it ran itself.
- **It is shown once.** Keep it like a password, and out of the code of the program. If it gets into the wrong hands,
  delete it under *API keys*. It stops working at once.
- **It ends** on its date, when you change your password, and when your account is turned off.
- **For a server, ask for an account of its own**: a viewer with a password, invited to the folders it needs. Then nothing
  stops when a person leaves. Without a password, keys work only for 12 hours after each time you sign in to Niral.

### One request for one file

```sh
curl --fail-with-body "https://reports.example.com/api/v1/reports/REPORT_ID/file" \
  -H "Authorization: Bearer YOUR_KEY" \
  --json '{"format": "pdf", "params": {"region": "North", "year": 2026}}' -o report.pdf
```

`REPORT_ID` is the last part of the address when you open the report in Niral. The answer is the file. If something is
wrong, it is the reason instead, and `curl` ends with an error.

- `format` is `pdf`, `xlsx` or `csv`. Without it, you get a PDF.
- `params` are the values, by the names of the [parameters](#parameters) and not by their labels. Dates are written as
  `"2026-01-31"`, and several values as a list. What you leave out gets its default.
- The header `Niral-Run` of the answer is the id of the run. Its warnings are at `/api/v1/runs/RUN_ID`.
- **If the program hangs up**, the report is stopped.

### Long reports

Programs and proxies often give up after a minute. Then start the report, and come back for the file:

1. `POST /api/v1/reports/REPORT_ID/runs`, with the same content as above. The answer has the `id` of the run.
2. `GET /api/v1/runs/RUN_ID` every few seconds, until `status` is no longer `queued` or `running`.
3. `GET /api/v1/runs/RUN_ID/file` when it is `done`. The file is kept for a day, unless your administrator changed that.

### All requests

Each needs the header `Authorization: Bearer YOUR_KEY`. The addresses begin with `/api/v1`.

| Request | What it does |
| --- | --- |
| `GET /reports/REPORT_ID/parameters` | lists the parameters with their types, defaults and choices |
| `POST /reports/REPORT_ID/parameters` | the same, with the choices that go with the `params` you send |
| `POST /reports/REPORT_ID/file` | runs the report and answers with the file |
| `POST /reports/REPORT_ID/runs` | starts the report |
| `GET /runs/RUN_ID` | shows how far it is, its warnings, or what went wrong |
| `GET /runs/RUN_ID/file` | gets the file |
| `POST /runs/RUN_ID/cancel` | stops it |
| `POST /reports/REPORT_ID/links` | makes a link to [show the report on a website](#show-a-report-on-your-website) |

When a request fails, the answer is JSON such as
`{"error": "the report has problems", "problems": [{"component": "region", "message": "a value is needed", …}]}`:

| Status | Meaning |
| --- | --- |
| 401 | there is no key, or it is wrong, deleted or past its date |
| 403 | your account has no password, and you have not signed in to Niral for 12 hours |
| 404 | there is no such report or run, it is not published, or the key may not use it |
| 409 | the report is not ready yet, or was stopped |
| 422 | a value or the request is wrong, or the report failed. Trying again does not help until that is changed |
| 429 | five of your reports are already running or waiting. Try again later |

## Show a report on your website

A website of yours, such as a portal for customers, can show a published report inside its own pages. The visitors need no
account in Niral. Each time somebody opens the page, your server asks Niral for a link and puts it into the page.

**1. Your server makes a link,** with an [API key](#run-reports-from-other-programs):

```sh
curl --fail-with-body "https://reports.example.com/api/v1/reports/REPORT_ID/links" \
  -H "Authorization: Bearer YOUR_KEY" \
  --json '{"site": "https://portal.example.com", "params": {"customer": 42}, "ask": ["year"]}'
```

The answer is such as `{"url": "https://reports.example.com/embed/…", "expires_at": "…", "defaults": []}`.

**2. Your page shows it:**

```html
<iframe src="THE_URL" title="Your orders" style="width: 100%; height: 80vh; border: 0"></iframe>
```

| In the request | Meaning |
| --- | --- |
| `site` | needed. The address of your website without a path. Browsers show the report on no other website |
| `params` | values that you decide on. Visitors can neither change nor see them, unless the report prints them |
| `ask` | the names of parameters that visitors fill in themselves |
| `minutes` | how long the link works, up to 1440. Usually 60 |
| `theme` | `light` or `dark`. Without it, the report follows the device of the visitor |

All other parameters keep their defaults. The answer lists them as `defaults`, so look there once for one that you forgot.

### So that visitors see only their own data

- **Find out who the visitor is on your server,** and never in the browser. Take the customer from their session there, and not from
  the address of the page or a form.
- **Give what decides about the data in `params`,** and never in `ask`. Niral refuses an empty value, because a report could show
  everything then.
- **The report has to use that parameter** in every dataset, for example with `WHERE customer_id = :customer`. Make the parameter *required* and
  give it no default. Then a page that forgets it shows nothing.
- **Reports see the owner of the key, and not the visitor,** in `globals.username` and `globals.groups`. Reports that show [people only
  their own data](#show-people-only-their-own-data) in that way show what the owner may see.
- **Visitors see all choices of a parameter in `ask`.** Let its dataset use the parameter that you fix, such as
  `WHERE customer_id = :customer`, and they see only their own. It has to be above the one you ask for.
- **Hide the parameter that you fix,** if nobody else should choose it. The owner of the key then has to be able to change the report.
- **Keep the key on your server.** With it, anybody could make links with other values. Use an account that sees only the folder with
  these reports.
- **Whoever has the link can open the report until the link ends,** as with a file that you send. Make a new one for each visit, and do not
  store it.

### When it does not show

| What you see | What to do |
| --- | --- |
| An empty frame, or *refused to connect* | `site` is not exactly the address of the page, with `https://` and the port if it has one. Or the key was deleted. The console of the browser says more |
| *This report has been open for too long* | the link has ended. Load the page again, or give it more `minutes` |
| *The report could not be made*, with a number | your program sees the reason at `/api/v1/runs/NUMBER`, for a day |
| *Not found* | the report is no longer published, or the owner of the key lost access |
| *Run too often* | one link runs a report up to 100 times. Load the page again |

- A visitor can have three runs at once, and all visitors together a hundred. They wait in the same line as everybody else, so
  many visitors make Niral slower for all.
- What visitors run does not appear under *My runs*.
- A frame with the attribute `sandbox` needs `allow-scripts allow-same-origin allow-downloads`.

## Bring reports from SSRS

*Import from SSRS* opens an `.rdl` file as a new report. If it uses shared datasets, choose their `.rsd` files at the same time, with Ctrl or
Shift. They become datasets of the report. Import and publish the reports that it shows inside itself first. Niral finds them by their name. Work through its *To do* and *To check* lists below the page, then compare the
result with the original. You can go on by drag and drop or as a script.

## Before you publish

- Run it with typical values, with a value that finds nothing, and with one that finds a lot.
- Compare a total with a number you know from elsewhere.
- Look at the last page, and at a page break in the middle of a table.
- Try very long names and empty fields.
- Check *Language*, *Currency* and *Time zone* in the report's properties. The time zone decides on which day a sale belongs.
- Open the Excel file if people will use it.

## When something goes wrong

| What you see | What to do |
| --- | --- |
| No fields under a dataset | open it and choose *Show the data* to see the reason |
| `#Error` on the page | the warning names the component and the reason. Often a text is used as a number: change the type of the column |
| A total is too high | linked tables repeat rows. See [Database tables](#database-tables) |
| A field is empty outside a table | there is no current row there. Use `=first(fields.name, "Dataset")` |
| The heading appears only once | turn on *Repeat on every page* for the heading row |
| A script cannot be saved | there is a mistake at the top or in how it is written. The list below the editor says where |
| *The page can only be filled inside* `layout` | move `report.body.add(…)` into `fn layout` |
| *There is no property … here* | check the spelling, or design such a component and look at its script |
| `=…` is printed as it is, in a script | write `expr("…")` without the `=` |
| *The design script takes too long* | a loop at the top never ends |
| There is no *Publish* | you can design in this folder, but not publish. Ask somebody who [manages it](#who-can-use-a-report) |
| There is no *Assistant* or no *AI tools* | an administrator has not turned it on, or your account cannot design reports |
| The assistant cannot find a table | ask an administrator to open the connection to you |
| *The report … is not published*, with the name of a *Subreport* | publish that report too |
| Somebody cannot find a report | publish it, and invite them to its folder |
| Somebody sees no rows, but you do | the report may show [each person their own data](#show-people-only-their-own-data). Compare the data with their username and groups |
| *You may not use one of the connections* | ask an administrator to open the connection to you |

## Limits

- A dataset can have 100,000 rows, unless your administrator changed that. Filter in the database.
- A script can add 10,000 components. A script can be turned back into drag and drop with up to 2,000.
- Five of your reports can run or wait at the same time.
- A schedule can send one file to 20 people, or 500 copies to the people on a list.
- Scripts cannot reach files or the network. Of other reports, they can show only those whose id is written in them.
