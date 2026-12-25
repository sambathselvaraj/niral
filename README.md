# Niral

*Niral* (நிரல்) is Tamil for a row, a column, an order, and a computer program.

A self-hosted web app for designing reports by drag and drop and producing PDFs from them.
Data comes from PostgreSQL, MySQL, MariaDB, SQL Server, SQLite, uploaded files (CSV, XLSX, JSON) or rows typed in by hand.
Any property can be an expression, and people with permission can write scripts and SQL.

The code, settings and Docker names use the plain name `reporter`.

## Start it

You need Docker with Compose. The first build compiles everything. If it runs out of memory, set fewer
jobs with `docker compose build --build-arg JOBS=1`.

```sh
cp .env.example .env
```

Fill in two values in `.env`, each with its own output from `openssl`, before the first start:

| Setting | Command |
| --- | --- |
| `REPORTER_DB_PASSWORD` | `openssl rand -hex 24` |
| `REPORTER_SECRET_KEY` | `openssl rand -base64 32` |

```sh
docker compose up -d --build
docker compose exec app reporter-server create-admin yourname   # asks for a password
```

Open <http://localhost:8080> and sign in.

To let other computers in, put a proxy with HTTPS in front of port 8080 and set
`REPORTER_PUBLIC_URL` to the address people type, such as `https://reports.example.com`.
Requests that change something are refused from any other address.

### Keep safe

- **`.env`.** Without the same `REPORTER_SECRET_KEY`, every connection password must be entered again.
- **The database:** `docker compose exec db pg_dump -U reporter reporter > reporter.sql`
- **The `data` volume**, which holds uploaded files.

## Make a report

1. **Connections** (admins): add a database and choose who may use it.
2. **Reports**: make a folder, share it, then choose *New report*.
3. Add a dataset, and drag it onto the page to get a table. Drag single fields into cells or onto
   the page. *Matrix* builds a table whose columns come from the data, and *Chart* draws columns, bars,
   lines or a pie.
4. *Preview* shows the real PDF. *Publish* makes that version available to viewers. Later saves stay
   private until you publish again.

### Choose data without SQL

Choose *Database tables* as the source of a dataset, and pick a table to start from. Niral then offers the tables
that are linked to it by a foreign key. For other tables, choose which columns belong together.

- **Rows without a match stay**, with empty columns, unless you choose to leave them out.
- **Niral warns when a linked table can have several matching rows**, such as the lines of an order. The order is then
  repeated for each line, so adding up its amount would count it several times.
- **Filters** compare a column with a value you type or with a parameter, which is added to the report for you.
  A filter can be left out when nobody fills in its parameter.
- **A day covers all of its times**, in the report's time zone. *Is on or before 31 January* includes that evening.
- ***Is not* and *is none of* also find rows where the column is empty.**
- ***Contains* and *starts with* ignore capital letters** in PostgreSQL and, for the letters A to Z, in SQLite. In the
  other databases that depends on the column's collation, and so does *is*.
- **In SQLite, a column without a type is compared as text**, such as a count or sum in a view. *Is more than* then goes
  by letters, so 9 comes after 10. Filter such numbers with SQL.
- **Leave out repeated rows** makes a list for a parameter to choose from.

Add up amounts and group rows in the report itself. Anything else needs SQL.

### Write SQL

SQL refers to the report's parameters as `:name`. They are always passed separately from the SQL and
never pasted into it. How to use a parameter with several values depends on the database:

| Database | Condition |
| --- | --- |
| PostgreSQL | `id = ANY(:ids)` |
| MySQL, MariaDB, SQL Server | `id IN (:ids)` |
| SQLite | `id IN (SELECT value FROM json_each(:ids))` |

### Who may do what

| | Viewer | Designer | Admin |
| --- | --- | --- | --- |
| Run published reports in shared folders | yes | yes | yes |
| Design reports in folders shared for editing | | yes | yes |
| Choose tables of the connections they were given | | yes | yes |
| Write SQL, report scripts and dataset scripts | | with *write code* | yes |
| Manage people and connections | | | yes |

