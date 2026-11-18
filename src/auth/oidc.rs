//! OpenID Connect sign-in with PKCE. A sign-in in progress is kept in the
//! database, not in memory, so any replica can finish it.

use std::time::{Duration, Instant};

use base64::Engine;
use base64::engine::general_purpose::URL_SAFE_NO_PAD;
use openidconnect::core::{CoreAuthenticationFlow, CoreClient, CoreProviderMetadata};
use openidconnect::{
    AuthorizationCode, ClientId, ClientSecret, CsrfToken, IssuerUrl, Nonce, PkceCodeChallenge, PkceCodeVerifier,
    RedirectUrl, Scope, TokenResponse,
};
use serde_json::Value;
use sqlx::PgPool;
use tokio::sync::RwLock;
use url::Url;

use crate::config::Config;

// Provider metadata includes the signing keys, so refresh it now and then to
// pick up key rotation
const METADATA_TTL: Duration = Duration::from_secs(3600);

const LOGIN_TTL_SECONDS: f64 = 600.0;

pub struct Oidc {
    http: reqwest::Client,
    issuer: String,
    client_id: String,
    client_secret: String,
    redirect_url: String,
    required_claim: String,
    required_claim_value: String,
    metadata: RwLock<Option<(CoreProviderMetadata, Instant)>>,
}

/// Who signed in, as vouched for by the identity provider.
pub struct Identity {
    pub subject: String,
    pub email: String,
    pub name: String,
    pub return_to: String,
}

#[derive(Debug, thiserror::Error)]
pub enum SignInError {
    #[error("identity provider: {0}")]
    Provider(String),
    #[error("unknown or expired sign-in")]
    UnknownState,
    #[error("not allowed: {0}")]
    NotAllowed(String),
    #[error(transparent)]
    Database(#[from] sqlx::Error),
}

impl Oidc {
    pub fn new(config: &Config, http: reqwest::Client) -> Self {
        Oidc {
            http,
            issuer: config.oidc_issuer_url.clone(),
            client_id: config.oidc_client_id.clone(),
            client_secret: config.oidc_client_secret.clone(),
            redirect_url: format!("{}/auth/callback", config.public_base()),
            required_claim: config.oidc_required_claim.clone(),
            required_claim_value: config.oidc_required_claim_value.clone(),
            metadata: RwLock::new(None),
        }
    }

    async fn metadata(&self, force: bool) -> Result<CoreProviderMetadata, SignInError> {
        if !force
            && let Some((metadata, fetched)) = self.metadata.read().await.as_ref()
            && fetched.elapsed() < METADATA_TTL
        {
            return Ok(metadata.clone());
        }
        let issuer = IssuerUrl::new(self.issuer.clone()).map_err(|e| SignInError::Provider(e.to_string()))?;
        let metadata = CoreProviderMetadata::discover_async(issuer, &self.http)
            .await
            .map_err(|e| SignInError::Provider(format!("discovery: {e}")))?;
        *self.metadata.write().await = Some((metadata.clone(), Instant::now()));
        Ok(metadata)
    }

    /// Records a new sign-in attempt and returns the provider URL to send the
    /// browser to.
    pub async fn begin(&self, pool: &PgPool, return_to: &str) -> Result<Url, SignInError> {
        let metadata = self.metadata(false).await?;
        let client = CoreClient::from_provider_metadata(
            metadata,
            ClientId::new(self.client_id.clone()),
            Some(ClientSecret::new(self.client_secret.clone())),
        )
        .set_redirect_uri(
            RedirectUrl::new(self.redirect_url.clone()).map_err(|e| SignInError::Provider(e.to_string()))?,
        );
        let (challenge, verifier) = PkceCodeChallenge::new_random_sha256();
        let mut request = client
            .authorize_url(CoreAuthenticationFlow::AuthorizationCode, CsrfToken::new_random, Nonce::new_random)
            .add_scope(Scope::new("email".into()))
            .add_scope(Scope::new("profile".into()))
            .set_pkce_challenge(challenge);
        if self.required_claim == "hd" {
            // Tells Google which account to offer; the claim is still checked on the way back
            request = request.add_extra_param("hd", self.required_claim_value.clone());
        }
        let (url, state, nonce) = request.url();

        // Expired attempts are cleared here rather than by a timer, so no replica needs a background job
        sqlx::query("DELETE FROM oidc_logins WHERE expires_at < now()").execute(pool).await?;
        sqlx::query(
            "INSERT INTO oidc_logins (state, pkce_verifier, nonce, return_to, expires_at)
             VALUES ($1, $2, $3, $4, now() + make_interval(secs => $5))",
        )
        .bind(state.secret())
        .bind(verifier.secret())
        .bind(nonce.secret())
        .bind(return_to)
        .bind(LOGIN_TTL_SECONDS)
        .execute(pool)
        .await?;
        Ok(url)
    }

