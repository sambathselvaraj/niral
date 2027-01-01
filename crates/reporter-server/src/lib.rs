//! The web API: accounts, folders, connections, report versions and runs.

mod access;
mod ai;
pub mod auth;
pub mod config;
mod connections;
mod content;
mod copies;
pub mod crypto;
mod error;
mod groups;
mod import;
mod keys;
mod links;
mod load;
pub mod mail;
mod mail_settings;
pub mod microsoft;
mod programs;
pub mod runs;
pub mod schedules;
mod shelf;
pub mod sso;
mod sso_settings;
pub mod timing;
mod zoho;

pub use error::{ApiError, ApiResult};

use axum::extract::{DefaultBodyLimit, State};
use axum::http::{HeaderName, HeaderValue, header};
use axum::routing::{delete, get, post, put};
use axum::{Json, Router, middleware};
use config::Config;
use reporter_engine::text::Fonts;
use sqlx::PgPool;
use sqlx::postgres::PgPoolOptions;
use std::sync::Arc;
use tokio::sync::Semaphore;
use tower_http::services::{ServeDir, ServeFile};
use tower_http::set_header::SetResponseHeaderLayer;
use tower_http::trace::TraceLayer;

pub struct App {
    pub config: Config,
    pub db: PgPool,
    pub fonts: Fonts,
    /// One permit per report being rendered or loaded.
    workers: Arc<Semaphore>,
    /// Checking is quick, so it does not wait behind long reports.
    checking: Arc<Semaphore>,
    hashing: Semaphore,
    failures: auth::Failures,
    active: runs::Active,
    /// How many emails with their files may be under way at once.
    mailing: Semaphore,
    microsoft: Arc<microsoft::Tokens>,
    mail_pace: Arc<microsoft::Pace>,
    sso: sso::Providers,
    calls: ai::mcp::Calls,
    chats: ai::assistant::Chats,
}

impl App {
    /// Connects, updates the database schema and prepares the data folder.
    pub async fn new(config: Config) -> Result<Arc<Self>, String> {
        let provider = |settings| sso::Provider::new(settings, &config.public_url);
        let sso = sso::Providers::new(config.sso.clone().map(provider).transpose()?);
        let db = PgPoolOptions::new()
            .max_connections(10)
            .connect(&config.database_url)
            .await
            .map_err(|e| format!("cannot connect to the app database: {e}"))?;
        sqlx::migrate!()
            .run(&db)
            .await
            .map_err(|e| format!("cannot update the app database: {e}"))?;
        for folder in ["files", "output"] {
            let path = config.data_dir.join(folder);
            std::fs::create_dir_all(&path).map_err(|e| format!("{}: {e}", path.display()))?;
        }
        let mut fonts = Fonts::bundled();
        if let Some(dir) = &config.fonts_dir {
            add_fonts(&mut fonts, dir)?;
        }
        Ok(Arc::new(App {
            db,
            fonts,
            workers: Arc::new(Semaphore::new(config.workers)),
            checking: Arc::new(Semaphore::new(4)),
            hashing: Semaphore::new(4),
            failures: auth::Failures::default(),
            active: runs::Active::default(),
            mailing: Semaphore::new(4),
            microsoft: Arc::default(),
            mail_pace: Arc::default(),
            sso,
            calls: ai::mcp::Calls::default(),
            chats: ai::assistant::Chats::default(),
            config,
        }))
    }

    /// Runs cut off by a restart will never finish.
    pub async fn fail_interrupted_runs(&self) -> ApiResult<()> {
        let sql = "UPDATE runs SET status = 'failed', finished_at = now(),
            error = 'the server restarted' WHERE status IN ('queued', 'running')";
        sqlx::query(sql).execute(&self.db).await?;
        // Some people may have got it already, so it is not sent again.
        let sql = "UPDATE schedules SET last_status = 'failed',
            last_error = 'the server stopped while the report was being sent'
            WHERE last_status = 'running'";
        sqlx::query(sql).execute(&self.db).await?;
        copies::settle(self, None, "the server stopped before it was sent").await
    }
}

fn add_fonts(fonts: &mut Fonts, dir: &std::path::Path) -> Result<(), String> {
    let fail = |e: std::io::Error| format!("{}: {e}", dir.display());
    let mut paths: Vec<_> = std::fs::read_dir(dir)
        .map_err(fail)?
        .map(|entry| entry.map(|e| e.path()))
        .collect::<Result<_, _>>()
        .map_err(fail)?;
    paths.retain(|p| {
        matches!(
            p.extension().and_then(|e| e.to_str()),
            Some("ttf" | "otf" | "ttc" | "TTF" | "OTF")
        )
    });
    // The order decides which font fills in for missing characters.
    paths.sort();
    for path in paths {
        let data = std::fs::read(&path).map_err(fail)?;
        fonts.add(data).map_err(|e| format!("{}: {e}", path.display()))?;
    }
    Ok(())
}

async fn font_families(State(app): State<Arc<App>>, _: auth::User) -> Json<Vec<String>> {
    Json(app.fonts.families().map(str::to_owned).collect())
}