An admin gives designers a connection under *Connections*, *Who can use it*. That lets them see **every table the
connection's login can read**, also without *write code*, so give the login no more than that. Taking *write code* away
does not take the connection away.

Designers without a connection can still use database data through **shared datasets**, which someone else makes once.

### Single sign-on

People can sign in through any provider that supports OpenID Connect, such as Microsoft Entra, Google Workspace,
Okta or Keycloak.

1. Register Niral there as a *web application* with this redirect address:
   `https://reports.example.com/api/sso/callback`, with your own `REPORTER_PUBLIC_URL` in front.
2. Choose there who may use it. Everyone the provider lets through gets an account.
3. Put the issuer, client ID and client secret in `.env`, with a name for the button, and restart Niral:

| Provider | `REPORTER_OIDC_ISSUER` |
| --- | --- |
| Microsoft Entra | `https://login.microsoftonline.com/TENANT-ID/v2.0`, with your own tenant ID and not `common` |
| Google Workspace | `https://accounts.google.com`, and set `REPORTER_OIDC_GOOGLE_DOMAINS` |
| Okta | `https://YOUR-COMPANY.okta.com` |
| Keycloak | `https://KEYCLOAK/realms/YOUR-REALM` |

- **New people** become viewers who see no folders until someone shares one. An admin can change their role under
  *People*.
- **People who already have a password** sign in with it once, choose their name in the menu, and then *Connect*.
  Niral never matches accounts by name or email address, because those can be changed at some providers.
- **If someone uses single sign-on before connecting,** they get a second, empty account. An admin opens that account
  under *People*, chooses *Remove single sign-on*, sets any password and turns it off. After that, *Connect* works.
- **Keep the registration at the provider.** Microsoft Entra gives everyone a new identity when Niral is registered
  again, and all of them would have to connect again.
- **Passwords keep working** for those who have one. Keep an admin with a password for when the provider is down.
- **When someone leaves**, also turn them off under *People*. Blocking them at the provider ends their access within
  12 hours, but not if they have a password, and their schedules go on sending reports.

### Connect a database safely

The real protection is a database user that can only read what reports need. Niral also sets a time
limit and, except on SQL Server, runs queries in a read-only transaction.

In PostgreSQL:

```sql
CREATE ROLE report_reader LOGIN PASSWORD '...';
GRANT CONNECT ON DATABASE sales TO report_reader;
GRANT USAGE ON SCHEMA public TO report_reader;
GRANT SELECT ON orders, customers TO report_reader;
```

In MySQL and MariaDB:

```sql
CREATE USER report_reader IDENTIFIED BY '...';
GRANT SELECT ON sales.* TO report_reader;
```

In SQL Server, where **the user's rights are the only thing that stops a query from changing data**:

```sql
CREATE LOGIN report_reader WITH PASSWORD = '...';
USE sales;
CREATE USER report_reader FOR LOGIN report_reader;
GRANT SELECT ON SCHEMA::dbo TO report_reader;
```

Dates and times:

- **PostgreSQL, MySQL and MariaDB** run each query in the report's time zone. `now()` and filters such as
  `ordered_at >= :day` mean the same days as the report shows.
