//! What is different at Zoho. Its documentation shows ID tokens that name the issuer without
//! `https://`, which the OpenID Connect library cannot read, and says nothing about a nonce.
//! So its tokens are checked here, with the keys and signature code of that library.

use base64::Engine;
use base64::engine::general_purpose::URL_SAFE_NO_PAD;
use openidconnect::core::{CoreJsonWebKeySet, CoreJwsSigningAlgorithm};
use openidconnect::url::form_urlencoded;
use openidconnect::{HttpRequest, JsonWebKey, JsonWebKeyId, http};
use serde::Deserialize;

/// Asks for the ID token. `verifier` proves that the code was requested here.
pub fn token_request(
    address: &str,
    client: (&str, &str),
    redirect: &str,
    code: &str,
    verifier: &str,
) -> Result<HttpRequest, http::Error> {
    let body = form_urlencoded::Serializer::new(String::new())
        .append_pair("grant_type", "authorization_code")
        .append_pair("client_id", client.0)
        .append_pair("client_secret", client.1)
        .append_pair("redirect_uri", redirect)
        .append_pair("code", code)
        .append_pair("code_verifier", verifier)
        .finish();
    http::Request::post(address)
        .header(http::header::CONTENT_TYPE, "application/x-www-form-urlencoded")
        .header(http::header::ACCEPT, "application/json")
        .body(body.into_bytes())
}

/// Zoho reports mistakes in here too, with the status of a success.
#[derive(Deserialize)]
pub struct Answer {
    pub id_token: Option<String>,
    pub error: Option<String>,
}

#[derive(Deserialize)]
struct Head {
    alg: String,
    kid: Option<String>,
}

#[derive(Deserialize)]
#[serde(untagged)]
enum Audience {
    One(String),
    Many(Vec<String>),
}

#[derive(Deserialize)]
struct Claims {
    iss: String,
    aud: Audience,
    azp: Option<String>,
    exp: i64,
    nonce: Option<String>,
    sub: String,
    email: Option<String>,
    email_verified: Option<bool>,
    name: Option<String>,
}

#[derive(Debug, PartialEq)]
pub struct Person {
    pub subject: String,
    /// Confirmed by Zoho.
    pub email: String,
    pub name: Option<String>,
}

#[derive(Debug, PartialEq)]
pub enum Refusal {
    /// Zoho may have new keys.
    UnknownKey,
    Because(String),
}

impl From<&str> for Refusal {
    fn from(reason: &str) -> Self {
        Refusal::Because(reason.into())
    }
}

pub struct Expected<'a> {
    pub issuer: &'a str,
    pub client_id: &'a str,
    pub nonce: &'a str,
    pub now: i64,
}

pub fn check(
    token: &str,
    keys: &CoreJsonWebKeySet,
    expected: Expected<'_>,
) -> Result<Person, Refusal> {
    let mut parts = token.split('.');
    let (Some(head), Some(body), Some(signature), None) =
        (parts.next(), parts.next(), parts.next(), parts.next())
    else {
        return Err("the ID token does not have three parts".into());
    };
    let decode = |part| URL_SAFE_NO_PAD.decode(part).map_err(|_| "the ID token is not base64");
    let parsed: Head =
        serde_json::from_slice(&decode(head)?).map_err(|_| "the ID token has no usable header")?;
    // The two that Zoho announces. Above all, never `none`.
    let how = match parsed.alg.as_str() {
        "RS256" => CoreJwsSigningAlgorithm::RsaSsaPkcs1V15Sha256,
        "RS384" => CoreJwsSigningAlgorithm::RsaSsaPkcs1V15Sha384,
        _ => return Err("the ID token is signed in a way that is not allowed".into()),
    };
    let kid = parsed.kid.map(JsonWebKeyId::new);
    let fits = |id: Option<&JsonWebKeyId>| kid.is_none() || id == kid.as_ref();
    let mut fitting = keys.keys().iter().filter(|k| fits(k.key_id())).peekable();
    if fitting.peek().is_none() {
        return Err(Refusal::UnknownKey);
    }
    let signature = decode(signature)?;
    let signed = &token.as_bytes()[..head.len() + 1 + body.len()];
    if !fitting.any(|key| key.verify_signature(&how, signed, &signature).is_ok()) {
        return Err("the signature of the ID token is wrong".into());
    }

    let claims: Claims = serde_json::from_slice(&decode(body)?)
        .map_err(|e| Refusal::Because(format!("the ID token cannot be read: {e}")))?;
    let host = expected.issuer.split_once("://").map_or(expected.issuer, |(_, host)| host);
    if claims.iss != expected.issuer && claims.iss != host {
        return Err(Refusal::Because(format!("the ID token is from {}", claims.iss)));
    }
    let for_us = match &claims.aud {
        Audience::One(id) => id == expected.client_id,
        Audience::Many(ids) => matches!(&ids[..], [id] if id == expected.client_id),
    };
    if !for_us || claims.azp.is_some_and(|id| id != expected.client_id) {
        return Err("the ID token is for another app".into());
    }
    if claims.exp <= expected.now {
        return Err("the ID token is too old".into());
    }
    // Zoho does not promise to repeat it. The code verifier and the state also make sure that
    // the token belongs to this attempt.
    if claims.nonce.is_some_and(|n| n != expected.nonce) {
        return Err("the ID token belongs to another attempt".into());
    }
    if claims.sub.is_empty() {
        return Err("the ID token names nobody".into());
    }
    match (claims.email, claims.email_verified) {
        (Some(email), Some(true)) => Ok(Person { subject: claims.sub, email, name: claims.name }),
        _ => Err("the email address is missing or was never confirmed at Zoho".into()),
    }
}
