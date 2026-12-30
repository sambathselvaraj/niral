//! Signing in through identity providers, with OpenID Connect. `sso_settings.rs` has those that
//! admins set up in the app. One more can come from the environment.

use crate::auth::{self, User};
use crate::error::{ApiError, ApiResult};
use crate::{App, access, crypto, sso_settings, zoho};
use axum::Json;
use axum::extract::{Query, State};
use axum::http::header::{LOCATION, SET_COOKIE};
use axum::http::{HeaderMap, HeaderName, StatusCode};
use axum::response::{AppendHeaders, IntoResponse, Response};
use base64::Engine;
use base64::engine::general_purpose::URL_SAFE_NO_PAD;
use chrono::Utc;
use openidconnect::core::*;
use openidconnect::{
    AdditionalClaims, AsyncHttpClient, AuthType, AuthorizationCode, ClaimsVerificationError,
    Client, ClientId, ClientSecret, CsrfToken, EmptyExtraTokenFields, EndpointMaybeSet,
    EndpointNotSet, EndpointSet, HttpRequest, HttpResponse, IdTokenFields, IssuerUrl, Nonce,
    OAuth2TokenResponse, PkceCodeChallenge, PkceCodeVerifier, RedirectUrl, RequestTokenError,
    Scope, SignatureVerificationError, StandardErrorResponse, StandardTokenResponse, TokenResponse,
};
use rustls::pki_types::CertificateDer;
use rustls::pki_types::pem::PemObject;
use serde::{Deserialize, Serialize};
use sqlx::types::Uuid;
use std::collections::HashMap;
use std::error::Error;
use std::path::{Path, PathBuf};
use std::pin::Pin;
use std::sync::Arc;
use std::time::{Duration, Instant};
use tokio::sync::Mutex;

const COOKIE_NAME: &str = "reporter_sso";
/// How long someone may take to sign in at the provider.
const FLOW_SECONDS: i32 = 600;
const MAX_ANSWER: usize = 1_000_000;
/// How long the provider's addresses and keys are kept.
const KEEP_METADATA: Duration = Duration::from_secs(3600);
/// After a failure, everyone who asks within this time is told so at once.
const KEEP_FAILURE: Duration = Duration::from_secs(5);
pub const GOOGLE: &str = "https://accounts.google.com";

#[cfg_attr(feature = "types", derive(ts_rs::TS))]
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize, sqlx::Type)]
#[serde(rename_all = "snake_case")]
#[sqlx(type_name = "text", rename_all = "snake_case")]
pub enum SsoProvider {
    Google,
    Microsoft,
    Zoho,
    /// The one from the environment.
    Fixed,
}

impl SsoProvider {
    pub fn code(self) -> &'static str {
        match self {
            SsoProvider::Google => "google",
            SsoProvider::Microsoft => "microsoft",
            SsoProvider::Zoho => "zoho",
            SsoProvider::Fixed => "fixed",
        }
    }
}

/// Whose accounts may sign in.
#[derive(Clone, Debug, PartialEq)]
pub enum Allow {
    /// Everyone the provider lets through.
    Everyone,
    /// Accounts of these Google Workspace domains.
    GoogleDomains(Vec<String>),
    /// Zoho accounts with a confirmed email address at these domains. Zoho does not tell which
    /// organization an account belongs to.
    ZohoDomains(Vec<String>),
}

#[derive(Clone)]
pub struct Settings {
    pub issuer: String,
    pub client_id: String,
    pub client_secret: String,
    /// What people call the provider.
    pub name: String,
    pub allow: Allow,
    /// Trusted besides the usual authorities, for a provider with its own.
    pub ca_file: Option<PathBuf>,
    /// The longest wait for one answer of the provider.
    pub timeout: Duration,
}

