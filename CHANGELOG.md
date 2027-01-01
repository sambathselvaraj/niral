# Changes

What each version of Niral brings. Before you update, make a
[backup](https://github.com/sambathselvaraj/niral/blob/main/docs/admin-guide.md#backups).

## Next

- **Choices that depend on another parameter,** such as the cities of a country. Parameters can also start with values from a dataset.
- **Hidden parameters.** Nobody is asked for them, and only people who can change the report can set them. One that starts with the
  username shows people only their own rows.
- **Only the largest or smallest:** tables, groups and charts can show the top ten, or the top ten percent. Groups and the categories of a
  chart can also have a condition.
- **`like(text, "A*")`** compares a text with a pattern.
- **More of a report from SSRS is taken over:** hidden parameters, choices that depend on others, start values from a dataset, `Like`,
  `Top N` and `Bottom N`, and the filters of groups.
- **Tables inside tables,** such as each order with its own list of items. Tables from SSRS keep theirs.
- **Reports inside reports:** *Subreport* shows a published report inside another one, with values from it. Subreports from SSRS are taken
  over, if the other report was imported and published before. A report that is used in another one can no longer be deleted.
- **Several looks in one text,** such as one bold word. Texts from SSRS keep theirs.
- **Shared datasets from SSRS:** choose the `.rsd` files together with the report.
- Fixed: a filter on the categories or series of a chart from SSRS was left out without a note, so that the chart showed too much.

## 0.2.0

- **Show a report on your website,** to visitors without an account. Your server chooses what each of them sees, with an API key.
  The [user guide](https://github.com/sambathselvaraj/niral/blob/main/docs/user-guide.md#show-a-report-on-your-website) has the steps.

**To update from 0.1.0,** follow [Update Niral](https://github.com/sambathselvaraj/niral/blob/main/docs/admin-guide.md#update-niral).
Make a backup first: 0.1.0 does not start with the database of 0.2.0.

**Good to know**

- A proxy in front of Niral must not set `X-Frame-Options` or a `Content-Security-Policy`, or reports do not show on other websites.
- Every dataset of a report that you show must filter by the value your server fixes, such as the customer. Niral cannot check this.

## 0.1.0

The first release. Niral is a web app for designing reports and producing them as PDF, Excel and CSV, on your own server.

- **Design** by drag and drop on a page of the real size, or with a script. Tables, matrices, charts, barcodes, and expressions in
  any property.
- **Data** from PostgreSQL, MySQL, MariaDB, SQL Server, SQLite, uploaded CSV, Excel and JSON files, or rows typed in by hand. Choose
  tables from a list, or write SQL.
- **Send reports by email** on a schedule, to everyone or to each person with their own values. Works with ordinary mail servers, and
  with Microsoft 365 without a password.
- **People, groups and folders** decide who may see, design and publish. Sign in with a password, Google, Microsoft, Zoho or another
  OpenID Connect provider.
- **Run reports from other programs** with API keys.
- **Import reports from SSRS** (RDL files). Niral lists what it could not take over.
- **Build reports with AI,** with the assistant in the designer or with your own AI tools. Off until an administrator turns it on.

**To install it,** follow the [setup guide](https://github.com/sambathselvaraj/niral/blob/main/docs/admin-guide.md#install-niral). The
image runs on 64-bit Intel, AMD and ARM servers.

**Good to know**

- This is a first version. The format of reports and the API can still change, and these notes will say so.
- Sending through Microsoft 365 without a password was tested with a stand-in for Microsoft, and not yet with a real mailbox.