/// Scripts only from this site. Inline styles are how the designer positions components.
const CONTENT_POLICY: &str = "default-src 'self'; style-src 'self' 'unsafe-inline'; \
    img-src 'self' data: blob:; worker-src 'self' blob:; object-src 'none'; base-uri 'none'; \
    form-action 'self'; frame-ancestors 'none'";

const MAX_UPLOAD: usize = 50_000_000;
const MAX_BODY: usize = 10_000_000;
const SMALL_BODY: usize = 50_000;

pub fn router(app: Arc<App>) -> Router {
    let api = Router::new()
        .route("/health", get(|| async { "ok" }))
        .route("/session", post(auth::sign_in).delete(auth::sign_out))
        .route("/sso", get(sso::info))
        .route("/sso/start", get(sso::start))
        .route("/sso/link", post(sso::link))
        .route("/sso/callback", get(sso::callback))
        .route("/sso/settings", get(sso_settings::show).put(sso_settings::save))
        .route("/sso/settings/{provider}", delete(sso_settings::delete))
        .route("/me", get(auth::me))
        .route("/me/password", put(auth::change_password))
        .route("/fonts", get(font_families))
        .route("/users", get(auth::list_users).post(auth::create_user))
        .route("/users/{id}", put(auth::update_user))
        .route("/groups", get(groups::list).post(groups::create))
        .route("/groups/{id}", put(groups::update).delete(groups::delete))
        .route("/ai", get(ai::info))
        .route("/ai/settings", get(ai::settings::show).put(ai::settings::save))
        .route("/ai/chat", post(ai::assistant::chat))
        .route("/ai/access", get(ai::access::list))
        .route("/ai/access/{id}", delete(ai::access::end))
        .route("/ai/keys", post(ai::access::create_key))
        .route("/ai/request", get(ai::oauth::show).post(ai::oauth::decide))
        .route("/folders", get(content::folders).post(content::create_folder))
        .route(
            "/folders/{id}",
            get(content::folder_contents)
                .put(content::rename_folder)
                .delete(content::delete_folder),
        )
        .route("/folders/{id}/grants", get(content::folder_guests).post(content::invite))
        .route("/connections", get(connections::list).post(connections::create))
        .route("/connections/{id}", put(connections::update).delete(connections::delete))
        .route("/connections/{id}/test", post(connections::test))
        .route("/connections/{id}/tables", get(connections::tables))
        .route("/connections/{id}/table", get(connections::table))
        .route("/connections/{id}/grants", get(connections::grants).put(connections::set_grants))
        .route("/files", post(content::upload).layer(DefaultBodyLimit::max(MAX_UPLOAD)))
        .route("/files/{id}", get(content::download_file).delete(content::delete_file))
        .route("/datasets", post(content::create_dataset))
        .route(
            "/datasets/{id}",
            get(content::open_dataset).put(content::save_dataset).delete(content::delete_dataset),
        )
        .route("/datasets/{id}/parameters", get(content::dataset_parameters))
        .route("/reports", post(content::create_report))
        .route(
            "/reports/{id}",
            get(content::open_report).put(content::save_report).delete(content::delete_report),
        )
        .route("/reports/{id}/versions", get(content::report_versions))
        .route("/reports/{id}/published", put(content::publish_report))
        .route("/reports/{id}/prompts", get(runs::report_prompts).post(runs::report_prompts_for))
        .route("/reports/{id}/as-subreport", get(content::as_subreport))
        .route("/reports/{id}/outline", get(runs::report_outline))
        .route("/reports/{id}/runs", post(runs::run_report))
        .route("/reports/{id}/schedules", post(schedules::create))
        .route("/reports/{id}/datasets", get(copies::datasets))
        .route("/reports/{id}/copies", post(copies::preview))
        .route("/reports/{id}/copies/test", post(copies::test))
        .route("/schedules", get(schedules::list))
        .route("/schedules/{id}", put(schedules::update).delete(schedules::delete))
        .route("/schedules/{id}/enabled", put(schedules::set_enabled))
        .route("/schedules/{id}/send", post(schedules::send_now))
        .route("/schedules/{id}/deliveries", get(copies::deliveries))
        .route("/schedules/{id}/retry", post(copies::retry))
        .route("/schedules/{id}/stop", post(copies::stop))
        .route("/keys", get(keys::list).post(keys::create))
        .route("/keys/{id}", delete(keys::end))
        .route("/mail", get(schedules::mail_info))
        .route("/mail/settings", get(mail_settings::show).put(mail_settings::save))
        .route("/draft/check", post(runs::check))
        .route("/draft/prompts", post(runs::preview_prompts))
        .route("/draft/outline", post(runs::preview_outline))
        .route("/draft/data", post(runs::sample_data))
        .route("/draft/runs", post(runs::preview))
        .route("/draft/script", post(runs::script))
        .route("/draft/design", post(runs::design))
        .route("/draft/import", post(import::import))
        .route("/embed", get(links::show))
        .route("/embed/prompts", post(links::prompts))
        .route("/embed/runs", post(links::run))
        .route("/embed/runs/{id}", get(links::status))
        .route("/embed/runs/{id}/cancel", post(links::cancel))
        .route("/embed/runs/{id}/file", get(links::file))
        .route("/runs", get(runs::list))
        .route("/runs/{id}", get(runs::status))
        .route("/runs/{id}/cancel", post(runs::cancel))
        .route("/runs/{id}/file", get(runs::file))
        .route("/{*rest}", delete(not_found).get(not_found).post(not_found).put(not_found))
        .layer(DefaultBodyLimit::max(MAX_BODY))
        .layer(middleware::from_fn_with_state(app.clone(), auth::check_origin));

    // For programs and not for browsers, so these do not need to come from our own page.
    let outside = Router::new()
        .route("/embed/{id}", get(links::page))
        .route("/mcp", post(ai::mcp::serve))
        .route("/.well-known/oauth-protected-resource", get(ai::mcp::resource))
        .route("/.well-known/oauth-protected-resource/mcp", get(ai::mcp::resource))
        .route("/.well-known/oauth-authorization-server", get(ai::oauth::metadata))
        .route(
            "/oauth/register",
            post(ai::oauth::register).layer(DefaultBodyLimit::max(SMALL_BODY)),
        )
        .route("/oauth/token", post(ai::oauth::token).layer(DefaultBodyLimit::max(SMALL_BODY)))
        .route("/oauth/revoke", post(ai::oauth::revoke).layer(DefaultBodyLimit::max(SMALL_BODY)))
        // Programs look for more than there is, and must not get the start page.
        .route("/.well-known/{*rest}", get(not_found))
        .route("/oauth/{*rest}", get(not_found).post(not_found))
        .layer(DefaultBodyLimit::max(MAX_BODY));

    let mut router =
        Router::new().nest("/api", api).nest("/api/v1", programs::router()).merge(outside);
    if let Some(dir) = &app.config.web_dir {
        // Unknown paths get the app itself, which has its own routes.
        let index = ServeFile::new(dir.join("index.html"));
        router = router.route_service("/oauth/authorize", index.clone());
        router = router.fallback_service(ServeDir::new(dir).fallback(index));
    }
    let set = |name: HeaderName, value: &'static str| {
        SetResponseHeaderLayer::overriding(name, HeaderValue::from_static(value))
    };
    router
        // The page for other websites has its own.
        .layer(SetResponseHeaderLayer::if_not_present(
            header::CONTENT_SECURITY_POLICY,
            HeaderValue::from_static(CONTENT_POLICY),
        ))
        .layer(set(header::X_CONTENT_TYPE_OPTIONS, "nosniff"))
        .layer(set(header::REFERRER_POLICY, "same-origin"))
        // Browsers would otherwise guess, and could keep an old start page after an upgrade.
        .layer(SetResponseHeaderLayer::if_not_present(
            header::CACHE_CONTROL,
            HeaderValue::from_static("no-cache"),
        ))
        .layer(TraceLayer::new_for_http())
        .with_state(app)
}