impl Settings {
    /// Nothing without `REPORTER_OIDC_ISSUER`.
    pub fn from_env(get: impl Fn(&str) -> Option<String>) -> Result<Option<Self>, String> {
        let need = |name: &str| get(name).ok_or_else(|| format!("{name} is not set"));
        let Some(issuer) = get("REPORTER_OIDC_ISSUER") else {
            // Half a setup is a mistake, and not a wish to go without.
            return match get("REPORTER_OIDC_CLIENT_ID").or(get("REPORTER_OIDC_CLIENT_SECRET")) {
                Some(_) => Err("REPORTER_OIDC_ISSUER is not set".into()),
                None => Ok(None),
            };
        };
        let google_domains: Vec<_> = get("REPORTER_OIDC_GOOGLE_DOMAINS")
            .unwrap_or_default()
            .split(',')
            .map(|d| d.trim().to_lowercase())
            .filter(|d| !d.is_empty())
            .collect();
        Ok(Some(Settings {
            issuer,
            client_id: need("REPORTER_OIDC_CLIENT_ID")?,
            client_secret: need("REPORTER_OIDC_CLIENT_SECRET")?,
            name: get("REPORTER_OIDC_NAME").unwrap_or_else(|| "single sign-on".into()),
            allow: if google_domains.is_empty() {
                Allow::Everyone
            } else {
                Allow::GoogleDomains(google_domains)
            },
            ca_file: get("REPORTER_OIDC_CA_FILE").map(Into::into),
            timeout: Duration::from_secs(10),
        }))
    }
}

/// How an attempt ended. The web app has the words for it.
#[cfg_attr(feature = "types", derive(ts_rs::TS))]
#[cfg_attr(feature = "types", ts(rename_all = "snake_case"))]
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SsoResult {
    Linked,
    /// The attempt took too long, or did not start in this browser.
    Expired,
    /// The provider said no, or the person cancelled.
    Denied,
    Unavailable,
    Failed,
    WrongDomain,
    /// Someone else here has this username.
    NameTaken,
    /// The identity belongs to another account here.
    InUse,
    TurnedOff,
}

impl SsoResult {
    fn code(self) -> &'static str {
        match self {
            SsoResult::Linked => "linked",
            SsoResult::Expired => "expired",
            SsoResult::Denied => "denied",
            SsoResult::Unavailable => "unavailable",
            SsoResult::Failed => "failed",
            SsoResult::WrongDomain => "wrong_domain",
            SsoResult::NameTaken => "name_taken",
            SsoResult::InUse => "in_use",
            SsoResult::TurnedOff => "turned_off",
        }
    }
}

impl<E: Into<ApiError>> From<E> for SsoResult {
    fn from(error: E) -> Self {
        tracing::error!("single sign-on: {}", error.into());
        SsoResult::Failed
    }
}

#[derive(Debug, Serialize, Deserialize)]
struct GoogleClaims {
    /// The Workspace domain an account belongs to. Private Google accounts have none.
    hd: Option<String>,
}
impl AdditionalClaims for GoogleClaims {}

type OidcClient = Client<
    GoogleClaims,
    CoreAuthDisplay,
    CoreGenderClaim,
    CoreJweContentEncryptionAlgorithm,
    CoreJsonWebKey,
    CoreAuthPrompt,
    StandardErrorResponse<CoreErrorResponseType>,
    StandardTokenResponse<
        IdTokenFields<
            GoogleClaims,
            EmptyExtraTokenFields,
            CoreGenderClaim,
            CoreJweContentEncryptionAlgorithm,
            CoreJwsSigningAlgorithm,
        >,
        CoreTokenType,
    >,
    CoreTokenIntrospectionResponse,
    CoreRevocableToken,
    CoreRevocationErrorResponse,
    EndpointSet,
    EndpointNotSet,
    EndpointNotSet,
    EndpointNotSet,
    EndpointMaybeSet,
    EndpointMaybeSet,
>;

pub struct Provider {
    settings: Settings,
    issuer: IssuerUrl,
    redirect: RedirectUrl,
    http: Http,
    /// What the provider last said about itself, or nothing when that failed.
    metadata: Mutex<Option<(Instant, Option<CoreProviderMetadata>)>>,
}

