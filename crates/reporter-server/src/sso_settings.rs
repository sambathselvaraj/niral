//! Google, Microsoft and Zoho, which admins set up in the app. The client secret is stored
//! encrypted and never leaves the server again, except to the provider.

use crate::auth::User;
use crate::error::{ApiError, ApiResult};
use crate::sso::{Allow, GOOGLE, Provider, Settings, SsoProvider, callback_address};
use crate::{App, crypto};
use axum::Json;
use axum::extract::{Path, State};
use axum::http::StatusCode;
use serde::{Deserialize, Serialize};
use sqlx::types::{Json as Db, Uuid};
use std::sync::Arc;
use std::time::Duration;

/// The tenant of everyone's private Microsoft accounts.
const PRIVATE_ACCOUNTS: &str = "9188040d-6c67-4c5b-b112-36a304b66dad";

/// Where an organization's Zoho accounts are kept. Zoho runs these apart from each other.
#[cfg_attr(feature = "types", derive(ts_rs::TS))]
#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ZohoRegion {
    Us,
    Eu,
    In,
    Au,
    Jp,
    Ca,
    Sa,
    Uk,
}

impl ZohoRegion {
    fn issuer(self) -> &'static str {
        match self {
            ZohoRegion::Us => "https://accounts.zoho.com",
            ZohoRegion::Eu => "https://accounts.zoho.eu",
            ZohoRegion::In => "https://accounts.zoho.in",
            ZohoRegion::Au => "https://accounts.zoho.com.au",
            ZohoRegion::Jp => "https://accounts.zoho.jp",
            ZohoRegion::Ca => "https://accounts.zohocloud.ca",
            ZohoRegion::Sa => "https://accounts.zoho.sa",
            ZohoRegion::Uk => "https://accounts.zoho.uk",
        }
    }
}

/// Whose accounts may sign in. Every provider needs a limit, because anyone in the world can
/// have an account there. Admins never choose an address, so secrets only go to the provider.
#[cfg_attr(feature = "types", derive(ts_rs::TS))]
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(tag = "provider", rename_all = "snake_case")]
pub enum SsoOrganization {
    Google { domains: Vec<String> },
    Microsoft { tenant: String },
    Zoho { region: ZohoRegion, domains: Vec<String> },
}

impl SsoOrganization {
    fn provider(&self) -> SsoProvider {
        match self {
            SsoOrganization::Google { .. } => SsoProvider::Google,
            SsoOrganization::Microsoft { .. } => SsoProvider::Microsoft,
            SsoOrganization::Zoho { .. } => SsoProvider::Zoho,
        }
    }

    fn name(&self) -> &'static str {
        match self {
            SsoOrganization::Google { .. } => "Google",
            SsoOrganization::Microsoft { .. } => "Microsoft",
            SsoOrganization::Zoho { .. } => "Zoho",
        }
    }

    /// In one form, or why it cannot be used.
    fn checked(self) -> ApiResult<Self> {
        Ok(match self {
            SsoOrganization::Google { domains: list } => {
                SsoOrganization::Google { domains: domains(list)? }
            }
            SsoOrganization::Zoho { region, domains: list } => {
                SsoOrganization::Zoho { region, domains: domains(list)? }
            }
            SsoOrganization::Microsoft { tenant } => {
                // Names such as `common` would let in every Microsoft account there is.
                let tenant = Uuid::parse_str(tenant.trim())
                    .map_err(|_| {
                        ApiError::Invalid(
                            "the tenant ID looks like 00000000-0000-0000-0000-000000000000".into(),
                        )
                    })?
                    .to_string();
                if tenant == PRIVATE_ACCOUNTS {
                    return Err(ApiError::Invalid(
                        "this is the tenant of all private Microsoft accounts; use your own".into(),
                    ));
                }
                SsoOrganization::Microsoft { tenant }
            }
        })
    }

    fn issuer(&self) -> String {
        match self {
            SsoOrganization::Google { .. } => GOOGLE.into(),
            SsoOrganization::Microsoft { tenant } => {
                format!("https://login.microsoftonline.com/{tenant}/v2.0")
            }
            SsoOrganization::Zoho { region, .. } => region.issuer().into(),
        }
    }

    fn allow(&self) -> Allow {
        match self {
            SsoOrganization::Google { domains } => Allow::GoogleDomains(domains.clone()),
            // The tenant is part of the issuer.
            SsoOrganization::Microsoft { .. } => Allow::Everyone,
            SsoOrganization::Zoho { domains, .. } => Allow::ZohoDomains(domains.clone()),
        }
    }
}

fn domains(list: Vec<String>) -> ApiResult<Vec<String>> {
    let done = clean_domains(list)?;
    if done.is_empty() {
        return Err(ApiError::Invalid(
            "name your domain, or anyone with an account there could sign in".into(),
        ));
    }
    Ok(done)
}

