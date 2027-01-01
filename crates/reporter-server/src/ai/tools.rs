//! What AI models can do with reports. Everything goes through the same functions, and so the
//! same permissions, as the web app.

use super::source::{self, Edit, Format};
use crate::App;
use crate::auth::User;
use crate::content::{self, NewReport, Publish, SaveReport, WhichVersion};
use crate::error::{ApiError, ApiResult};
use crate::load::Supplied;
use crate::{connections, runs};
use axum::Json;
use axum::extract::{Path, Query, State};
use reporter_data::browse::TableName;
use reporter_engine::model::Report;
use reporter_engine::{Problem, Warning, display::DisplayList};
use serde::Deserialize;
use serde::de::DeserializeOwned;
use serde_json::{Value, json};
use sqlx::types::Uuid;
use std::fmt::Write;
use std::sync::Arc;

/// How to write reports, for models.
pub const REFERENCE: &str = include_str!("reference.md");

/// Longer answers are cut off, because AI tools refuse them.
const LONGEST: usize = 60_000;
/// Models need an impression of the data, and not the data.
const SAMPLE_ROWS: usize = 20;

/// For whom a model works.
#[derive(Clone)]
pub struct Caller {
    pub user: User,
    /// Whether the model may see rows of data.
    pub rows: bool,
}

pub struct Tool {
    pub name: &'static str,
    pub title: &'static str,
    pub description: &'static str,
    /// The properties of its arguments, and which of them are needed.
    pub arguments: Value,
    pub needed: &'static [&'static str],
    pub effect: Effect,
}

#[derive(Clone, Copy, PartialEq)]
pub enum Effect {
    Reads,
    Changes,
    Deletes,
}

impl Tool {
    pub fn schema(&self) -> Value {
        json!({
            "type": "object", "properties": self.arguments, "required": self.needed,
            "additionalProperties": false
        })
    }
}

fn text(description: &str) -> Value {
    json!({"type": "string", "description": description})
}

fn edits() -> Value {
    json!({
        "type": "array",
        "description": "Replacements, made one after another. All of them are made, or none.",
        "items": {
            "type": "object",
            "properties": {
                "old_text": text("Text that is in the report exactly once. Copy it exactly, spaces included."),
                "new_text": text("What to put in its place. Empty removes it.")
            },
            "required": ["old_text", "new_text"],
            "additionalProperties": false
        }
    })
}

fn format() -> Value {
    json!({
        "type": "string", "enum": ["definition", "script"],
        "description": "\"definition\" is JSON, which people can go on with by drag and drop. \
            \"script\" is a program that makes the report, for loops, conditions, or several \
            tables for each customer; it turns drag and drop off, so use it only if asked for or needed."
    })
}

fn values() -> Value {
    json!({
        "type": "object", "additionalProperties": true,
        "description": "Values for the report's parameters by name. Others keep their default."
    })
}

/// For finding out what data there is.
pub fn looking() -> Vec<Tool> {
    let connection = || text("The id of a connection, from list_connections.");
    vec![
        Tool {
            name: "list_connections",
            title: "List connections",
            description: "Lists the databases that this person may use in reports, with their ids and kinds.",
            arguments: json!({}),
            needed: &[],
            effect: Effect::Reads,
        },
        Tool {
            name: "list_tables",
            title: "List tables",
            description: "Lists the tables and views of a database.",
            arguments: json!({
                "connection_id": connection(),
                "search": text("Only tables with this in their name.")
            }),
            needed: &["connection_id"],
            effect: Effect::Reads,
        },
        Tool {
            name: "describe_table",
            title: "Describe a table",
            description: "Shows the columns of a table with their types, and its foreign keys in both \
                directions. Look at every table before you use it, and do not guess names.",
            arguments: json!({
                "connection_id": connection(),
                "schema": text("The schema of the table, if list_tables shows one."),
                "table": text("The name of the table.")
            }),
            needed: &["connection_id", "table"],
            effect: Effect::Reads,
        },
        Tool {
            name: "get_report_parameters",
            title: "Get the parameters of a report",
            description: "Lists the parameters of a published report, for showing it inside another one.",
            arguments: json!({"report_id": text("The id of the report.")}),
            needed: &["report_id"],
            effect: Effect::Reads,
        },
    ]
}