impl Provider {
    /// Does not contact the provider: when it is down, passwords must go on working.
    pub fn new(settings: Settings, public_url: &str) -> Result<Self, String> {
        let issuer = IssuerUrl::new(settings.issuer.clone())
            .map_err(|_| "REPORTER_OIDC_ISSUER must look like https://login.example.com")?;
        let local = matches!(issuer.url().host_str(), Some("localhost" | "127.0.0.1" | "[::1]"));
        let secure = issuer.url().scheme() == "https";
        if !secure && !(local && issuer.url().scheme() == "http") {
            return Err("REPORTER_OIDC_ISSUER must start with https://".into());
        }
        if settings.issuer.trim_end_matches('/') == GOOGLE && settings.allow == Allow::Everyone {
            return Err("set REPORTER_OIDC_GOOGLE_DOMAINS to your Workspace domain, or anyone \
                        with a Google account could sign in"
                .into());
        }
        let redirect = RedirectUrl::new(callback_address(public_url))
            .map_err(|_| "REPORTER_PUBLIC_URL is not a web address")?;
        let http = Http::new(&settings, secure)?;
        Ok(Provider { settings, issuer, redirect, http, metadata: Mutex::default() })
    }

    pub fn name(&self) -> &str {
        &self.settings.name
    }

    /// Whether it can be reached, and is who it should be.
    pub async fn answers(&self) -> bool {
        self.metadata(true).await.is_ok()
    }

    async fn metadata(&self, fresh: bool) -> Result<CoreProviderMetadata, SsoResult> {
        // Held while asking, so that many people at once ask the provider only once.
        let mut kept = self.metadata.lock().await;
        match kept.as_ref() {
            Some((at, Some(metadata))) if !fresh && at.elapsed() < KEEP_METADATA => {
                return Ok(metadata.clone());
            }
            Some((at, None)) if at.elapsed() < KEEP_FAILURE => return Err(SsoResult::Unavailable),
            _ => {}
        }
        let answer = CoreProviderMetadata::discover_async(self.issuer.clone(), &self.http).await;
        let metadata = answer
            .inspect_err(|e| {
                tracing::error!("the sign-in provider cannot be used: {:?}", reasons(e));
            })
            .ok();
        kept.insert((Instant::now(), metadata)).1.clone().ok_or(SsoResult::Unavailable)
    }

    async fn client(&self, fresh: bool) -> Result<OidcClient, SsoResult> {
        let metadata = self.metadata(fresh).await?;
        let methods = metadata.token_endpoint_auth_methods_supported();
        let only_post = methods.is_some_and(|all| {
            all.contains(&CoreClientAuthMethod::ClientSecretPost)
                && !all.contains(&CoreClientAuthMethod::ClientSecretBasic)
        });
        let auth_type = if only_post { AuthType::RequestBody } else { AuthType::BasicAuth };
        let id = ClientId::new(self.settings.client_id.clone());
        let secret = ClientSecret::new(self.settings.client_secret.clone());
        Ok(Client::from_provider_metadata(metadata, id, Some(secret))
            .set_auth_type(auth_type)
            .set_redirect_uri(self.redirect.clone()))
    }

    /// Exchanges the code for a signed statement of who signed in, and checks it.
    async fn identify(&self, flow: &Flow, code: String) -> Result<Identity, SsoResult> {
        if let Allow::ZohoDomains(domains) = &self.settings.allow {
            return self.identify_at_zoho(domains, flow, code).await;
        }
        let mut client = self.client(false).await?;
        let request = client.exchange_code(AuthorizationCode::new(code)).map_err(refused)?;
        let answer = request
            .set_pkce_verifier(PkceCodeVerifier::new(flow.verifier.clone()))
            .request_async(&self.http)
            .await
            .map_err(|e| match e {
                RequestTokenError::Request(e) => {
                    tracing::error!("the sign-in provider cannot be reached: {e}");
                    SsoResult::Unavailable
                }
                // Without its cause, which could quote from the secret answer.
                e => refused(e),
            })?;
        let id_token = answer.id_token().ok_or_else(|| refused("there is no ID token"))?;
        let nonce = Nonce::new(flow.nonce.clone());
        let mut claims = id_token.claims(&client.id_token_verifier(), &nonce);
        if let Err(ClaimsVerificationError::SignatureVerification(
            SignatureVerificationError::NoMatchingKey,
        )) = claims
        {
            // Providers change their keys now and then.
            client = self.client(true).await?;
            claims = id_token.claims(&client.id_token_verifier(), &nonce);
        }
        let claims = claims.map_err(|e| refused(reasons(&e)))?;

        // An email address proves nothing here: private Google accounts can have any.
        if let Allow::GoogleDomains(allowed) = &self.settings.allow {
            let domain = claims.additional_claims().hd.as_ref().map(|d| d.to_lowercase());
            if !domain.is_some_and(|d| allowed.contains(&d)) {
                return Err(SsoResult::WrongDomain);
            }
        }

        let mut username = claims.preferred_username().map(|n| n.to_string());
        username = username.or(claims.email().map(|e| e.to_string()));
        let mut name = claims.name().and_then(|n| n.get(None)).map(|n| n.to_string());
        // Some providers keep the ID token short and tell the rest separately.
        if username.is_none() {
            let subject = claims.subject().clone();
            let more: CoreUserInfoClaims = client
                .user_info(answer.access_token().clone(), Some(subject))
                .map_err(|_| refused("the provider tells neither a username nor an email address"))?
                .request_async(&self.http)
                .await
                .map_err(refused)?;
            username = more.preferred_username().map(|n| n.to_string());
            username = username.or(more.email().map(|e| e.to_string()));
            name = name.or(more.name().and_then(|n| n.get(None)).map(|n| n.to_string()));
        }
        Ok(Identity {
            issuer: claims.issuer().to_string(),
            subject: claims.subject().to_string(),
            username: username.unwrap_or_default(),
            name: name.unwrap_or_default(),
        })
    }