async fn not_found() -> ApiError {
    ApiError::NotFound
}

/// Writes TypeScript types for the report definition and the API.
#[cfg(feature = "types")]
pub fn export_types(dir: &str) -> Result<(), ts_rs::ExportError> {
    use ts_rs::TS;
    let config = ts_rs::Config::new().with_out_dir(dir).with_large_int("number");
    reporter_engine::model::Report::export_all(&config)?;
    reporter_engine::Problem::export_all(&config)?;
    auth::User::export_all(&config)?;
    sso::SsoResult::export_all(&config)?;
    sso::SsoChoice::export_all(&config)?;
    sso_settings::SsoSettings::export_all(&config)?;
    connections::Listed::export_all(&config)?;
    reporter_data::browse::TableList::export_all(&config)?;
    reporter_data::browse::TableDetails::export_all(&config)?;
    content::Folder::export_all(&config)?;
    content::Guest::export_all(&config)?;
    ai::AiInfo::export_all(&config)?;
    ai::settings::AiSettings::export_all(&config)?;
    ai::assistant::AiEvent::export_all(&config)?;
    ai::access::AiAccess::export_all(&config)?;
    keys::ApiKey::export_all(&config)?;
    links::Embedded::export_all(&config)?;
    ai::oauth::AiRequest::export_all(&config)?;
    groups::UserGroup::export_all(&config)?;
    connections::ConnectionGrants::export_all(&config)?;
    content::Contents::export_all(&config)?;
    content::AsSubreport::export_all(&config)?;
    content::Opened::export_all(&config)?;
    content::Version::export_all(&config)?;
    load::Prompt::export_all(&config)?;
    runs::Sample::export_all(&config)?;
    runs::Run::export_all(&config)?;
    reporter_rdl::Imported::export_all(&config)?;
    schedules::MailInfo::export_all(&config)?;
    mail_settings::MailSettings::export_all(&config)?;
    copies::CopyList::export_all(&config)?;
    copies::Delivery::export_all(&config)?;
    schedules::Schedule::export_all(&config)
}
