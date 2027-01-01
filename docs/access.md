# Access architecture

Who may do what in Niral, and why it works that way. The [user guide](user-guide.md#who-can-use-a-report) explains how to
use it.

## In short

- People belong to **groups**.
- People and groups are invited to a **folder**. Whoever has access to a folder can run its published reports.
- By default, everyone who runs a report with the same parameters gets the same data. Niral does not filter it.
- When a report should show different things to different people, its designer adds a **condition** that looks at who
  runs it.

An installation serves one organization.

## Who may do what

Each account has a role: *Viewer*, *Designer* or *Admin*. Designers can also have *write code*. An invitation
to a folder has a level, and each level includes the one before:

| Level | Lets a viewer | Also lets a designer |
| --- | --- | --- |
| *View* | run published reports | use the shared datasets and files of the folder |
| *Edit* | nothing more | make, change, preview and schedule reports, datasets and files |
| *Manage* | nothing more | publish, withdraw and delete reports, and invite people and groups |

The screens call these levels *Can run reports*, *Can design reports* and *Can publish and invite*.

- An invitation covers the folders inside too. The strongest one counts, whether it is the person's own or a group's.
- Admins can do everything in every folder. Only they manage people, groups, connections, sign-in services, the
  mail server and top-level folders.
- Connections can be given to groups as well. Only the designers in the group can use them.
- A group has a name and members. It has no role, and does not contain other groups.

People who run a report need access only to its folder, not to its connections.

## Conditions on who runs the report

The databases are outside of Niral and do not know its people, so Niral cannot apply its permissions there. The
designer of a report does that where it is needed. Expressions and dataset scripts can use these, but not the functions of
a design script:

| Name | Value |
| --- | --- |
| `globals.username` | the username, which is unique |
| `globals.groups` | the names of the person's groups |
| `globals.user` | the display name. Only for printing, because two people can have the same one |

The server fills these in, and the person running the report cannot change them. Examples:

| Purpose | Where | Condition |
| --- | --- | --- |
| Show a component to one group | *Visible* | `="Finance" in globals.groups` |
| Show people their own rows in one table or chart | its filter | `fields.sales_rep == globals.username` |
| Show people their own rows in the whole report | the script of the dataset | `r.sales_rep == globals.username` in `rows.filter` |

- **To protect rows, use the script of the dataset.** It applies to everything in the report. A filter covers only its own
  table or chart, and totals elsewhere still count all rows. Dataset scripts need *write code*. A script that fails stops
  the run, while a component whose *Visible* condition fails is shown.
- **A parameter is protection only when it is hidden.** The person running the report chooses the value of any other, also when
  it has a default. A hidden one that starts with `=globals.username` can filter in the database, so other rows are not even
  read. The server refuses a value for it from people without *Edit* and from viewers, also through their
  API keys and links.
- **People with *Edit* can see all the data**, because they can use the dataset or the file in a report of their own.
  Without *write code* they cannot remove or change the script of a dataset, which would change published reports at once.
- **The condition runs after the data is read.** All rows still come from the database and count towards the row limit.
- **A scheduled report runs as its owner.** Everyone who receives it gets what the owner would see.
  When each person gets [a copy of their own](user-guide.md#send-everyone-their-own-copy), a parameter with a value from
  the list decides what is in it. It is made with the owner's rights too, so the report has to use that parameter.
- **Renaming a group** does not change the conditions that name it.

## Reports inside reports

- **Whoever can run a report sees the reports inside it,** also without access to their folders. So putting a report into another one
  shares it with more people, as with a shared dataset.
- To add one, its designer needs *View* on it. That is checked when the report is saved or previewed. One that was there before stays when
  others change the report.
- **The inner report runs as the person who runs the outer one.** Its conditions on `globals.username` and `globals.groups` hold.
- **Its hidden parameters can be set only by somebody with *Edit* on it.** The server records this with the saved report. Others can go on with the
  layout, but whoever changes what goes to the inner report, such as a dataset, a parameter or the table around it, needs that right too.
  What becomes hidden later is refused when the report runs.
- **A hidden parameter that gets its value from an open parameter of the outer report is open too.** Whoever sets it decides that.
- A script can show only reports whose id is written in it, and none that it puts together while it runs.
- An empty value is passed on as empty. The default of the inner report does not take its place.
- All of this holds for [visitors](#visitors-of-other-websites) too. What the program fixed protects an inner report only if it is passed on to it.

## AI

- **AI tools and the assistant act as the person who uses them**, with the same checks for every step. There is no
  account for an AI. An admin turns each of them on.
- A tool gets a token that works only at `/mcp`, and not in the rest of the app. The server keeps only a hash of it.
  It stops when the person ends it, changes their password or is turned off, and when an admin turns AI tools off.
  For people without a password it works only for 12 hours after each single sign-on, so that blocking them at the
  provider is enough.
- Without *see rows of data*, tools and the assistant get names of columns and layouts, and no values from databases or files.
  They do not get the number of rows either, nor columns that a script makes. With *write code*, SQL can still ask yes-or-no
  questions about the data, for example by failing or taking long. Where that matters, do not combine the two.
- Text in a database or a report can try to give orders to an AI. It can then do harm within the rights of the person, so
  give out *Manage* and *write code* with that in mind. The assistant can only change the draft on the screen. It cannot
  save, publish or delete.

## Other programs

- **An API key for running reports acts as the person who made it**, and works only under `/api/v1`. There it can run
  published reports, or only those in chosen folders and the folders inside them. When all of those are deleted, it can run none.
- It sees only the runs that it started, and not those of its owner or of other keys.
- It is separate from the keys for AI tools. Neither works in place of the other, and a browser session does not work there.
- The server keeps only a hash of it. It stops under the same conditions as the access of AI tools, but there is no switch
  for all of them, because it lets nobody do what they could not do with their password.

## Visitors of other websites

- **A link shows one report to somebody without an account.** A program makes it with an API key. It works for a time that the
  program chooses, up to a day, and can do no more than the key: when the key ends or its owner loses access, so does the link.
- **The program fixes the values of parameters.** This is the only thing that keeps the data of visitors apart, so here a parameter is
  protection. Visitors can only choose those that the program names, and never a hidden one. An empty value is refused, and so is a
  parameter that the report does not have, because in both cases a default could show everything.
- Choices can depend on what the program fixed, so that visitors choose only among their own. They do not see the value it fixed.
- The owner of the key is who runs the report. A program cannot say who the visitor is in `globals.username`, because the owner of
  a key could then see the data of others.
- Visitors see only the runs of their link, and no messages that name tables or servers.
- Only `/embed/…` can be put into a frame, and only by the website that the link names. That page is apart from the app, and
  uses no session. The secret is behind the `#` of the address, which browsers do not send, and the server keeps only a hash of it.

## Where it is decided

| What | Where |
| --- | --- |
| Level of a person in a folder | the SQL function `folder_access`, used by `need_folder` in `access.rs` |
| Whether a person may design with a connection | the SQL function `can_use_connection` |
| SQL, scripts, files and datasets in a report that is saved or previewed | `prepare` in `access.rs` |
| What a report may pass to those inside it | `trusted` in `access.rs` when it is saved, and `shelf.rs` when it runs |
| Who an AI tool works for | `owner` in `ai/access.rs`, for every request |
| Who a program works for, and which reports it can run | `Caller` in `keys.rs`, for every request |
| What a visitor of another website sees | `Visitor` in `links.rs`, for every request |
| Who may set a hidden parameter | `check_hidden` in `runs.rs`, whenever a published report runs or asks |
| What an AI can do | `ai/tools.rs`, which uses the same checks as the app |
| What a report knows about the person | `User::person` in `auth.rs`, read at the start of every run |

Rights are read from the database for every request, so changes take effect at once. Results that a person already has
stay under *My runs* until they expire. The tests `permissions`, `groups`
and `reports_know_who_runs_them` in `crates/reporter-server/tests/api.rs` cover them, and those in `keys.rs` next to it the API keys and links.

Designers who had *Edit* before *Manage* existed kept *Edit*. They cannot publish or delete until somebody gives them
*Manage*, because that also lets them invite others.

## Later, if needed

- Groups from single sign-on.
- A log of changes to access.