    async fn identify_at_zoho(
        &self,
        domains: &[String],
        flow: &Flow,
        code: String,
    ) -> Result<Identity, SsoResult> {
        let mut metadata = self.metadata(false).await?;
        let address = metadata.token_endpoint().ok_or_else(|| refused("no token endpoint"))?;
        let client = (self.settings.client_id.as_str(), self.settings.client_secret.as_str());
        let request =
            zoho::token_request(address.as_str(), client, &self.redirect, &code, &flow.verifier)
                .map_err(refused)?;
        let answer = self.http.send(request).await.map_err(|e| {
            tracing::error!("the sign-in provider cannot be reached: {e}");
            SsoResult::Unavailable
        })?;
        // Without the cause, which could quote from the secret answer.
        let status = answer.status();
        let answer: zoho::Answer = serde_json::from_slice(answer.body())
            .map_err(|_| refused(format!("Zoho answered {status}, and not as expected")))?;
        let token = answer.id_token.ok_or_else(|| {
            let error = answer.error.unwrap_or_else(|| "there is no ID token".into());
            refused(format!("Zoho answered {status}: {error}"))
        })?;
        let look = |metadata: &CoreProviderMetadata| {
            let expected = zoho::Expected {
                issuer: &self.settings.issuer,
                client_id: &self.settings.client_id,
                nonce: &flow.nonce,
                now: Utc::now().timestamp(),
            };
            zoho::check(&token, metadata.jwks(), expected)
        };
        let mut person = look(&metadata);
        if person == Err(zoho::Refusal::UnknownKey) {
            // Providers change their keys now and then.
            metadata = self.metadata(true).await?;
            person = look(&metadata);
        }
        let person = person.map_err(|e| match e {
            zoho::Refusal::UnknownKey => refused("the ID token is signed with an unknown key"),
            zoho::Refusal::Because(reason) => refused(reason),
        })?;
        let domain = person.email.rsplit_once('@').map(|(_, d)| d.to_lowercase());
        if !domain.is_some_and(|d| domains.contains(&d)) {
            return Err(SsoResult::WrongDomain);
        }
        Ok(Identity {
            // In one form, whichever the token has.
            issuer: self.settings.issuer.clone(),
            subject: person.subject,
            name: person.name.unwrap_or_default(),
            username: person.email,
        })
    }
}

pub fn callback_address(public_url: &str) -> String {
    format!("{public_url}/api/sso/callback")
}

/// Everyone who can say who somebody is.
pub struct Providers {
    pub fixed: Option<Arc<Provider>>,
    /// Those set up in the app, each with the revision of its settings.
    pub ready: Mutex<HashMap<SsoProvider, (Uuid, Arc<Provider>)>>,
}

impl Providers {
    pub fn new(fixed: Option<Provider>) -> Self {
        Providers { fixed: fixed.map(Arc::new), ready: Mutex::default() }
    }
}