/// For working on saved reports from outside.
pub fn remote() -> Vec<Tool> {
    let id = || text("The id of the report.");
    let base = || {
        json!({
            "type": "integer",
            "description": "The version that you read. Saving is refused if somebody saved a newer one."
        })
    };
    let content = || text("The whole definition or script.");
    let mut tools = vec![
        Tool {
            name: "get_report_reference",
            title: "Read how reports are written",
            description: "Explains the report format, expressions and scripts, with examples. Read it \
                before you create or change a report for the first time.",
            arguments: json!({}),
            needed: &[],
            effect: Effect::Reads,
        },
        Tool {
            name: "list_folders",
            title: "List folders",
            description: "Lists the folders this person can see. To create or change reports they need \
                the access \"edit\", and to publish or delete them \"manage\".",
            arguments: json!({}),
            needed: &[],
            effect: Effect::Reads,
        },
        Tool {
            name: "list_folder_contents",
            title: "List what is in a folder",
            description: "Lists the reports, uploaded files and shared datasets in a folder with their ids.",
            arguments: json!({"folder_id": text("The id of the folder.")}),
            needed: &["folder_id"],
            effect: Effect::Reads,
        },
    ];
    tools.extend(looking());
    tools.extend([
        Tool {
            name: "read_report",
            title: "Read a report",
            description: "Shows the text that makes a report: its definition, or its script if it has \
                one. Also gives the version, which is needed to change it.",
            arguments: json!({
                "report_id": id(),
                "version": {"type": "integer", "description": "An older version. The latest if absent."},
                "as_script": {
                    "type": "boolean",
                    "description": "Show the script that would make the same report as a definition."
                },
                "from_line": {"type": "integer", "description": "Where to go on reading a long report."}
            }),
            needed: &["report_id"],
            effect: Effect::Reads,
        },
        Tool {
            name: "create_report",
            title: "Create a report",
            description: "Creates a report in a folder. Others see it once it is published. Read \
                get_report_reference first.",
            arguments: json!({
                "folder_id": text("The id of a folder with the access \"edit\" or \"manage\"."),
                "name": text("The name of the report."),
                "format": format(),
                "content": content()
            }),
            needed: &["folder_id", "name", "format", "content"],
            effect: Effect::Changes,
        },
        Tool {
            name: "edit_report",
            title: "Change parts of a report",
            description: "Replaces parts of the text that read_report shows, and saves the result as a \
                new version. Prefer this to write_report for anything but a complete rewrite.",
            arguments: json!({
                "report_id": id(), "base_version": base(), "edits": edits(),
                "name": text("A new name for the report.")
            }),
            needed: &["report_id", "base_version", "edits"],
            effect: Effect::Changes,
        },
        Tool {
            name: "write_report",
            title: "Rewrite a report",
            description: "Replaces the whole text of a report and saves it as a new version. Also turns \
                a definition into a script, or the other way round.",
            arguments: json!({
                "report_id": id(), "base_version": base(), "format": format(), "content": content(),
                "name": text("A new name for the report.")
            }),
            needed: &["report_id", "base_version", "format", "content"],
            effect: Effect::Changes,
        },
        Tool {
            name: "get_sample_data",
            title: "Look at the data of a dataset",
            description: "Runs one dataset of a saved report. Shows its columns and, if an admin allows \
                it, the number of rows and the first ones.",
            arguments: json!({
                "report_id": id(),
                "dataset": text("The name of the dataset in the report."),
                "parameters": values()
            }),
            needed: &["report_id", "dataset"],
            effect: Effect::Reads,
        },
        Tool {
            name: "preview_report",
            title: "Preview a report",
            description: "Runs the latest version of a report and lists what is on a page and where. Do \
                this after every change, to find warnings, cut off text and things on top of each other.",
            arguments: json!({
                "report_id": id(), "parameters": values(),
                "page": {"type": "integer", "description": "The page to show. The first if absent."}
            }),
            needed: &["report_id"],
            effect: Effect::Reads,
        },
        Tool {
            name: "publish_report",
            title: "Publish a report",
            description: "Lets everybody with access to the folder run a version of the report. Needs the \
                access \"manage\". Only do this if the person asked for it.",
            arguments: json!({
                "report_id": id(),
                "version": {
                    "type": ["integer", "null"],
                    "description": "The version to publish. null withdraws the report."
                }
            }),
            needed: &["report_id", "version"],
            effect: Effect::Changes,
        },
        Tool {
            name: "delete_report",
            title: "Delete a report",
            description: "Deletes a report with all its versions and schedules. It cannot be undone. Needs \
                the access \"manage\". Only do this if the person asked to delete this report.",
            arguments: json!({"report_id": id()}),
            needed: &["report_id"],
            effect: Effect::Deletes,
        },
    ]);
    tools
}

