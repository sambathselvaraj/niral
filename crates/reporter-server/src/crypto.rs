use argon2::Argon2;
use argon2::password_hash::{PasswordHasher, PasswordVerifier, phc::PasswordHash};
use base64::Engine;
use chacha20poly1305::aead::{Aead, KeyInit, Payload};
use chacha20poly1305::{XChaCha20Poly1305, XNonce};
use sha2::{Digest, Sha256};

const NONCE: usize = 24;

fn random<const N: usize>() -> Result<[u8; N], String> {
    let mut bytes = [0; N];
    getrandom::fill(&mut bytes).map_err(|e| format!("no randomness available: {e}"))?;
    Ok(bytes)
}

pub fn generate_key() -> Result<String, String> {
    Ok(base64::engine::general_purpose::STANDARD.encode(random::<32>()?))
}

/// A session cookie value and the hash of it that is stored.
pub fn new_token() -> Result<(String, Vec<u8>), String> {
    let token = base64::engine::general_purpose::URL_SAFE_NO_PAD.encode(random::<32>()?);
    let hash = hash_token(&token);
    Ok((token, hash))
}

pub fn hash_token(token: &str) -> Vec<u8> {
    Sha256::digest(token.as_bytes()).to_vec()
}

/// Encrypts a secret. `owner` is not secret, but the same value is needed to decrypt, so a
/// secret cannot be moved to another connection.
pub fn encrypt(key: &[u8; 32], owner: &[u8], secret: &str) -> Result<Vec<u8>, String> {
    let nonce = random::<NONCE>()?;
    let sealed = XChaCha20Poly1305::new(&(*key).into())
        .encrypt(&XNonce::from(nonce), Payload { msg: secret.as_bytes(), aad: owner })
        .map_err(|_| "the password could not be encrypted")?;
    Ok([nonce.as_slice(), &sealed].concat())
}

pub fn decrypt(key: &[u8; 32], owner: &[u8], sealed: &[u8]) -> Result<String, String> {
    let failed =
        || "the stored password cannot be read; was REPORTER_SECRET_KEY changed?".to_owned();
    let (nonce, sealed) = sealed.split_first_chunk::<NONCE>().ok_or_else(failed)?;
    let plain = XChaCha20Poly1305::new(&(*key).into())
        .decrypt(&XNonce::from(*nonce), Payload { msg: sealed, aad: owner })
        .map_err(|_| failed())?;
    String::from_utf8(plain).map_err(|_| failed())
}

/// Slow by design: call it from a blocking thread.
pub fn hash_password(password: &str) -> Result<String, String> {
    let hash = Argon2::default().hash_password(password.as_bytes());
    Ok(hash.map_err(|e| format!("the password could not be hashed: {e}"))?.to_string())
}

/// Slow by design: call it from a blocking thread. Takes as long without a hash as with
/// one, so that a stranger cannot find out which usernames exist.
pub fn verify_password(password: &str, hash: Option<&str>) -> bool {
    const NOBODY: &str = "$argon2id$v=19$m=19456,t=2,p=1$bm9ib2R5bm9ib2R5bm8$\
                          Yz7m1mQn6c3m3m4s0r7oH0l3cXo1Yk9iWm5vYm9keW5vYm8";
    let Ok(parsed) = PasswordHash::new(hash.unwrap_or(NOBODY)) else { return false };
    let matches = Argon2::default().verify_password(password.as_bytes(), &parsed).is_ok();
    matches && hash.is_some()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn secrets_are_bound_to_their_owner() {
        let key = random::<32>().unwrap();
        let sealed = encrypt(&key, b"one", "pa55").unwrap();
        assert_ne!(sealed, encrypt(&key, b"one", "pa55").unwrap());
        assert_eq!(decrypt(&key, b"one", &sealed).unwrap(), "pa55");
        assert!(decrypt(&key, b"two", &sealed).is_err());
        assert!(decrypt(&[0; 32], b"one", &sealed).is_err());
        assert!(decrypt(&key, b"one", b"short").is_err());
    }

    #[test]
    fn passwords() {
        let hash = hash_password("correct horse").unwrap();
        assert!(hash.starts_with("$argon2id$"));
        assert!(verify_password("correct horse", Some(&hash)));
        assert!(!verify_password("wrong", Some(&hash)));
        assert!(!verify_password("nobody", None));
    }

    #[test]
    fn an_unknown_user_takes_as_long_as_a_known_one() {
        let hash = hash_password("x").unwrap();
        let time = |hash: Option<&str>| {
            let started = std::time::Instant::now();
            verify_password("y", hash);
            started.elapsed().as_secs_f64()
        };
        // Taking turns and keeping the fastest leaves out delays by other programs.
        let (mut unknown, mut known) = (f64::MAX, f64::MAX);
        for _ in 0..8 {
            unknown = unknown.min(time(None));
            known = known.min(time(Some(&hash)));
        }
        let ratio = unknown / known;
        assert!((0.4..2.5).contains(&ratio), "{ratio}");
    }
}