async fn provider(app: &App, wanted: SsoProvider) -> Result<Arc<Provider>, SsoResult> {
    let found = match wanted {
        SsoProvider::Fixed => app.sso.fixed.clone().ok_or(ApiError::NotFound),
        _ => sso_settings::provider(app, wanted).await,
    };
    found.map_err(|e| {
        tracing::warn!("sign-in with {} cannot be used: {e}", wanted.code());
        SsoResult::Unavailable
    })
}

/// Notes the reason for the admin. The person only learns that it did not work. Quoted,
/// because part of it can come from outside.
fn refused(reason: impl std::fmt::Display) -> SsoResult {
    let reason: String = reason.to_string().chars().take(500).collect();
    tracing::warn!("single sign-on was refused: {reason:?}");
    SsoResult::Failed
}

pub fn reasons(error: &dyn Error) -> String {
    let mut text = error.to_string();
    let mut next = error.source();
    while let Some(e) = next {
        text.push_str(": ");
        text.push_str(&e.to_string());
        next = e.source();
    }
    text
}

struct Http(reqwest::Client);

#[derive(Debug, thiserror::Error)]
#[error("{0}")]
struct HttpError(String);

/// What encrypted connections to other servers use. `ca_file` has certificates to trust besides
/// the usual ones.
pub fn tls(ca_file: Option<&Path>) -> Result<rustls::ClientConfig, String> {
    let mut roots = rustls::RootCertStore::empty();
    roots.extend(webpki_roots::TLS_SERVER_ROOTS.iter().cloned());
    if let Some(path) = ca_file {
        let fail = |e: &dyn std::fmt::Display| format!("{}: {e}", path.display());
        let mut found = false;
        for certificate in CertificateDer::pem_file_iter(path).map_err(|e| fail(&e))? {
            roots.add(certificate.map_err(|e| fail(&e))?).map_err(|e| fail(&e))?;
            found = true;
        }
        if !found {
            return Err(fail(&"there is no certificate in this file"));
        }
    }
    // Named, because the program holds two crypto libraries and rustls would not choose.
    let crypto = Arc::new(rustls::crypto::aws_lc_rs::default_provider());
    Ok(rustls::ClientConfig::builder_with_provider(crypto)
        .with_safe_default_protocol_versions()
        .map_err(|e| e.to_string())?
        .with_root_certificates(roots)
        .with_no_client_auth())
}

impl Http {
    fn new(settings: &Settings, https_only: bool) -> Result<Self, String> {
        let client = reqwest::Client::builder()
            .tls_backend_preconfigured(tls(settings.ca_file.as_deref())?)
            .https_only(https_only)
            // A redirect could take the client secret somewhere else.
            .redirect(reqwest::redirect::Policy::none())
            .timeout(settings.timeout)
            .build()
            .map_err(|e| reasons(&e))?;
        Ok(Http(client))
    }

    async fn send(&self, request: HttpRequest) -> Result<HttpResponse, HttpError> {
        let fail = |e: reqwest::Error| HttpError(reasons(&e));
        let request = request.try_into().map_err(fail)?;
        let mut answer = self.0.execute(request).await.map_err(fail)?;
        let mut body = Vec::new();
        while let Some(chunk) = answer.chunk().await.map_err(fail)? {
            body.extend_from_slice(&chunk);
            if body.len() > MAX_ANSWER {
                return Err(HttpError("the answer is too long".into()));
            }
        }
        let mut response = HttpResponse::new(body);
        *response.status_mut() = answer.status();
        *response.headers_mut() = std::mem::take(answer.headers_mut());
        Ok(response)
    }
}

impl<'c> AsyncHttpClient<'c> for Http {
    type Error = HttpError;
    type Future = Pin<Box<dyn Future<Output = Result<HttpResponse, HttpError>> + Send + 'c>>;

    fn call(&'c self, request: HttpRequest) -> Self::Future {
        Box::pin(self.send(request))
    }
}

struct Identity {
    issuer: String,
    subject: String,
    username: String,
    name: String,
}

/// What must be remembered while someone is at the provider. Their browser keeps it, encrypted,
/// so that strangers cannot fill the database and a callback only works where it started.
#[derive(Serialize, Deserialize)]
struct Flow {
    /// Who must answer. Never taken from the address, where anyone could change it.
    provider: SsoProvider,
    state: String,
    nonce: String,
    verifier: String,
    /// The account to add the identity to, instead of signing in.
    link: Option<Uuid>,
    to: String,
    until: i64,
}