/// For working on the report that is open in the designer.
pub fn drafting() -> Vec<Tool> {
    let mut tools = vec![Tool {
        name: "list_files_and_datasets",
        title: "List files, shared datasets and reports",
        description: "Lists the uploaded files, shared datasets and published reports in the folder of \
            this report, with their ids.",
        arguments: json!({}),
        needed: &[],
        effect: Effect::Reads,
    }];
    tools.extend(looking());
    tools.extend([
        Tool {
            name: "read_report",
            title: "Read the report",
            description: "Shows the report as it is now. Only needed if you lost track of it.",
            arguments: json!({
                "as_script": {
                    "type": "boolean",
                    "description": "Show the script that would make the same report as a definition."
                }
            }),
            needed: &[],
            effect: Effect::Reads,
        },
        Tool {
            name: "edit_report",
            title: "Change the report",
            description: "Replaces parts of the text of the report. Prefer this to write_report for \
                anything but a new report or a complete rewrite.",
            arguments: json!({"edits": edits()}),
            needed: &["edits"],
            effect: Effect::Changes,
        },
        Tool {
            name: "write_report",
            title: "Write the report",
            description: "Replaces the whole text of the report.",
            arguments: json!({
                "format": format(), "content": text("The whole definition or script.")
            }),
            needed: &["format", "content"],
            effect: Effect::Changes,
        },
        Tool {
            name: "get_sample_data",
            title: "Look at the data",
            description: "Runs one dataset of the report. Shows its columns and, if an admin allows it, \
                the number of rows and the first ones.",
            arguments: json!({
                "dataset": text("The name of the dataset in the report."), "parameters": values()
            }),
            needed: &["dataset"],
            effect: Effect::Reads,
        },
        Tool {
            name: "preview_report",
            title: "Preview the report",
            description: "Runs the report and lists what is on a page and where. Do this before you \
                finish, to find warnings, cut off text and things on top of each other.",
            arguments: json!({
                "parameters": values(),
                "page": {"type": "integer", "description": "The page to show. The first if absent."}
            }),
            needed: &[],
            effect: Effect::Reads,
        },
    ]);
    tools
}