- **MySQL and MariaDB** need their
  [time zone tables](https://dev.mysql.com/doc/refman/8.4/en/time-zone-support.html) for zones that change
  their clocks, such as `Europe/Berlin`. Without them, queries with a date parameter stop with a message.
- **SQL Server** has no such setting, and compares a `datetimeoffset` with a date in UTC. Name the zone in the
  query: `CAST(ordered_at AT TIME ZONE 'India Standard Time' AS date) = :day`.

Other differences:

- **MySQL:** Niral turns off the optimizer's `derived_condition_pushdown`, because MySQL 8.4 can leave out rows
  with it. Queries that filter a view or subquery may be slower than in other tools.
- **SQL Server:** sign in with a SQL Server login, not a Windows or Microsoft Entra account. Give the port
  of a named instance instead of its name. A query returns the result of a single `SELECT`.

From inside Docker, `localhost` is the container itself. Use the database server's own name.

SQLite files can be uploaded, or opened from folders listed in `REPORTER_SQLITE_DIRS`. With Docker,
mount such a folder into the `app` service as well and list its path inside the container.

## Expressions

A value that starts with `=` is an expression, written in [Rhai](https://rhai.rs/book/).

```
=fields.qty * fields.price
=if fields.due < today() { "#b3261e" } else { "#000000" }
="Page " + globals.page + " of " + globals.total_pages
```

| Write | To get |
| --- | --- |
| `fields.name`, `fields["Unit Price"]` | a column of the current row |
| `params.name` | a parameter |
| `globals.run_at`, `.report_name`, `.user` | facts about this run |
| `globals.page`, `.total_pages` | page numbers, only in page headers and footers |
| `sum(x)`, `avg`, `min`, `max`, `count()`, `count_distinct`, `first`, `last` | a summary of the current group |
| `sum(x, "Region")` | the same for a named group or dataset |
| `running_sum(x)`, `row_number()` | a value that builds up row by row |
| `lookup(key, "Dataset", "key column", "result column")` | a value from another dataset |
| `format(x, "N2")` | text in the report's language |
| `round(x, 2)`, `round_even(x, 2)` | rounding, with halves away from zero or to the even digit |
| `floor(x)`, `ceiling(x)`, `int_div(a, b)` | whole numbers |
| `number("1.50")` | a number from a text |
| `trimmed(x)`, `replaced(x, "a", "b")`, `join(params.ids, ", ")` | text without spaces around it, with parts replaced, or from a list |
| `today()`, `now()`, `date("2026-01-31")`, `date_of(x)` | dates |
| `add_days(d, 30)`, `add_months(d, 1)`, `add_minutes(d, 90)`, `start_of_month(d)`, `days_between(a, b)` | date arithmetic |
| `d.year`, `.quarter`, `.month`, `.day`, `.weekday` | parts of a date |

Numbers are exact decimals, so `1 / 4` is `0.25`. Arithmetic with an empty value stays empty, and
summaries skip empty values. An expression that fails prints `#Error` and adds a warning to the run,
and the rest of the report still prints.

**Formats:** `N2` number, `C2` currency, `P1` percent, `F2` without separators, `d` and `D` short and
long date, `t` time, `g` date and time, or a pattern such as `#,##0.00` or `dd MMM yyyy`.

**Report script:** functions for every expression in the report. They see only what is passed to them.

```rust
fn with_tax(amount, rate) { amount * (1 + rate / 100) }
```

**Dataset script:** receives `rows` and returns the rows to use.

```rust
rows.filter(|r| r.status != "cancelled")
```

Scripts cannot reach files, the network or other scripts, and are stopped when they run too long.

## Charts

A chart has one mark for each *category* and prints a *value* for it, usually a summary such as
`sum(fields.amount)`. Give it several values, or one color for each value of a field, to compare series.

- Inside a table, a chart covers the rows of the group it is in. Drop it into an empty cell.
- Seven series or six slices get a color. The smallest of the rest are combined into *Other*, worked out
  from their rows, so averages stay right.
- In a chart repeated for each group, a value keeps its color. So it does in other charts of the same
  field, as long as they show the same values and there are enough colors for all of them.
- Months without data leave a gap in a line instead of dropping to zero.
- Long names fit best next to horizontal bars. The run shows a warning when names or values were left out.

## Excel and CSV

People who run a report can also save its tables as Excel or CSV, from the bar above the pages.

- The file holds what the tables on the pages show, with the same filters, groups and totals. Columns the
  report leaves out are not in it. Text outside tables, pictures and charts are left out.
- **Excel** gets one sheet per table, with real numbers and dates in the report's formats. Excel keeps about
  15 digits, so a longer number is written as text and the run shows a warning.
- **CSV** has plain values, such as `1234.5` and `2026-01-31`, and an empty line between tables. Text that a
  spreadsheet would run as a formula starts with an apostrophe.
- A number is written in full even where the page rounds it. A date shown only in part, such as *Feb 2026*,
  is written as that text.
- Names of row groups are repeated on every row, so the rows can be sorted and filtered.

## Reports from SSRS

**Import from SSRS** in a folder opens an `.rdl` file from SQL Server Reporting Services 2008 or later as
a new report. It needs the permission to write code. Nothing is saved until you save it.

- **Connections:** you choose a Niral connection for each data source. Passwords and server names in the file
  are not read.
- **What is converted:** text, lines, rectangles, embedded PNG and JPEG images, tables, matrices, simple charts,
  parameters, queries, filters, sorting, page breaks, and most expressions.
- **What is not:** the designer lists it under **To do** and **To check**, with the original next to it. Where the
  report would otherwise show wrong data, it does not run until you replace the part named `not_converted`.

These have no counterpart in Niral. You get a marked box, or a note:

- subreports, tables inside other tables, gauges, maps, and images from a database or an address
- the report's own Visual Basic code, which is kept as a remark in the report script
- filters of a group, `Like` and `Top N` filters, and choices that depend on another parameter
- hidden parameters: **everybody who runs the report sees them and can change them**
- shared datasets, because they are not in the file
- several looks within one text, starting page numbers again, and what only works on a screen, such as links
  and showing details with a click

Stored procedures become `EXEC name @a = :a`. Queries with variables and temporary tables run as they are. SSRS
uses the first result of a procedure that returns several, and Niral stops with a message.

A query for PostgreSQL that takes several values needs
`= ANY(:ids)` in place of `IN (:ids)`.

SQL Server usually ignores capital letters when it groups and filters, and SSRS follows it. Niral does not:
`North` and `north` are two groups.

Compare an imported report with the original before others rely on it.

## Schedules

People who can design in a folder can have its published reports sent by email: every day, on some weekdays
or once a month. Choose the clock next to a report. *Schedules* in the menu shows when each was last sent.

- A schedule runs with its owner's rights. They are checked again every time, so it stops when the owner
  loses access or the report is withdrawn. Admins see all schedules and can pause or delete them.
- Values nobody set follow the report. With a default such as `=today()`, each run gets the current date.
- Times follow the clock of the chosen time zone, also when it changes to summer time.
- After five failures in a row a schedule pauses. If the server was off, a missed report is sent once.

To set it up, give the server a mail account:

```sh
REPORTER_SMTP_HOST=smtp.example.com
REPORTER_SMTP_USER=reports@example.com
REPORTER_SMTP_PASSWORD=...
REPORTER_MAIL_FROM="Reports <reports@example.com>"
REPORTER_MAIL_DOMAINS=example.com
```

**Set `REPORTER_MAIL_DOMAINS`.** Without it, designers can send reports to any address in the world.

## Settings

| Variable | Default | Meaning |
| --- | --- | --- |
| `REPORTER_DATABASE_URL` | required | PostgreSQL database for Niral's own data |
| `REPORTER_SECRET_KEY` | required | encrypts stored connection passwords |
| `REPORTER_PUBLIC_URL` | `http://localhost:8080` | the address people type |
| `REPORTER_LISTEN` | `127.0.0.1:8080` | where the server listens |
| `REPORTER_DATA_DIR` | `data` | uploaded files and finished reports |
| `REPORTER_WEB_DIR` | | the built web app |
| `REPORTER_SQLITE_DIRS` | | folders with SQLite files admins may connect, separated by `:` |
| `REPORTER_FONTS_DIR` | | more `.ttf` and `.otf` fonts |
| `REPORTER_WORKERS` | `2` | reports made at the same time |
| `REPORTER_RUN_TIMEOUT_SECONDS` | `120` | longest time for one report |
| `REPORTER_KEEP_OUTPUT_HOURS` | `24` | how long finished reports are kept |
| `REPORTER_MAX_ROWS` | `100000` | most rows in one dataset |
| `REPORTER_SMTP_HOST` | | mail server; without it there are no schedules |
| `REPORTER_SMTP_SECURITY` | `starttls` | `starttls`, `tls`, or `none` for a server on the same machine |
| `REPORTER_SMTP_PORT` | `587`, `465`, `25` | depends on the security |
| `REPORTER_SMTP_USER`, `REPORTER_SMTP_PASSWORD` | | the mail account, if the server needs one |
| `REPORTER_SMTP_CA_FILE` | | certificate of a private authority the mail server uses, as PEM |
| `REPORTER_MAIL_FROM` | required for mail | the sender |
| `REPORTER_MAIL_DOMAINS` | any | domains reports may be sent to, separated by commas |
| `REPORTER_MAIL_MAX_MB` | `15` | largest file to send |
| `REPORTER_OIDC_ISSUER` | | the identity provider; without it people sign in with a password only |
| `REPORTER_OIDC_CLIENT_ID`, `REPORTER_OIDC_CLIENT_SECRET` | required with an issuer | how the provider knows Niral |
| `REPORTER_OIDC_NAME` | `single sign-on` | what the sign-in button calls it |
| `REPORTER_OIDC_GOOGLE_DOMAINS` | required with Google | Workspace domains that may sign in, separated by commas |
| `REPORTER_OIDC_CA_FILE` | | certificate of a private authority the provider uses, as PEM |

With Docker, Compose sets the first six and passes on the limits, mail and sign-on settings from `.env`, where the secret
key and public address are set too. For more fonts, SQLite folders or a private certificate, add
the variable and a volume to the `app` service.

## Limits

- One identity provider for single sign-on. Its groups do not set roles here.
- A table cannot contain another table. Many invoices can be printed in one run by grouping one table
  by invoice with a page break, but not when each invoice needs two separate tables.
- Script limits apply to each value, not to memory in total. Give *write code* only to people you trust.
- Only Latin fonts are bundled. Add others with `REPORTER_FONTS_DIR`. A run warns about characters it
  could not print.

## Development

You need Rust 1.92 or later, Node.js 22.22 or later, and Docker for the database.

```sh
docker compose up -d db
export REPORTER_DATABASE_URL=postgres://reporter:reporter-dev@127.0.0.1:5460/reporter
export REPORTER_SECRET_KEY=$(openssl rand -base64 32)   # keep it, or saved passwords are lost
export REPORTER_PUBLIC_URL=http://localhost:5173
cargo run -p reporter-server -- create-admin yourname
cargo run -p reporter-server

cd web && npm ci && npm run dev                         # in a second terminal
```

Checks:

```sh
cargo fmt --check && cargo clippy --workspace --all-targets -- -D warnings && cargo test --workspace
cd web && npm run typecheck && npm run lint && npm test && npm run build
```

The tests need the `db` service, and create and drop databases named `reporter_test_*` in it. The tests for
MySQL, MariaDB and SQL Server are ignored unless asked for. `databases.rs` and `tables.rs` in
`crates/reporter-data/tests` say how.

| Folder | Contents |
| --- | --- |
| `crates/reporter-engine` | report format, expressions, layout, PDF and spreadsheets. No input or output |
| `crates/reporter-data` | reading databases, files and typed-in rows |
| `crates/reporter-rdl` | turning SSRS reports into Niral reports. No input or output |
| `crates/reporter-server` | API, accounts, permissions, versions and runs |
| `crates/reporter-cli` | renders a report from files: `cargo run -p reporter-cli -- fixtures/invoice.json fixtures/invoice.data.json out.pdf`, or `.xlsx` or `.csv`. Also `import report.rdl report.json` |
| `web` | designer, viewer and admin screens |

The web app uses [Astryx](https://github.com/meta/astryx) components. Its colors, fonts and corners are set in
`web/src/theme/reporter.ts`. After changing that file, update `web/src/theme/built`:

```sh
cd web && npm run theme
```

The name people see is in `web/src/brand.ts` and the title of `web/index.html`. The logo is drawn by
`Registration` in `web/src/ui/index.tsx`, and the browser icon is `web/public/icon.svg`.

After changing a Rust type that the web app uses, update `web/src/generated`:

```sh
cargo run -p reporter-server --features types --example export-types
```

When a layout change is intended, `UPDATE_EXPECTED=1 cargo test -p reporter-engine --test fixtures`
renews the expected pages. Look at them before committing.

The bundled Noto fonts are under the SIL Open Font License, in `assets/fonts/LICENSE-OFL.txt`.