type Header = (HeaderName, String);

fn flow_cookie(app: &App, value: &str, seconds: i32) -> Header {
    let secure = if app.config.secure_cookies() { "; Secure" } else { "" };
    // Not Strict, because the way back starts at another site.
    let rules = format!("Path=/api/sso; HttpOnly; SameSite=Lax; Max-Age={seconds}{secure}");
    (SET_COOKIE, format!("{COOKIE_NAME}={value}; {rules}"))
}

fn open_flow(app: &App, headers: &HeaderMap) -> Option<Flow> {
    let sealed = URL_SAFE_NO_PAD.decode(auth::cookie(headers, COOKIE_NAME)?).ok()?;
    let text = crypto::decrypt(&app.config.secret_key, COOKIE_NAME.as_bytes(), &sealed).ok()?;
    let flow: Flow = serde_json::from_str(&text).ok()?;
    (flow.until > Utc::now().timestamp()).then_some(flow)
}

/// Where to send the browser, and the cookie it needs for the way back.
async fn begin(
    app: &App,
    wanted: SsoProvider,
    link: Option<Uuid>,
    to: String,
) -> Result<(String, Header), SsoResult> {
    let client = provider(app, wanted).await?.client(false).await?;
    let (challenge, verifier) = PkceCodeChallenge::new_random_sha256();
    let (url, state, nonce) = client
        .authorize_url(
            CoreAuthenticationFlow::AuthorizationCode,
            CsrfToken::new_random,
            Nonce::new_random,
        )
        .add_scope(Scope::new("profile".into()))
        .add_scope(Scope::new("email".into()))
        .set_pkce_challenge(challenge)
        .url();
    let flow = Flow {
        provider: wanted,
        state: state.into_secret(),
        nonce: nonce.secret().clone(),
        verifier: verifier.into_secret(),
        link,
        to,
        until: Utc::now().timestamp() + i64::from(FLOW_SECONDS),
    };
    let text = serde_json::to_string(&flow).map_err(|e| ApiError::Internal(e.to_string()))?;
    let sealed = crypto::encrypt(&app.config.secret_key, COOKIE_NAME.as_bytes(), &text)
        .map_err(ApiError::Internal)?;
    Ok((url.into(), flow_cookie(app, &URL_SAFE_NO_PAD.encode(sealed), FLOW_SECONDS)))
}

/// A page of this app, and never another site.
fn local_page(to: Option<String>) -> String {
    to.filter(|t| {
        t.starts_with('/')
            && !t.starts_with("//")
            && t.len() <= 2000
            // Browsers read a backslash as a slash, and skip tabs and line breaks.
            && t.chars().all(|c| c.is_ascii_graphic() && c != '\\')
    })
    .unwrap_or_else(|| "/".into())
}

fn redirect(to: String, cookies: Vec<Header>) -> Response {
    (StatusCode::SEE_OTHER, [(LOCATION, to)], AppendHeaders(cookies)).into_response()
}

fn show(result: SsoResult) -> String {
    format!("/?sso={}", result.code())
}

/// One way to sign in.
#[cfg_attr(feature = "types", derive(ts_rs::TS))]
#[derive(Serialize)]
pub struct SsoChoice {
    provider: SsoProvider,
    name: String,
}

/// Only those that are turned on. For the sign-in page.
pub async fn info(State(app): State<Arc<App>>) -> ApiResult<Json<Vec<SsoChoice>>> {
    let own = sso_settings::enabled(&app).await?;
    let own = own.into_iter().map(|(p, name)| SsoChoice { provider: p, name: name.into() });
    let fixed = app.sso.fixed.iter();
    let fixed =
        fixed.map(|p| SsoChoice { provider: SsoProvider::Fixed, name: p.name().to_owned() });
    Ok(Json(own.chain(fixed).collect()))
}

#[derive(Deserialize)]
pub struct Start {
    provider: SsoProvider,
    to: Option<String>,
}

pub async fn start(State(app): State<Arc<App>>, Query(start): Query<Start>) -> Response {
    match begin(&app, start.provider, None, local_page(start.to)).await {
        Ok((url, cookie)) => redirect(url, vec![cookie]),
        Err(result) => redirect(show(result), vec![]),
    }
}