pub fn read<T: DeserializeOwned>(arguments: Value) -> ApiResult<T> {
    let arguments = if arguments.is_null() { json!({}) } else { arguments };
    serde_json::from_value(arguments)
        .map_err(|e| ApiError::Invalid(format!("the arguments are not right: {e}")))
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Nothing {}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Tables {
    connection_id: Uuid,
    search: Option<String>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Table {
    connection_id: Uuid,
    schema: Option<String>,
    table: String,
}

/// Runs one of the tools in `looking`. `None` if it is another one.
pub async fn look(
    app: &Arc<App>,
    caller: &Caller,
    name: &str,
    arguments: Value,
) -> Option<ApiResult<String>> {
    let (app, user) = (app.clone(), caller.user.clone());
    let answer = async {
        match name {
            "list_connections" => {
                let Nothing {} = read(arguments)?;
                let Json(all) = connections::list(State(app), user).await?;
                let all = all.iter().map(connections::Listed::brief);
                Ok(json!(all.collect::<Vec<_>>()).to_string())
            }
            "list_tables" => {
                let Tables { connection_id, search } = read(arguments)?;
                let Json(mut list) =
                    connections::tables(State(app), user, Path(connection_id)).await?;
                let search = search.unwrap_or_default().to_lowercase();
                list.tables.retain(|t| t.name.to_lowercase().contains(&search));
                let lines = list.tables.iter().map(|t| match &t.schema {
                    Some(schema) => format!("{schema}.{}", t.name),
                    None => t.name.clone(),
                });
                let mut lines: Vec<String> = lines.collect();
                if lines.is_empty() {
                    lines.push("There are no such tables.".into());
                }
                if list.cut_off {
                    lines.push("The database has more tables than can be listed.".into());
                }
                Ok(lines.join("\n"))
            }
            "describe_table" => {
                let Table { connection_id, schema, table } = read(arguments)?;
                let table = Query(TableName { schema, name: table });
                let Json(details) =
                    connections::table(State(app), user, Path(connection_id), table).await?;
                Ok(json!(details).to_string())
            }
            "get_report_parameters" => {
                let Which { report_id } = read(arguments)?;
                let Json(found) = content::as_subreport(State(app), user, Path(report_id)).await?;
                Ok(json!(found).to_string())
            }
            _ => return Ok(None),
        }
        .map(Some)
    };
    answer.await.map(|text| text.map(cut)).transpose()
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct InFolder {
    folder_id: Uuid,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Read {
    report_id: Uuid,
    version: Option<i32>,
    #[serde(default)]
    as_script: bool,
    from_line: Option<usize>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Create {
    folder_id: Uuid,
    name: String,
    format: Format,
    content: String,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Change {
    report_id: Uuid,
    base_version: i32,
    edits: Vec<Edit>,
    name: Option<String>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Rewrite {
    report_id: Uuid,
    base_version: i32,
    format: Format,
    content: String,
    name: Option<String>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Sampled {
    dataset: String,
    #[serde(default)]
    parameters: Supplied,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Previewed {
    #[serde(default)]
    parameters: Supplied,
    page: Option<usize>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Publication {
    report_id: Uuid,
    version: Option<i32>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Which {
    report_id: Uuid,
}

/// Runs one of the tools in `remote`. `None` if there is no such tool.
pub async fn call(
    app: &Arc<App>,
    caller: &Caller,
    name: &str,
    arguments: Value,
) -> Option<ApiResult<String>> {
    if looking().iter().any(|t| t.name == name) {
        return look(app, caller, name, arguments).await;
    }
    if !remote().iter().any(|t| t.name == name) {
        return None;
    }
    Some(saved(app, caller, name, arguments).await)
}

async fn saved(app: &Arc<App>, caller: &Caller, name: &str, arguments: Value) -> ApiResult<String> {
    let (state, user) = (State(app.clone()), caller.user.clone());
    match name {
        "get_report_reference" => {
            let Nothing {} = read(arguments)?;
            let may = if user.writes_code() { "may" } else { "may not" };
            Ok(format!("{REFERENCE}\n## This person\n\nThey {may} write SQL and scripts.\n"))
        }
        "list_folders" => {
            let Nothing {} = read(arguments)?;
            let Json(folders) = content::folders(state, user).await?;
            Ok(cut(json!(folders).to_string()))
        }
        "list_folder_contents" => {
            let InFolder { folder_id } = read(arguments)?;
            let Json(contents) = content::folder_contents(state, user, Path(folder_id)).await?;
            Ok(cut(json!(contents).to_string()))
        }
        "read_report" => {
            let Read { report_id, version, as_script, from_line } = read(arguments)?;
            let which = Query(WhichVersion { version });
            let Json(report) = content::open_report(state, user, Path(report_id), which).await?;
            let (format, text) = source::show(&report.definition);
            let (format, text) = match as_script {
                true => (Format::Script, source::as_script(&report.definition)),
                false => (format, text),
            };
            let published = match report.published_version {
                Some(version) => format!("version {version} is published"),
                None => "not published".into(),
            };
            Ok(format!(
                "Name: {}\nVersion: {} (latest: {}; {published})\nFormat: {}\nIn the app: {}\n\n{}",
                report.definition.name,
                report.version,
                report.latest_version,
                format.name(),
                address(app, report_id),
                part(&text, from_line.unwrap_or(1))
            ))
        }
        "create_report" => {
            let Create { folder_id, name, format, content } = read(arguments)?;
            let definition = source::read(format, Some(&name), &content, None)?;
            let form = NewReport { folder_id, definition };
            let Json(id) = content::create_report(state, user, Json(form)).await?;
            let problems = problems(app, content::stored_report(app, id, 1).await?).await?;
            Ok(format!(
                "Created with the id {id}, as version 1.\nIn the app: {}\n{problems}",
                address(app, id)
            ))
        }
        "edit_report" => {
            let Change { report_id, base_version, edits, name } = read(arguments)?;
            let base = base(app, &user, report_id, base_version).await?;
            let (format, text) = source::show(&base);
            let text = source::edit(&text, &edits)?;
            let definition = source::read(format, name.as_deref(), &text, Some(&base))?;
            save(app, user, report_id, base_version, definition).await
        }
        "write_report" => {
            let Rewrite { report_id, base_version, format, content, name } = read(arguments)?;
            let base = base(app, &user, report_id, base_version).await?;
            let definition = source::read(format, name.as_deref(), &content, Some(&base))?;
            save(app, user, report_id, base_version, definition).await
        }
        "get_sample_data" => {
            let (Which { report_id }, rest) = split(arguments)?;
            let report = latest(app, &user, report_id).await?;
            sample(app, caller, report, read(rest)?).await
        }
        "preview_report" => {
            let (Which { report_id }, rest) = split(arguments)?;
            let report = latest(app, &user, report_id).await?;
            preview(app, caller, report, read(rest)?).await
        }
        "publish_report" => {
            let Publication { report_id, version } = read(arguments)?;
            content::publish_report(state, user, Path(report_id), Json(Publish { version }))
                .await?;
            Ok(match version {
                Some(version) => format!("Version {version} is published."),
                None => "The report is withdrawn.".into(),
            })
        }
        "delete_report" => {
            let Which { report_id } = read(arguments)?;
            content::delete_report(state, user, Path(report_id)).await?;
            Ok("The report is deleted.".into())
        }
        other => Err(ApiError::Internal(format!("the tool {other} is missing"))),
    }
}

/// The report, and the other arguments, which are the same for a report in the designer.
fn split(mut arguments: Value) -> ApiResult<(Which, Value)> {
    let id = arguments.as_object_mut().and_then(|a| a.remove("report_id"));
    Ok((read(json!({"report_id": id}))?, arguments))
}

fn address(app: &App, report: Uuid) -> String {
    format!("{}/design/{report}", app.config.public_url)
}

async fn base(app: &Arc<App>, user: &User, id: Uuid, version: i32) -> ApiResult<Report> {
    let which = Query(WhichVersion { version: Some(version) });
    let opened = content::open_report(State(app.clone()), user.clone(), Path(id), which).await?;
    if opened.latest_version != version {
        return Err(ApiError::Conflict(format!(
            "somebody saved version {} meanwhile; read the report again",
            opened.latest_version
        )));
    }
    Ok(opened.0.definition)
}

async fn latest(app: &Arc<App>, user: &User, id: Uuid) -> ApiResult<Report> {
    let which = Query(WhichVersion { version: None });
    let opened = content::open_report(State(app.clone()), user.clone(), Path(id), which).await?;
    Ok(opened.0.definition)
}

async fn save(
    app: &Arc<App>,
    user: User,
    id: Uuid,
    base_version: i32,
    definition: Report,
) -> ApiResult<String> {
    let form = Json(SaveReport { base_version, definition });
    let Json(version) = content::save_report(State(app.clone()), user, Path(id), form).await?;
    let problems = problems(app, content::stored_report(app, id, version).await?).await?;
    Ok(format!("Saved as version {version}.\n{problems}"))
}

/// What is still wrong with a report that can be saved.
pub async fn problems(app: &Arc<App>, report: Report) -> ApiResult<String> {
    let (shared, script) = (app.clone(), report.design.is_some());
    let found = runs::examine(app, move || reporter_engine::check(&report, &shared.fonts)).await?;
    if found.is_empty() {
        let more = if script { " Mistakes inside layout only show in a preview." } else { "" };
        return Ok(format!("No problems were found.{more}"));
    }
    Ok(format!("It cannot run or be published until these problems are fixed:\n{}", list(&found)))
}

fn list(problems: &[Problem]) -> String {
    let lines = problems.iter().take(50).map(|p| {
        let at = if p.component.is_empty() { "the report" } else { &p.component };
        let line = if p.line > 0 { format!(", line {}", p.line) } else { String::new() };
        format!("- {at}{line}: {}", p.message)
    });
    lines.collect::<Vec<_>>().join("\n")
}

/// What a model is told about a mistake.
pub fn explain(error: &ApiError) -> String {
    match error {
        ApiError::Problems(problems) => format!("The report has problems:\n{}", list(problems)),
        ApiError::Internal(message) => {
            tracing::error!("{message}");
            "something went wrong on the server".into()
        }
        other => other.to_string(),
    }
}

/// `report` must be one that this person may run.
pub async fn sample(
    app: &Arc<App>,
    caller: &Caller,
    report: Report,
    of: Sampled,
) -> ApiResult<String> {
    if !report.datasets.iter().any(|d| d.name == of.dataset) {
        return Err(ApiError::Invalid(format!("there is no dataset {:?}", of.dataset)));
    }
    let (app, user) = (app.clone(), &caller.user);
    if !caller.rows {
        let made = runs::columns(app, user, report, &of.dataset, of.parameters).await;
        let columns = json!({"columns": made.map_err(private)?});
        return Ok(cut(format!(
            "{columns}\nThese are the columns before a script of the dataset changes them. The rows \
             and their number are not shown, because an admin has not allowed it."
        )));
    }
    let mut sample = runs::sample(app, user, report, &of.dataset, of.parameters).await?;
    sample.rows.truncate(SAMPLE_ROWS);
    Ok(cut(json!(sample).to_string()))
}

/// Databases quote the data in some of their messages.
fn private(error: ApiError) -> ApiError {
    match error {
        ApiError::Invalid(_) => ApiError::Invalid(
            "the data could not be loaded. The message of the database is not shown here, because \
             it can contain data and an admin has not allowed that. The person can see it in the \
             designer, with \"Show the data\" in the dataset"
                .into(),
        ),
        other => other,
    }
}

/// `report` must be one that this person may run.
pub async fn preview(
    app: &Arc<App>,
    caller: &Caller,
    report: Report,
    of: Previewed,
) -> ApiResult<String> {
    let (app, user) = (app.clone(), &caller.user);
    let (list, warnings): (DisplayList, Vec<Warning>) = if caller.rows {
        runs::with_data(app, user, report, of.parameters, reporter_engine::layout).await?
    } else {
        runs::without_data(app, user, report, reporter_engine::outline_layout).await?
    };
    let pages = list.pages.len();
    let wanted = of.page.unwrap_or(1).clamp(1, pages.max(1));
    let mut answer = String::new();
    if !caller.rows {
        answer.push_str(
            "An admin has not allowed models to see data, so this shows the names of fields \
             instead, and one row for each group.\n",
        );
    }
    if warnings.is_empty() {
        answer.push_str("No warnings.\n");
    }
    for w in warnings.iter().take(50) {
        let _ = writeln!(answer, "Warning, {} times: {}: {}", w.count, w.component, w.message);
    }
    let size = |um: i64| um / 1000;
    let _ = writeln!(
        answer,
        "Page {wanted} of {pages}, {} x {} mm. Each line has x,y widthxheight in tenths of a \
         millimetre from the top left corner of the paper, and what is there.",
        size(list.width.0),
        size(list.height.0)
    );
    let page =
        DisplayList { pages: list.pages.into_iter().skip(wanted - 1).take(1).collect(), ..list };
    let shown = page.dump();
    answer.push_str(shown.split_once('\n').map_or("", |(_, rest)| rest));
    Ok(cut(answer))
}

/// The report in the designer, which a model works on without saving it.
pub struct Draft {
    pub report_id: Option<Uuid>,
    pub folder_id: Uuid,
    pub report: Report,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Show {
    #[serde(default)]
    as_script: bool,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Edits {
    edits: Vec<Edit>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Whole {
    format: Format,
    content: String,
}

/// Runs one of the tools in `drafting`.
pub async fn draft(
    app: &Arc<App>,
    caller: &Caller,
    draft: &mut Draft,
    name: &str,
    arguments: Value,
) -> ApiResult<String> {
    // The same rules as for a preview, which are the same as for a save.
    let approved = async |report| runs::approved(app, &caller.user, draft.report_id, report).await;
    let report = match name {
        "list_files_and_datasets" => {
            let Nothing {} = read(arguments)?;
            let folder = Path(draft.folder_id);
            let Json(contents) =
                content::folder_contents(State(app.clone()), caller.user.clone(), folder).await?;
            return Ok(cut(contents.material().to_string()));
        }
        "read_report" => {
            let Show { as_script } = read(arguments)?;
            return Ok(match as_script {
                true => source::as_script(&draft.report),
                false => source::show(&draft.report).1,
            });
        }
        "get_sample_data" => {
            let of = read(arguments)?;
            return sample(app, caller, approved(draft.report.clone()).await?, of).await;
        }
        "preview_report" => {
            let of = read(arguments)?;
            return preview(app, caller, approved(draft.report.clone()).await?, of).await;
        }
        "edit_report" => {
            let Edits { edits } = read(arguments)?;
            let (format, text) = source::show(&draft.report);
            source::read(format, None, &source::edit(&text, &edits)?, Some(&draft.report))?
        }
        "write_report" => {
            let Whole { format, content } = read(arguments)?;
            source::read(format, None, &content, Some(&draft.report))?
        }
        _ => {
            let looked = look(app, caller, name, arguments).await;
            return looked
                .unwrap_or_else(|| Err(ApiError::Invalid(format!("there is no tool {name}"))));
        }
    };
    let report = approved(report).await?;
    draft.report = report.clone();
    Ok(format!("The report is changed. {}", problems(app, report).await?))
}

fn cut(text: String) -> String {
    if text.len() <= LONGEST {
        return text;
    }
    let end = text.floor_char_boundary(LONGEST);
    format!("{}\n… The rest was too long.", &text[..end])
}

/// As many lines as fit, from a line that is counted from 1.
fn part(text: &str, from: usize) -> String {
    let from = from.max(1);
    let mut shown = String::new();
    for (i, line) in text.lines().enumerate().skip(from - 1) {
        if !shown.is_empty() && shown.len() + line.len() > LONGEST {
            let total = text.lines().count();
            let _ = write!(shown, "… Read on with from_line {}. There are {total} lines.", i + 1);
            break;
        }
        shown.push_str(line);
        shown.push('\n');
    }
    shown
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn long_texts_come_in_parts() {
        let line = "x".repeat(LONGEST / 3);
        let text = format!("1{line}\n2{line}\n3{line}\n4{line}\n");
        let first = part(&text, 1);
        assert!(
            first.ends_with("… Read on with from_line 3. There are 4 lines."),
            "{}",
            first.len()
        );
        assert!(part(&text, 3).starts_with('3') && !part(&text, 3).contains('…'));
        assert_eq!(part("a\nb\n", 9), "");
        assert!(cut("ä".repeat(LONGEST)).ends_with("too long."));
    }

    /// A model can only use what it is told about.
    #[test]
    fn the_reference_names_every_property() {
        let model = include_str!("../../../reporter-engine/src/model.rs");
        let fields = model.lines().filter_map(|line| {
            let name = line.strip_prefix("    pub ").or(line.trim().strip_prefix("pub "))?;
            let (name, _) = name.split_once(": ")?;
            (!name.contains(' ') && !name.contains('(')).then_some(name)
        });
        let missing: Vec<&str> = fields
            .map(|name| if name == "data_type" { "type" } else { name })
            // Properties whose parts are written in place of them, and the one that `script` is for.
            // `trusted` is written by the server.
            .filter(|name| !matches!(*name, "from" | "of" | "kind" | "design" | "trusted"))
            .filter(|name| !REFERENCE.contains(name))
            .collect();
        assert!(missing.is_empty(), "{missing:?}");
    }
}
