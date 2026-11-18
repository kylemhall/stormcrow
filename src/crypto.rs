//! Secrets: random tokens with SHA-256 lookups, and encryption at rest for
//! third-party credentials.

use base64::Engine;
use base64::engine::general_purpose::{STANDARD, URL_SAFE_NO_PAD};
use chacha20poly1305::aead::{Aead, Payload};
use chacha20poly1305::{KeyInit, XChaCha20Poly1305, XNonce};
use rand::RngCore;
use sha2::{Digest, Sha256};

/// A random secret, URL-safe base64 encoded, with an optional prefix.
pub fn random_token(prefix: &str, bytes: usize) -> String {
    let mut buf = vec![0u8; bytes];
    rand::rng().fill_bytes(&mut buf);
    format!("{prefix}{}", URL_SAFE_NO_PAD.encode(buf))
}

/// Tokens carry 256 random bits, so a fast hash is enough to keep a database
/// leak from handing out working tokens.
pub fn token_hash(token: &str) -> Vec<u8> {
    Sha256::digest(token.as_bytes()).to_vec()
}

#[derive(Debug, thiserror::Error)]
pub enum CryptoError {
    #[error("encryption key must be 32 bytes of standard base64")]
    BadKey,
    #[error("stored secret was encrypted with key {0}, which is not configured")]
    UnknownKey(String),
    #[error("stored secret could not be decrypted")]
    Decrypt,
}

/// Encrypts small secrets with XChaCha20-Poly1305. The associated data binds
/// each ciphertext to its owner, so a row copied to another user won't open.
#[derive(Clone)]
pub struct SecretBox {
    cipher: XChaCha20Poly1305,
    key_id: String,
}

pub struct Sealed {
    pub key_id: String,
    pub nonce: Vec<u8>,
    pub ciphertext: Vec<u8>,
}

impl SecretBox {
    pub fn from_base64(encoded: &str) -> Result<Self, CryptoError> {
        let key = STANDARD.decode(encoded.trim()).map_err(|_| CryptoError::BadKey)?;
        if key.len() != 32 {
            return Err(CryptoError::BadKey);
        }
        let cipher = XChaCha20Poly1305::new_from_slice(&key).map_err(|_| CryptoError::BadKey)?;

        // Identifies the key without revealing it, so rotation can find old rows
        let key_id = hex::encode(&Sha256::digest(&key)[..4]);
        Ok(SecretBox { cipher, key_id })
    }

    pub fn key_id(&self) -> &str {
        &self.key_id
    }

    pub fn seal(&self, plaintext: &[u8], associated_data: &[u8]) -> Sealed {
        let mut nonce = [0u8; 24];
        rand::rng().fill_bytes(&mut nonce);
        let ciphertext = self
            .cipher
            .encrypt(&XNonce::from(nonce), Payload { msg: plaintext, aad: associated_data })
            .expect("XChaCha20-Poly1305 encryption of a small message cannot fail");
        Sealed { key_id: self.key_id.clone(), nonce: nonce.to_vec(), ciphertext }
    }

    pub fn open(&self, sealed: &Sealed, associated_data: &[u8]) -> Result<Vec<u8>, CryptoError> {
        if sealed.key_id != self.key_id {
            return Err(CryptoError::UnknownKey(sealed.key_id.clone()));
        }
        let nonce: [u8; 24] = sealed.nonce.as_slice().try_into().map_err(|_| CryptoError::Decrypt)?;
        self.cipher
            .decrypt(&XNonce::from(nonce), Payload { msg: &sealed.ciphertext, aad: associated_data })
            .map_err(|_| CryptoError::Decrypt)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const KEY: &str = "MDEyMzQ1Njc4OWFiY2RlZjAxMjM0NTY3ODlhYmNkZWY=";

    #[test]
    fn seal_and_open() {
        let secret_box = SecretBox::from_base64(KEY).unwrap();
        let sealed = secret_box.seal(b"refresh token", b"user-1");
        assert_ne!(sealed.ciphertext, b"refresh token");
        assert_eq!(secret_box.open(&sealed, b"user-1").unwrap(), b"refresh token");
        assert!(secret_box.open(&sealed, b"user-2").is_err(), "a ciphertext must not open for another user");
    }

    #[test]
    fn rejects_bad_keys() {
        assert!(SecretBox::from_base64("short").is_err());
        assert!(SecretBox::from_base64(&STANDARD.encode([0u8; 16])).is_err());
    }

    #[test]
    fn tokens_are_random_and_prefixed() {
        let a = random_token("scw_", 32);
        let b = random_token("scw_", 32);
        assert!(a.starts_with("scw_"));
        assert_ne!(a, b);
        assert_eq!(token_hash(&a), token_hash(&a));
        assert_ne!(token_hash(&a), token_hash(&b));
    }
}