#[derive(Deserialize)]
pub struct Link {
    provider: SsoProvider,
    password: String,
}

/// Starts adding an identity to the account of someone signed in with a password. Whoever has
/// the identity can sign in from then on, so an open session is not enough to do this.
pub async fn link(
    State(app): State<Arc<App>>,
    user: User,
    Json(form): Json<Link>,
) -> ApiResult<Response> {
    if user.linked {
        return Err(ApiError::Conflict("this account is already connected".into()));
    }
    auth::need_password(&app, &user, form.password).await?;
    let begun = begin(&app, form.provider, Some(user.id), "/".into()).await;
    let (url, cookie) = begun.map_err(|_| {
        ApiError::Invalid("the sign-in service cannot be used now; try again later".into())
    })?;
    Ok((AppendHeaders([cookie]), Json(url)).into_response())
}

#[derive(Deserialize)]
pub struct Reply {
    state: Option<String>,
    code: Option<String>,
    error: Option<String>,
    /// Where Zoho keeps the account of this person.
    #[serde(rename = "accounts-server")]
    accounts_server: Option<String>,
}

/// The provider sends the browser here.
pub async fn callback(
    State(app): State<Arc<App>>,
    headers: HeaderMap,
    Query(reply): Query<Reply>,
) -> Response {
    let mut cookies = vec![flow_cookie(&app, "", 0)];
    let to = match finish(&app, &headers, reply).await {
        Ok((to, session)) => {
            cookies.extend(session);
            to
        }
        Err(result) => show(result),
    };
    redirect(to, cookies)
}

/// The next page, and the cookie of a new session.
async fn finish(
    app: &App,
    headers: &HeaderMap,
    reply: Reply,
) -> Result<(String, Option<Header>), SsoResult> {
    let flow = open_flow(app, headers).ok_or(SsoResult::Expired)?;
    if reply.state.as_ref() != Some(&flow.state) {
        return Err(SsoResult::Expired);
    }
    if let Some(error) = reply.error {
        refused(error);
        return Err(SsoResult::Denied);
    }
    // It may have been turned off in the meantime.
    let provider = provider(app, flow.provider).await?;
    if let Some(place) = reply.accounts_server
        && flow.provider == SsoProvider::Zoho
        && place.trim_end_matches('/') != provider.settings.issuer
    {
        // Only a hint for the admin. A secret never goes to an address from outside.
        let place: String = place.chars().take(100).collect();
        tracing::warn!("this account is kept at {place:?}, not {}", provider.settings.issuer);
    }
    let identity = provider.identify(&flow, reply.code.ok_or(SsoResult::Expired)?).await?;
    if let Some(id) = flow.link {
        // Someone else may have signed in here in the meantime.
        let user = auth::signed_in(app, headers).await.map_err(|_| SsoResult::Expired)?;
        if user.id != id {
            return Err(SsoResult::Expired);
        }
        add_identity(app, id, &identity).await?;
        return Ok((show(SsoResult::Linked), None));
    }
    let id = account(app, &identity).await?;
    let session = auth::start_session(app, id, true).await?;
    Ok((flow.to, Some(session)))
}

async fn add_identity(app: &App, id: Uuid, identity: &Identity) -> Result<(), SsoResult> {
    let sql = "UPDATE users SET oidc_issuer = $2, oidc_subject = $3
               WHERE id = $1 AND oidc_subject IS NULL";
    let done = sqlx::query(sql)
        .bind(id)
        .bind(&identity.issuer)
        .bind(&identity.subject)
        .execute(&app.db)
        .await;
    match done {
        Ok(done) if done.rows_affected() == 1 => Ok(()),
        Ok(_) => Err(SsoResult::Expired),
        Err(e) if e.as_database_error().is_some_and(|e| e.is_unique_violation()) => {
            Err(SsoResult::InUse)
        }
        Err(e) => Err(e.into()),
    }
}