    /// Exchanges the code, verifies the ID token, and checks that the person
    /// is allowed in.
    pub async fn finish(&self, pool: &PgPool, state: &str, code: &str) -> Result<Identity, SignInError> {
        // Deleting the row as it is read makes each sign-in attempt single-use
        let row: Option<(String, String, String)> = sqlx::query_as(
            "DELETE FROM oidc_logins WHERE state = $1 AND expires_at > now() RETURNING pkce_verifier, nonce, return_to",
        )
        .bind(state)
        .fetch_optional(pool)
        .await?;
        let (verifier, nonce, return_to) = row.ok_or(SignInError::UnknownState)?;
        sqlx::query("DELETE FROM sessions WHERE expires_at < now()").execute(pool).await?;

        let metadata = self.metadata(false).await?;
        let client = CoreClient::from_provider_metadata(
            metadata,
            ClientId::new(self.client_id.clone()),
            Some(ClientSecret::new(self.client_secret.clone())),
        )
        .set_redirect_uri(
            RedirectUrl::new(self.redirect_url.clone()).map_err(|e| SignInError::Provider(e.to_string()))?,
        );
        let token_response = client
            .exchange_code(AuthorizationCode::new(code.to_string()))
            .map_err(|e| SignInError::Provider(e.to_string()))?
            .set_pkce_verifier(PkceCodeVerifier::new(verifier))
            .request_async(&self.http)
            .await
            .map_err(|e| SignInError::Provider(format!("token exchange: {e}")))?;
        let id_token =
            token_response.id_token().ok_or_else(|| SignInError::Provider("no ID token in the response".into()))?;

        let claims = match id_token.claims(&client.id_token_verifier(), &Nonce::new(nonce.clone())) {
            Ok(claims) => claims.clone(),
            Err(_) => {
                // The provider may have rotated its signing keys since discovery
                let metadata = self.metadata(true).await?;
                let client = CoreClient::from_provider_metadata(
                    metadata,
                    ClientId::new(self.client_id.clone()),
                    Some(ClientSecret::new(self.client_secret.clone())),
                );
                id_token
                    .claims(&client.id_token_verifier(), &Nonce::new(nonce.clone()))
                    .map_err(|e| SignInError::Provider(format!("ID token: {e}")))?
                    .clone()
            }
        };

        // The library has verified this exact token's signature, so its
        // payload can be read directly for claims it doesn't model, like "hd"
        let payload = id_token.to_string().split('.').nth(1).and_then(|p| URL_SAFE_NO_PAD.decode(p).ok());
        let payload: Value = payload.and_then(|p| serde_json::from_slice(&p).ok()).unwrap_or(Value::Null);
        check_claims(&payload, &self.required_claim, &self.required_claim_value)?;

        let email = claims.email().map(|e| e.to_string()).unwrap_or_default();
        let name =
            claims.name().and_then(|name| name.get(None)).map(|name| name.to_string()).unwrap_or_else(|| email.clone());
        Ok(Identity { subject: claims.subject().to_string(), email, name, return_to })
    }
}

/// Lets a person in only with a verified email and the required claim, such
/// as Google's "hd" (hosted domain) set to the organization's domain.
pub fn check_claims(payload: &Value, required_claim: &str, required_value: &str) -> Result<(), SignInError> {
    if payload.get("email_verified") != Some(&Value::Bool(true)) {
        return Err(SignInError::NotAllowed("email is not verified".into()));
    }
    if payload.get("email").and_then(Value::as_str).unwrap_or_default().is_empty() {
        return Err(SignInError::NotAllowed("no email address".into()));
    }
    match payload.get(required_claim).and_then(Value::as_str) {
        Some(value) if value == required_value => Ok(()),
        Some(value) => Err(SignInError::NotAllowed(format!("{required_claim} is {value:?}"))),
        None => Err(SignInError::NotAllowed(format!("no {required_claim} claim"))),
    }
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::*;

    #[test]
    fn claims() {
        let ok = json!({"email": "kyle@bywatersolutions.com", "email_verified": true, "hd": "bywatersolutions.com"});
        assert!(check_claims(&ok, "hd", "bywatersolutions.com").is_ok());

        let personal = json!({"email": "someone@gmail.com", "email_verified": true});
        assert!(matches!(check_claims(&personal, "hd", "bywatersolutions.com"), Err(SignInError::NotAllowed(_))));

        let other_domain = json!({"email": "a@evil.example", "email_verified": true, "hd": "evil.example"});
        assert!(check_claims(&other_domain, "hd", "bywatersolutions.com").is_err());

        let unverified =
            json!({"email": "a@bywatersolutions.com", "email_verified": false, "hd": "bywatersolutions.com"});
        assert!(check_claims(&unverified, "hd", "bywatersolutions.com").is_err());

        let string_verified =
            json!({"email": "a@bywatersolutions.com", "email_verified": "true", "hd": "bywatersolutions.com"});
        assert!(check_claims(&string_verified, "hd", "bywatersolutions.com").is_err(), "only a JSON true counts");

        let lookalike = json!({"email": "a@x.com", "email_verified": true, "hd": "bywatersolutions.com.evil.example"});
        assert!(check_claims(&lookalike, "hd", "bywatersolutions.com").is_err());
    }
}