/// In one form and without repeats, or what is wrong with them.
pub fn clean_domains(list: Vec<String>) -> ApiResult<Vec<String>> {
    let mut done = Vec::new();
    for domain in list {
        let domain = domain.trim().trim_start_matches('@').to_lowercase();
        if domain.is_empty() || done.contains(&domain) {
            continue;
        }
        let good =
            |part: &str| !part.is_empty() && part.chars().all(|c| c.is_alphanumeric() || c == '-');
        if domain.len() > 253 || !domain.contains('.') || !domain.split('.').all(good) {
            return Err(ApiError::Invalid(format!("{domain:?} is not a domain like example.com")));
        }
        done.push(domain);
    }
    if done.len() > 100 {
        return Err(ApiError::Invalid("these are too many domains".into()));
    }
    Ok(done)
}

#[derive(sqlx::FromRow)]
struct Row {
    enabled: bool,
    client_id: String,
    secret: Vec<u8>,
    settings: Db<SsoOrganization>,
    revision: Uuid,
}

impl Row {
    async fn find(app: &App, provider: SsoProvider) -> ApiResult<Option<Self>> {
        let sql = "SELECT enabled, client_id, secret, settings, revision FROM sso_providers
                   WHERE provider = $1";
        Ok(sqlx::query_as(sql).bind(provider).fetch_optional(&app.db).await?)
    }

    fn open(&self, app: &App) -> Result<String, String> {
        crypto::decrypt(&app.config.secret_key, &owner(self.settings.provider()), &self.secret)
    }
}

/// Ties an encrypted secret to its provider.
fn owner(provider: SsoProvider) -> Vec<u8> {
    format!("sso:{}", provider.code()).into_bytes()
}

fn make(
    app: &App,
    client_id: String,
    client_secret: String,
    organization: &SsoOrganization,
) -> Result<Provider, String> {
    let settings = Settings {
        issuer: app.config.sso_test_issuer.clone().unwrap_or_else(|| organization.issuer()),
        client_id,
        client_secret,
        name: organization.name().into(),
        allow: organization.allow(),
        ca_file: None,
        timeout: Duration::from_secs(10),
    };
    Provider::new(settings, &app.config.public_url)
}

/// A provider that is turned on, with the settings of this moment. What it said about itself
/// is kept until those change.
pub async fn provider(app: &App, wanted: SsoProvider) -> ApiResult<Arc<Provider>> {
    let row = Row::find(app, wanted).await?.filter(|r| r.enabled).ok_or(ApiError::NotFound)?;
    let mut ready = app.sso.ready.lock().await;
    if let Some((revision, provider)) = ready.get(&wanted)
        && *revision == row.revision
    {
        return Ok(provider.clone());
    }
    let secret = row.open(app).map_err(ApiError::Internal)?;
    let made = make(app, row.client_id, secret, &row.settings).map_err(ApiError::Internal)?;
    let made = Arc::new(made);
    ready.insert(wanted, (row.revision, made.clone()));
    Ok(made)
}

/// Which are turned on, for the sign-in page.
pub async fn enabled(app: &App) -> ApiResult<Vec<(SsoProvider, &'static str)>> {
    let sql = "SELECT settings FROM sso_providers WHERE enabled ORDER BY provider";
    let rows: Vec<Db<SsoOrganization>> = sqlx::query_scalar(sql).fetch_all(&app.db).await?;
    Ok(rows.into_iter().map(|Db(o)| (o.provider(), o.name())).collect())
}

#[cfg_attr(feature = "types", derive(ts_rs::TS))]
#[derive(Serialize)]
pub struct SsoEntry {
    enabled: bool,
    client_id: String,
    organization: SsoOrganization,
    /// The stored client secret cannot be read, because the key of the server was changed.
    secret_lost: bool,
}

/// Never includes a client secret.
#[cfg_attr(feature = "types", derive(ts_rs::TS))]
#[derive(Serialize)]
pub struct SsoSettings {
    /// Where the providers send people back to. It must be registered there.
    callback: String,
    providers: Vec<SsoEntry>,
    /// The name of a provider in the server's environment, which cannot be changed here.
    fixed: Option<String>,
}

pub async fn show(State(app): State<Arc<App>>, user: User) -> ApiResult<Json<SsoSettings>> {
    user.need_admin()?;
    let sql = "SELECT enabled, client_id, secret, settings, revision FROM sso_providers
               ORDER BY provider";
    let rows: Vec<Row> = sqlx::query_as(sql).fetch_all(&app.db).await?;
    let providers = rows.into_iter().map(|row| SsoEntry {
        secret_lost: row.open(&app).is_err(),
        enabled: row.enabled,
        client_id: row.client_id,
        organization: row.settings.0,
    });
    Ok(Json(SsoSettings {
        callback: callback_address(&app.config.public_url),
        providers: providers.collect(),
        fixed: app.sso.fixed.as_ref().map(|p| p.name().to_owned()),
    }))
}

