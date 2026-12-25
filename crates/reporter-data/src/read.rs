//! Turns what database drivers return into report values, without losing anything silently.

use crate::MAX_TEXT;
use reporter_engine::value::{Value, parse_decimal};
use rust_decimal::Decimal;

pub(crate) fn text(text: String) -> Result<Value, String> {
    if text.len() > MAX_TEXT {
        Err("the text is too long".into())
    } else {
        Ok(Value::Text(text.into()))
    }
}

/// `text` is the shortest form that identifies the float, so 0.1 stays 0.1.
pub(crate) fn float(text: String) -> Result<Value, String> {
    let value = text.parse::<f64>().ok().filter(|f| f.is_finite()).and(parse_decimal(&text));
    value.map(Value::Decimal).ok_or_else(|| format!("{text} cannot be used in a report"))
}

/// Reads plain digits, and refuses what a report could only round.
pub(crate) fn exact(digits: &str) -> Result<Decimal, String> {
    Decimal::from_str_exact(digits)
        .or_else(|e| {
            // Trailing zeros carry no value, so they must not make a number too long.
            if digits.contains('.') {
                Decimal::from_str_exact(digits.trim_end_matches('0').trim_end_matches('.'))
            } else {
                Err(e)
            }
        })
        .map_err(|_| "the number has more than 28 digits; round it in the query".to_owned())
}

pub(crate) const BAD_CERTIFICATE: &str = "the server's certificate could not be verified";

/// The server's message only. Other errors can include connection details.
pub(crate) fn describe(error: &sqlx::Error) -> String {
    match error {
        sqlx::Error::Database(e) => e.message().to_owned(),
        // How a failed handshake is reported.
        sqlx::Error::Io(e) if e.to_string().contains("invalid peer certificate") => {
            BAD_CERTIFICATE.into()
        }
        sqlx::Error::Io(e) if e.kind() == std::io::ErrorKind::InvalidData => {
            "a secure connection could not be set up".into()
        }
        sqlx::Error::Io(e) => e.kind().to_string(),
        sqlx::Error::Tls(_) => "a secure connection could not be set up".into(),
        // MySQL 8 without encryption. The alternative is to trust any key the server sends,
        // which would let someone in between read the password.
        sqlx::Error::Configuration(_) => {
            "the server only takes the password over an encrypted connection".into()
        }
        _ => "the connection failed".into(),
    }
}