/// The account of an identity. The first time, that is a new one which can see nothing yet.
/// An account that merely has the same name is never used: the provider may let people choose
/// their name, and then anyone could become an admin here.
async fn account(app: &App, identity: &Identity) -> Result<Uuid, SsoResult> {
    if let Some(id) = find_account(app, identity).await? {
        return Ok(id);
    }
    let username = access::name(&identity.username)
        .map_err(|_| refused("the provider tells no usable username"))?;
    let display_name = access::name(&identity.name).unwrap_or_else(|_| username.clone());
    let sql = "INSERT INTO users (username, display_name, role, oidc_issuer, oidc_subject)
               VALUES ($1, $2, 'viewer', $3, $4) ON CONFLICT DO NOTHING RETURNING id";
    let made: Option<Uuid> = sqlx::query_scalar(sql)
        .bind(&username)
        .bind(display_name)
        .bind(&identity.issuer)
        .bind(&identity.subject)
        .fetch_optional(&app.db)
        .await?;
    match made {
        Some(id) => Ok(id),
        // The same person may have signed in twice at the same moment.
        None => find_account(app, identity).await?.ok_or(SsoResult::NameTaken),
    }
}

async fn find_account(app: &App, identity: &Identity) -> Result<Option<Uuid>, SsoResult> {
    let sql = "SELECT id, disabled FROM users WHERE oidc_issuer = $1 AND oidc_subject = $2";
    let found: Option<(Uuid, bool)> = sqlx::query_as(sql)
        .bind(&identity.issuer)
        .bind(&identity.subject)
        .fetch_optional(&app.db)
        .await?;
    match found {
        Some((_, true)) => Err(SsoResult::TurnedOff),
        Some((id, false)) => Ok(Some(id)),
        None => Ok(None),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn settings(issuer: &str) -> Settings {
        Settings {
            issuer: issuer.into(),
            client_id: "id".into(),
            client_secret: "secret".into(),
            name: "Test".into(),
            allow: Allow::Everyone,
            ca_file: None,
            timeout: Duration::from_secs(1),
        }
    }

    #[test]
    fn only_safe_providers() {
        let new = |s| Provider::new(s, "https://reports.test").map(|_| ());
        for good in ["https://login.test", "http://localhost:1", "http://127.0.0.1:1/realms/x"] {
            assert_eq!(new(settings(good)), Ok(()), "{good}");
        }
        for bad in ["http://login.test", "http://localhost.evil.test", "ftp://localhost", "x", ""] {
            assert!(new(settings(bad)).unwrap_err().contains("REPORTER_OIDC_ISSUER"), "{bad}");
        }
        for google in ["https://accounts.google.com", "https://accounts.google.com/"] {
            assert!(new(settings(google)).unwrap_err().contains("GOOGLE_DOMAINS"));
        }
        let domains = vec!["example.com".into()];
        assert_eq!(
            new(Settings { allow: Allow::GoogleDomains(domains), ..settings(GOOGLE) }),
            Ok(())
        );
        let missing = Some("/nowhere/ca.pem".into());
        let error = new(Settings { ca_file: missing, ..settings("https://login.test") });
        assert!(error.unwrap_err().starts_with("/nowhere/ca.pem: "));
    }

    #[test]
    fn half_a_setup_is_an_error() {
        let read = |set: &[&str]| {
            Settings::from_env(|name| set.contains(&name).then(|| "x".to_owned()))
                .map(|s| s.is_some())
        };
        let all =
            ["REPORTER_OIDC_ISSUER", "REPORTER_OIDC_CLIENT_ID", "REPORTER_OIDC_CLIENT_SECRET"];
        assert_eq!(read(&[]), Ok(false));
        assert_eq!(read(&all), Ok(true));
        for i in 0..3 {
            let rest: Vec<_> = all.iter().copied().filter(|n| *n != all[i]).collect();
            assert_eq!(read(&rest), Err(format!("{} is not set", all[i])));
        }
    }

    #[test]
    fn the_next_page_is_always_here() {
        for good in ["/", "/reports/1?a=b", "/a%20b"] {
            assert_eq!(local_page(Some(good.into())), good);
        }
        for bad in [
            "",
            "x",
            "//evil.test",
            "/\\evil.test",
            "https://evil.test",
            "/\t/evil.test",
            "/a\r\nb: c",
            "/a\\b",
            "/é",
        ] {
            assert_eq!(local_page(Some(bad.into())), "/", "{bad:?}");
        }
        assert_eq!(local_page(Some("/x".repeat(1100))), "/");
        assert_eq!(local_page(None), "/");
    }
}
