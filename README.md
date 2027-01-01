# Niral

[![Checks](https://github.com/sambathselvaraj/niral/actions/workflows/checks.yml/badge.svg?branch=main)](https://github.com/sambathselvaraj/niral/actions/workflows/checks.yml)

*Niral* (நிரல்) is Tamil for a row, a column, an order, and a computer program.

A self-hosted web app for designing reports by drag and drop and producing PDFs from them.
Data comes from PostgreSQL, MySQL, MariaDB, SQL Server, SQLite, uploaded files (CSV, XLSX, JSON) or rows typed in by hand.
Any property can be an expression, and people with permission can write scripts and SQL.

The code, settings and Docker names use the plain name `reporter`.

## Start it

The [setup guide](docs/admin-guide.md) has every step in detail, with sign-in, email and backups. In short:

You need Docker with Compose, on a 64-bit Intel, AMD or ARM computer. In a new folder:

```sh
curl -fLO https://github.com/sambathselvaraj/niral/releases/latest/download/docker-compose.yml
# Makes the two keys, unless there are some already.
[ -e .env ] || (umask 077; { echo "REPORTER_DB_PASSWORD=$(openssl rand -hex 24)"
  echo "REPORTER_SECRET_KEY=$(openssl rand -base64 32)"; } > .env)
docker compose up -d
docker compose exec app reporter-server create-admin yourname   # asks for a password
```

Open <http://localhost:8080> and sign in.

To let other computers in, put a proxy with HTTPS in front of port 8080 and set
`REPORTER_PUBLIC_URL` to the address people type, such as `https://reports.example.com`.
Requests that change something are refused from any other address.

### Keep safe

- **`.env`.** Without the same `REPORTER_SECRET_KEY`, every stored password, key and client secret must be entered again.
- **The database:** `docker compose exec db pg_dump -U reporter reporter > reporter.sql`
- **The `data` volume**, which holds uploaded files.

## Make a report

The [user guide](docs/user-guide.md) explains every step, with examples. The app shows it under *Help*.
The [setup guide](docs/admin-guide.md) is for administrators, who find it under *Manage*, *Setup guide*.

1. **Connections** (admins): add a database and choose who may use it.
2. **People** and **Groups** (admins): add people, and put those who need the same reports in a group.
3. **Reports**: make a folder, invite people and groups to it, then choose *New report*.
4. Add a dataset, and drag it onto the page to get a table. Drag single fields into cells or onto
   the page. *Matrix* builds a table whose columns come from the data, and *Chart* draws columns, bars,
   lines or a pie.
5. *Preview* shows the real PDF. *Publish* makes that version available to viewers. Later saves stay
   private until you publish again.

A report that asks for values first shows its layout until it is run, both in *Preview* and when somebody opens the
published version. Names of fields such as
`[customer]` stand in for the data, and charts are examples. No data is read for this, and no formulas are shown.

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
| Run published reports in folders they are invited to | yes | yes | yes |
| Design reports in folders where they *can design reports* | | yes | yes |
| Publish, delete and invite in folders where they *can publish and invite* | | yes | yes |
| Choose tables of the connections they were given | | yes | yes |
| Write SQL, report scripts, dataset scripts and design scripts | | with *write code* | yes |
| Manage people, groups, connections and top-level folders | | | yes |

People and **groups** are invited to a folder, which covers the folders inside it too. The strongest access counts, and
admins need no invitation. A group has no role of its own: viewers in it can only run reports.

Everyone who runs a report with the same values gets the same data. A report can show less to some people with a
condition on `globals.username` or `globals.groups`. The user guide explains
[how](docs/user-guide.md#show-people-only-their-own-data), and [the access architecture](docs/access.md) why.

**After an upgrade from a version without groups,** designers keep their folders but can no longer publish or delete
reports. Give those who should *Can publish and invite* on their folders.

An admin gives designers and groups a connection under *Connections*, *Who can use it*. That lets them see **every table the
connection's login can read**, also without *write code*, so give the login no more than that. Taking *write code* away
does not take the connection away.

Designers without a connection can still use database data through **shared datasets**, which someone else makes once.

### Single sign-on

People can sign in with **Google Workspace, Microsoft and Zoho**. An admin sets these up under *Manage*, *Sign-in*, without a
restart. The sign-in page shows a button for each one that is turned on, and for no other.

1. Under *Sign-in*, choose *Set up*, and copy the redirect address:
   `https://reports.example.com/api/sso/callback`, with your own `REPORTER_PUBLIC_URL` in front.
2. Register Niral at the provider as a *web application* with this address.
3. Enter the client ID, the client secret, and whose accounts may sign in. The
   [setup guide](docs/admin-guide.md#sign-in-with-google-microsoft-or-zoho) shows where to find each of them:

| Provider | Register at | Who can sign in |
| --- | --- | --- |
| Google | [Google Cloud](https://console.cloud.google.com/apis/credentials), *OAuth client ID* | Workspace accounts of your domains, and no private Google accounts |
| Microsoft | [Microsoft Entra](https://entra.microsoft.com), *App registrations* | accounts of your tenant, guests included. Limit it further in Entra |
| Zoho | [Zoho API Console](https://api-console.zoho.com/), *Server-based Applications* | accounts with a confirmed email address at your domains |

- **Only admins** can see or change these settings. The client secret is encrypted with `REPORTER_SECRET_KEY`
  (XChaCha20-Poly1305) before it is stored, and is never shown again, not even to admins. The client ID is not secret: every
  browser that signs in sees it.
- **Zoho does not say which organization an account belongs to,** so the email address decides. Somebody who leaves could keep
  a Zoho account with that address, so turn them off under *People* too. Choose the data center where your organization's
  accounts are. Accounts in another one cannot sign in.
- **Microsoft secrets expire.** Enter the new one under *Sign-in* before that.
- **Turning a service off** stops new sign-ins at once. People who are signed in stay so for up to 12 hours.

**Any other provider** with OpenID Connect, such as Okta or Keycloak, can be added in `.env`, followed by a restart. There can
be one, besides those above. `REPORTER_OIDC_NAME` is the name on its button:

| Provider | `REPORTER_OIDC_ISSUER` |
| --- | --- |
| Okta | `https://YOUR-COMPANY.okta.com` |
| Keycloak | `https://KEYCLOAK/realms/YOUR-REALM` |

Google and Microsoft that were set up this way keep working. To move one to *Sign-in*, use the same client ID there, so that
everyone keeps their account, and remove it from `.env`.

For all of them:

- **New people** become viewers who see no folders until someone invites them or an admin adds them to a group. An
  admin can change their role under *People*.
- **Usernames come from the provider,** and can be email addresses. Some providers let people choose them, and reports can
  decide by username what to show. So check the username under *People* before you invite somebody new.
- **People who already have a password** sign in with it once, choose their name in the menu, and then *Connect*.
  Niral never matches accounts by name or email address, because those can be changed at some providers.
- **Everyone should use the same service each time.** With another one, they are told that their username is already in use,
  or get a second, empty account if their username is different there.
- **If someone uses single sign-on before connecting,** they get a second, empty account. An admin opens that account
  under *People*, chooses *Remove single sign-on*, sets any password and turns it off. After that, *Connect* works.
- **Keep the registration at the provider.** Microsoft Entra gives everyone a new identity when Niral is registered
  again, and all of them would have to connect again.
- **Passwords keep working** for those who have one. Keep an admin with a password for when the provider is down.
- **When someone leaves**, also turn them off under *People*. Blocking them at the provider ends their access within
  12 hours, also for their AI tools and API keys, but not if they have a password. Their schedules go on sending reports.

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
| `globals.run_at`, `.report_name`, `.user` | facts about this run. `user` is the name to print |
| `globals.username`, `.groups` | who runs the report, for conditions such as `"Finance" in globals.groups` |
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

## Design a report with a script

Every report has a script that makes it. *Script*, next to *Design*, shows it, and it follows every change you make by
drag and drop. For full control, choose **Edit as script** and write it yourself. This needs *write code*.

From then on the script makes the report, and drag and drop is turned off for it. **Turn back into drag and drop** goes
on with what the script made with the values of your last preview. Its loops and conditions are lost, and text it took
from the rows no longer changes with them.

This one gives each customer a page with two tables:

```rust
// Declared when the report is saved.
report.add_parameter(#{ name: "year", type: "integer", label: "Year", "default": 2026 });
report.add_dataset(#{ name: "Sales", source: #{
    type: "manual",
    columns: [#{ name: "customer", type: "text" }, #{ name: "item", type: "text" }, #{ name: "amount", type: "decimal" }],
    rows: [["Anna", "Paper", 12.5], ["Ben", "Ink", 30], ["Anna", "Pens", 7]],
} });

// Runs every time the report runs.
fn layout(report, params, data) {
    let y = 0;
    for customer in data.Sales.distinct("customer") {
        let own = data.Sales.matching("customer", customer);
        report.body.add(#{ type: "text", y: y, width: mm(180), height: mm(10), new_page: true,
            text: `${customer} in ${params.year}: ${own.len()} sales`, style: #{ size: 16, bold: true } });
        report.body.add(table(y + mm(12), customer, "item", "fields.item"));
        report.body.add(table(y + mm(30), customer, "total", "sum(fields.amount)"));
        y += mm(50);
    }
}

fn table(y, customer, name, value) {
    #{ type: "tablix", name: name + " " + customer, y: y, width: mm(80), height: mm(7),
       dataset: "Sales", filter: expr("fields.customer == " + quoted(customer)),
       columns: [mm(80)],
       rows: [#{ height: mm(7), cells: [#{ content: #{ type: "text", text: expr(value) } }] }],
       row_groups: [if name == "total" { #{} } else { #{ group: #{ name: "Rows " + customer } } }] }
}
```

**At the top** go parameters, datasets, `report.page` and `report.locale`. This part runs when the report is saved and
sees no values and no rows. Its `today()` is the day of saving. For a parameter that follows the date, write
`"default": expr("today()")`.

**`layout`** runs every time and fills `report.page_header`, `report.body` and `report.page_footer`.

| Write | To get |
| --- | --- |
| `report.body.add(#{ type: "text", … })` | a component: `text`, `tablix` (tables and matrices), `chart`, `image`, `barcode`, `line`, `rectangle` or `subreport` |
| `report.page_header.height = mm(20)` | the height of a section. The body grows by itself |
| `mm(12.5)` | a length. All lengths and positions need it |
| `new_page: true` | this component, and everything at or below its top, on a new page. Only in the body |
| `params.year` | the value of a parameter |
| `data.Sales`, `data["My rows"]` | the rows of a dataset, for `for row in …`, `[0]`, `.len()` and `.is_empty()` |
| `.distinct("customer")` | each different value once |
| `.matching("customer", value)` | the rows with this value |
| `expr("sum(fields.amount)")` | an [expression](#expressions) that is worked out while the page is filled. It can call the script's functions |
| `quoted(value)` | a value as part of such an expression |

- **Only `expr` makes an expression.** All other text is printed as it is, even when it starts with `=`. So a parameter or
  a name in the database can never run as code.
- **Property names** are those of the saved report. To look one up, design the component by drag and drop and open
  *Script*. A name that does not exist is reported with its line.
- **Mistakes in `layout`** show up in *Preview*, because it needs the rows. A script with a mistake at the top, or that
  cannot be read at all, cannot be saved.
- **Before a report is run**, its layout is shown with one made-up row in each dataset, and every field has a name such as
  `[customer]` for a value. Comparing it with `==`, `<` or `>` is never true, so parts that depend on that are left out.
  A script that cannot work with it, for example `if row.paid { … }`, only gets the request to fill in the values.
- **An image** has to be named by its id in the script. The list next to the script
  inserts it, and also datasets on your connections.

## Build reports with AI

An admin turns these on under *AI*. Both are off at first, and work with the rights of the person who uses them.

- **MCP server.** Claude Code, Codex, Antigravity and other tools can create, edit, script, preview, publish and delete
  reports. They connect to `/mcp`, with a browser sign-in (OAuth) or an API key made under *AI tools*:

  ```sh
  claude mcp add --transport http niral https://reports.example.com/mcp
  claude mcp login niral
  ```

- **Assistant in the designer.** Builds and changes the open report by conversation, with undo and *Revert to last saved
  version*. It uses an API key from Anthropic, OpenAI or Google, or Amazon Bedrock.

The [setup guide](docs/admin-guide.md#turn-on-ai) says what each needs and what is sent to the provider, and the
[user guide](docs/user-guide.md#build-reports-with-ai) how to use them.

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
- **Shared datasets:** choose their `.rsd` files together with the report. They become datasets of that
  report. To use one in several reports, make a shared dataset in Niral with the same query.
- **Subreports:** import and publish those reports first. Niral finds them by their name.
- **What is converted:** text, lines, rectangles, embedded PNG and JPEG images, tables, matrices, simple charts,
  parameters, queries, filters, sorting, page breaks, and most expressions.
- **What is not:** the designer lists it under **To do** and **To check**, with the original next to it. Where the
  report would otherwise show wrong data, it does not run until you replace the part named `not_converted`.

These have no counterpart in Niral. You get a marked box, or a note:

- gauges, maps, and images from a database or an address
- the report's own Visual Basic code, which is kept as a remark in the report script
- `Top N` filters of a dataset, and filters that come after a `Top N`
- starting page numbers again, and what only works on a screen, such as links and showing details with a click

Stored procedures become `EXEC name @a = :a`. Queries with variables and temporary tables run as they are. SSRS
uses the first result of a procedure that returns several, and Niral stops with a message.

A query for PostgreSQL that takes several values needs
`= ANY(:ids)` in place of `IN (:ids)`.

SQL Server usually ignores capital letters when it groups and filters, and SSRS follows it. Niral does not:
`North` and `north` are two groups, and a `Like` filter tells them apart as well.

Compare an imported report with the original before others rely on it.

## Schedules

People who can design in a folder can have its published reports sent by email: every day, on some weekdays
or once a month. Choose the clock next to a report. *Schedules* in the menu shows when each was last sent.

- A schedule runs with its owner's rights. They are checked again every time, so it stops when the owner
  loses access or the report is withdrawn. Admins see all schedules and can pause or delete them.
- Everybody gets the same file, or each person on a list gets a copy with their own values, such as each customer their
  own statement. One doubtful row stops all of it, and a log shows who got theirs. See the
  [user guide](docs/user-guide.md#send-everyone-their-own-copy).
- Values nobody set follow the report. With a default such as `=today()`, each run gets the current date.
- Times follow the clock of the chosen time zone, also when it changes to summer time.
- After five failures in a row a schedule pauses. If the server was off, a missed report is sent once.

To set it up, an admin enters a mail account under *Email*. Niral tries it before saving, and stores the password
encrypted. The [setup guide](docs/admin-guide.md#send-reports-by-email) has the values for Google and Zoho. Microsoft 365
soon takes no passwords for this, so there [an app signs in](docs/admin-guide.md#microsoft-365-without-a-password).

**Fill in *Allowed domains*.** Without it, designers can send reports to any address in the world.

## Run reports from other programs

Everybody can make an API key under *API keys*. With it, a program runs the published reports that the person can run, or only
those in chosen folders, and can do nothing else:

```sh
curl --fail-with-body "https://reports.example.com/api/v1/reports/REPORT_ID/file" \
  -H "Authorization: Bearer YOUR_KEY" \
  --json '{"format": "pdf", "params": {"region": "North"}}' -o report.pdf
```

The [user guide](docs/user-guide.md#run-reports-from-other-programs) has the other requests, also for long reports.

With the same key, a website can [show a report to its visitors](docs/user-guide.md#show-a-report-on-your-website), who need no account.
Its server chooses the values that visitors cannot change, such as the number of the customer.

## Settings

| Variable | Default | Meaning |
| --- | --- | --- |
| `REPORTER_DATABASE_URL` | required | PostgreSQL database for Niral's own data |
| `REPORTER_SECRET_KEY` | required | encrypts stored passwords, such as those of connections and the mail account, and the client secrets of sign-in services |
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
| `REPORTER_CLAUDE_CODE` | | path of `claude`, to [try the assistant](docs/admin-guide.md#turn-on-ai) with your own sign-in |
| `REPORTER_SMTP_CA_FILE` | | certificate of a private authority the mail server uses, as PEM |
| `REPORTER_OIDC_ISSUER` | | one more provider, besides those set up under *Sign-in* |
| `REPORTER_OIDC_CLIENT_ID`, `REPORTER_OIDC_CLIENT_SECRET` | required with an issuer | how the provider knows Niral |
| `REPORTER_OIDC_NAME` | `single sign-on` | what the sign-in button calls it |
| `REPORTER_OIDC_GOOGLE_DOMAINS` | required with Google | Workspace domains that may sign in, separated by commas |
| `REPORTER_OIDC_CA_FILE` | | certificate of a private authority the provider uses, as PEM |

With Docker, Compose sets the first six and passes on the limits and sign-on settings from `.env`, where the secret
key and public address are set too. For more fonts, SQLite folders or a private certificate, add
the variable and a volume to the `app` service.

## Limits

- An account can be connected to one sign-in service at a time. Groups there set neither roles nor groups here.
- A table cannot contain another table. Many invoices can be printed in one run by grouping one table
  by invoice with a page break. When each invoice needs several tables, use a [design script](#design-a-report-with-a-script).
- A design script can add up to 10,000 components to a report.
- Script limits apply to each value, not to memory in total. Give *write code* only to people you trust.
- Only Latin fonts are bundled. Add others with `REPORTER_FONTS_DIR`. A run warns about characters it
  could not print.

## Development

To run your own changes in Docker, use `docker compose up -d --build` in a clone. It compiles everything, and without `--build`
Compose downloads the release instead. If it runs out of memory, set fewer jobs with `docker compose build --build-arg JOBS=1`.

You need Rust 1.94.1 or later, Node.js 22.22 or later, and Docker for the database.

```sh
docker compose up -d db
export REPORTER_DATABASE_URL=postgres://reporter:reporter-dev@127.0.0.1:5460/reporter
export REPORTER_SECRET_KEY=$(openssl rand -base64 32)   # keep it, or saved passwords and client secrets are lost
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

GitHub runs all of these for every push, also on MySQL, MariaDB and SQL Server, and builds and starts the Docker image. The steps
are in `.github/workflows/checks.yml`.

To release a version:

1. Set it in `Cargo.toml`, `web/package.json` and `docker-compose.yml`, run `cargo check` and `npm install` to update the lock files,
   and describe it in `CHANGELOG.md`. `scripts/release-notes.sh 0.2.0` says what is missing.
2. When the checks of that commit on `main` have passed, tag it: `git tag -a v0.2.0 -m "Release v0.2.0"`, and push the tag.
3. GitHub builds the image for both kinds of processors, starts each, publishes them, and drafts the release. Read the draft, and
   publish it.

| Folder | Contents |
| --- | --- |
| `crates/reporter-engine` | report format, expressions, layout, PDF and spreadsheets. No input or output |
| `crates/reporter-data` | reading databases, files and typed-in rows |
| `crates/reporter-rdl` | turning SSRS reports into Niral reports. No input or output |
| `crates/reporter-server` | API, accounts, permissions, versions and runs |
| `crates/reporter-cli` | renders a report from files: `cargo run -p reporter-cli -- fixtures/invoice.json fixtures/invoice.data.json out.pdf`, or `.xlsx` or `.csv`. Also `import report.rdl report.json shared.rsd` |
| `web` | designer, viewer and admin screens |

The web app uses [Astryx](https://github.com/meta/astryx) components. Its colors, fonts and corners are set in
`web/src/theme/reporter.ts`. After changing that file, update `web/src/theme/built`:

```sh
cd web && npm run theme
```

The name people see is in `web/src/brand.ts` and the title of `web/index.html`. The logo is drawn by
`Logo` in `web/src/ui/index.tsx`. The browser icon, `web/public/icon.svg`, is a simpler drawing that stays sharp when
small. Files for use elsewhere, with and without the name, are in `docs/logo`.

After changing a Rust type that the web app uses, update `web/src/generated`:

```sh
cargo run -p reporter-server --features types --example export-types
```

When a layout change is intended, `UPDATE_EXPECTED=1 cargo test -p reporter-engine --test fixtures`
renews the expected pages. Look at them before committing.

The bundled Noto fonts are under the SIL Open Font License, in `assets/fonts/LICENSE-OFL.txt`.