#[derive(Deserialize)]
pub struct Form {
    enabled: bool,
    client_id: String,
    /// Absent keeps the stored one.
    client_secret: Option<String>,
    organization: SsoOrganization,
}

pub async fn save(
    State(app): State<Arc<App>>,
    user: User,
    Json(form): Json<Form>,
) -> ApiResult<StatusCode> {
    user.need_admin()?;
    let organization = form.organization.checked()?;
    let provider = organization.provider();
    let client_id = form.client_id.trim().to_owned();
    if client_id.is_empty() || client_id.len() > 500 || !client_id.is_ascii() {
        return Err(ApiError::Invalid("the client ID is missing or not valid".into()));
    }
    let old = Row::find(&app, provider).await?;
    let secret = match (form.client_secret.filter(|s| !s.trim().is_empty()), &old) {
        (Some(secret), _) if secret.len() > 5000 => {
            return Err(ApiError::Invalid("the client secret is too long".into()));
        }
        (Some(secret), _) => secret.trim().to_owned(),
        (None, None) => return Err(ApiError::Invalid("enter the client secret".into())),
        // Otherwise a stored secret could be sent to a place it was not entered for.
        (None, Some(old))
            if old.client_id != client_id || old.settings.issuer() != organization.issuer() =>
        {
            return Err(ApiError::Invalid(
                "enter the client secret again, because it belongs to the old settings".into(),
            ));
        }
        (None, Some(old)) => old.open(&app).map_err(ApiError::Invalid)?,
    };
    let sealed = crypto::encrypt(&app.config.secret_key, &owner(provider), &secret)
        .map_err(ApiError::Internal)?;
    let made = make(&app, client_id.clone(), secret, &organization).map_err(ApiError::Invalid)?;
    // A wrong tenant shows here, and not when the first person tries to sign in.
    if form.enabled && !made.answers().await {
        return Err(ApiError::Invalid(format!(
            "{} cannot be reached with these settings; check them, or save them turned off",
            organization.name()
        )));
    }
    // Only over what was read above, or this could bring back a secret that was just replaced.
    let sql = "INSERT INTO sso_providers AS p (provider, enabled, client_id, secret, settings)
        VALUES ($1, $2, $3, $4, $5)
        ON CONFLICT (provider) DO UPDATE SET enabled = excluded.enabled,
            client_id = excluded.client_id, secret = excluded.secret,
            settings = excluded.settings, revision = gen_random_uuid()
        WHERE p.revision = $6";
    let done = sqlx::query(sql)
        .bind(provider)
        .bind(form.enabled)
        .bind(client_id)
        .bind(sealed)
        .bind(Db(&organization))
        .bind(old.map(|o| o.revision))
        .execute(&app.db)
        .await?;
    if done.rows_affected() == 0 {
        return Err(ApiError::Conflict(
            "someone else changed these settings at the same time; load the page again".into(),
        ));
    }
    let state = if form.enabled { "on" } else { "off" };
    tracing::info!("{:?} saved sign-in with {}: {state}", user.username, organization.name());
    Ok(StatusCode::NO_CONTENT)
}

/// Also forgets the client secret. Accounts keep their identities, for when it is set up again.
pub async fn delete(
    State(app): State<Arc<App>>,
    user: User,
    Path(provider): Path<SsoProvider>,
) -> ApiResult<StatusCode> {
    user.need_admin()?;
    let sql = "DELETE FROM sso_providers WHERE provider = $1";
    if sqlx::query(sql).bind(provider).execute(&app.db).await?.rows_affected() == 0 {
        return Err(ApiError::NotFound);
    }
    app.sso.ready.lock().await.remove(&provider);
    tracing::info!("{:?} removed sign-in with {}", user.username, provider.code());
    Ok(StatusCode::NO_CONTENT)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn everyone_must_belong_somewhere() {
        let list = |all: &[&str]| domains(all.iter().map(|d| d.to_string()).collect());
        assert_eq!(list(&[" @Example.com", "example.com", ""]).unwrap(), ["example.com"]);
        for bad in [&[][..], &[" "], &["example"], &["a..b"], &["a b.com"], &["x@example.com"]] {
            assert!(list(bad).is_err(), "{bad:?}");
        }

        let tenant = |t: &str| SsoOrganization::Microsoft { tenant: t.into() }.checked();
        for bad in ["", "common", "organizations", "consumers", "contoso.com", "../common"] {
            assert!(tenant(bad).is_err(), "{bad}");
        }
        assert!(tenant(&PRIVATE_ACCOUNTS.to_uppercase()).is_err());
        assert_eq!(
            tenant(" 72F988BF-86F1-41AF-91AB-2D7CD011DB47 ").unwrap().issuer(),
            "https://login.microsoftonline.com/72f988bf-86f1-41af-91ab-2d7cd011db47/v2.0"
        );
    }
}
