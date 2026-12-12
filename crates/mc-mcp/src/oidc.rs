use crate::auth::constant_time_eq_str;
use crate::config::OidcConfig;
use anyhow::{Context, Result, anyhow, bail};
use base64::{Engine as _, engine::general_purpose::URL_SAFE_NO_PAD};
use chrono::Utc;
use rand::Rng;
use reqwest::header::{ACCEPT, AUTHORIZATION, CONTENT_TYPE};
use ring::{hmac, signature};
use serde::Deserialize;
use sha2::{Digest, Sha256};
use std::sync::Arc;
use std::time::{Duration, Instant};
use tokio::sync::RwLock;
use url::Url;

const DISCOVERY_TTL: Duration = Duration::from_secs(3600);
const JWKS_TTL: Duration = Duration::from_secs(3600);
const CLOCK_SKEW_SECS: i64 = 60;

#[derive(Debug, Clone, Deserialize)]
pub struct OidcDiscovery {
    pub issuer: String,
    pub authorization_endpoint: String,
    pub token_endpoint: String,
    #[serde(default)]
    pub userinfo_endpoint: Option<String>,
    #[serde(default)]
    pub jwks_uri: Option<String>,
    #[serde(default)]
    pub end_session_endpoint: Option<String>,
}

#[derive(Debug, Clone, Deserialize)]
struct JwksDocument {
    keys: Vec<Jwk>,
}

#[derive(Debug, Clone, Deserialize)]
struct Jwk {
    kty: String,
    #[serde(default)]
    kid: Option<String>,
    #[serde(default, rename = "use")]
    key_use: Option<String>,
    #[serde(default)]
    alg: Option<String>,
    #[serde(default)]
    n: Option<String>,
    #[serde(default)]
    e: Option<String>,
    #[serde(default)]
    crv: Option<String>,
    #[serde(default)]
    x: Option<String>,
    #[serde(default)]
    y: Option<String>,
}

#[derive(Debug, Deserialize)]
struct TokenResponse {
    #[serde(default)]
    access_token: Option<String>,
    #[serde(default)]
    id_token: Option<String>,
}

#[derive(Debug, Deserialize)]
struct JwtHeader {
    alg: String,
    #[serde(default)]
    kid: Option<String>,
}

#[derive(Debug, Clone)]
pub struct AuthorizationRequest {
    pub url: String,
    pub state: String,
    pub nonce: String,
    pub pkce_verifier: String,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct OidcUserProfile {
    pub issuer: String,
    pub subject: String,
    pub name: String,
    pub email: Option<String>,
    pub preferred_username: Option<String>,
    pub avatar_url: Option<String>,
}

struct CachedMetadata {
    discovery: Option<(OidcDiscovery, Instant)>,
    jwks: Option<(JwksDocument, Instant)>,
}

#[derive(Clone)]
pub struct OidcClient {
    config: OidcConfig,
    http: reqwest::Client,
    cache: Arc<RwLock<CachedMetadata>>,
}

impl OidcClient {
    pub fn new(config: OidcConfig) -> Result<Self> {
        let http = reqwest::Client::builder()
            .timeout(Duration::from_secs(15))
            .user_agent(concat!("mc-mcp/", env!("CARGO_PKG_VERSION")))
            .build()
            .context("failed to build OIDC HTTP client")?;
        Ok(Self {
            config,
            http,
            cache: Arc::new(RwLock::new(CachedMetadata {
                discovery: None,
                jwks: None,
            })),
        })
    }

    pub fn config(&self) -> &OidcConfig {
        &self.config
    }

    pub async fn discovery(&self) -> Result<OidcDiscovery> {
        {
            let guard = self.cache.read().await;
            if let Some((doc, fetched_at)) = &guard.discovery
                && fetched_at.elapsed() < DISCOVERY_TTL
            {
                return Ok(doc.clone());
            }
        }

        let base = self.config.issuer_url.trim_end_matches('/');
        let discovery_url = if base.ends_with("/.well-known/openid-configuration") {
            base.to_string()
        } else {
            format!("{base}/.well-known/openid-configuration")
        };

        let resp = self
            .http
            .get(&discovery_url)
            .header(ACCEPT, "application/json")
            .send()
            .await
            .with_context(|| format!("failed to fetch OIDC discovery from {discovery_url}"))?;

        if !resp.status().is_success() {
            let status = resp.status();
            let body = resp.text().await.unwrap_or_default();
            bail!("OIDC discovery failed with HTTP {status}: {body}");
        }

        let doc: OidcDiscovery = resp
            .json()
            .await
            .context("failed to parse OIDC discovery JSON")?;

        let mut guard = self.cache.write().await;
        guard.discovery = Some((doc.clone(), Instant::now()));
        Ok(doc)
    }

    async fn fetch_jwks(&self, jwks_uri: &str, force_refresh: bool) -> Result<JwksDocument> {
        if !force_refresh {
            let guard = self.cache.read().await;
            if let Some((jwks, fetched_at)) = &guard.jwks
                && fetched_at.elapsed() < JWKS_TTL
            {
                return Ok(jwks.clone());
            }
        }

        let resp = self
            .http
            .get(jwks_uri)
            .header(ACCEPT, "application/json")
            .send()
            .await
            .with_context(|| format!("failed to fetch OIDC JWKS from {jwks_uri}"))?;

        if !resp.status().is_success() {
            let status = resp.status();
            let body = resp.text().await.unwrap_or_default();
            bail!("OIDC JWKS request failed with HTTP {status}: {body}");
        }

        let jwks: JwksDocument = resp
            .json()
            .await
            .context("failed to parse OIDC JWKS JSON")?;

        let mut guard = self.cache.write().await;
        guard.jwks = Some((jwks.clone(), Instant::now()));
        Ok(jwks)
    }

    pub async fn build_authorization_request(
        &self,
        redirect_uri: &str,
    ) -> Result<AuthorizationRequest> {
        let discovery = self.discovery().await?;

        let state = generate_random_token(32);
        let nonce = generate_random_token(32);
        let pkce_verifier = generate_random_token(32);
        let pkce_challenge = compute_pkce_s256(&pkce_verifier);

        let mut auth_url = Url::parse(&discovery.authorization_endpoint)
            .context("invalid OIDC authorization_endpoint URL")?;
        auth_url
            .query_pairs_mut()
            .append_pair("response_type", "code")
            .append_pair("client_id", &self.config.client_id)
            .append_pair("redirect_uri", redirect_uri)
            .append_pair("scope", &self.config.scopes)
            .append_pair("state", &state)
            .append_pair("nonce", &nonce)
            .append_pair("code_challenge", &pkce_challenge)
            .append_pair("code_challenge_method", "S256");

        Ok(AuthorizationRequest {
            url: auth_url.to_string(),
            state,
            nonce,
            pkce_verifier,
        })
    }

    pub async fn exchange_and_verify(
        &self,
        code: &str,
        redirect_uri: &str,
        pkce_verifier: &str,
        expected_nonce: &str,
    ) -> Result<OidcUserProfile> {
        let discovery = self.discovery().await?;

        let body = {
            let mut form = url::form_urlencoded::Serializer::new(String::new());
            form.append_pair("grant_type", "authorization_code")
                .append_pair("code", code)
                .append_pair("redirect_uri", redirect_uri)
                .append_pair("client_id", &self.config.client_id)
                .append_pair("code_verifier", pkce_verifier);
            if let Some(secret) = &self.config.client_secret {
                form.append_pair("client_secret", secret);
            }
            form.finish()
        };

        let token_resp = self
            .http
            .post(&discovery.token_endpoint)
            .header(CONTENT_TYPE, "application/x-www-form-urlencoded")
            .header(ACCEPT, "application/json")
            .body(body)
            .send()
            .await
            .context("failed to contact OIDC token endpoint")?;

        if !token_resp.status().is_success() {
            let status = token_resp.status();
            let err_body = token_resp.text().await.unwrap_or_default();
            bail!("OIDC token exchange failed with HTTP {status}: {err_body}");
        }

        let token_data: TokenResponse = token_resp
            .json()
            .await
            .context("failed to decode OIDC token response JSON")?;

        let id_claims = if let Some(id_token) = token_data.id_token.as_deref() {
            Some(
                self.verify_id_token(&discovery, id_token, expected_nonce)
                    .await?,
            )
        } else {
            None
        };

        let userinfo_claims = match (
            discovery.userinfo_endpoint.as_deref(),
            token_data.access_token.as_deref(),
        ) {
            (Some(userinfo_url), Some(access_token)) => {
                match self.fetch_userinfo(userinfo_url, access_token).await {
                    Ok(claims) => Some(claims),
                    Err(err) => {
                        if id_claims.is_none() {
                            return Err(err);
                        }
                        tracing::warn!(
                            error = %err,
                            "OIDC userinfo request failed; falling back to ID token claims"
                        );
                        None
                    }
                }
            }
            _ => None,
        };

        if id_claims.is_none() && userinfo_claims.is_none() {
            bail!("OIDC provider returned neither an id_token nor usable userinfo");
        }

        extract_user_profile(
            &discovery.issuer,
            id_claims.as_ref(),
            userinfo_claims.as_ref(),
        )
    }

    async fn fetch_userinfo(
        &self,
        userinfo_url: &str,
        access_token: &str,
    ) -> Result<serde_json::Value> {
        let resp = self
            .http
            .get(userinfo_url)
            .header(AUTHORIZATION, format!("Bearer {access_token}"))
            .header(ACCEPT, "application/json")
            .send()
            .await
            .context("failed to fetch OIDC userinfo")?;

        if !resp.status().is_success() {
            let status = resp.status();
            let body = resp.text().await.unwrap_or_default();
            bail!("OIDC userinfo failed with HTTP {status}: {body}");
        }

        resp.json()
            .await
            .context("failed to parse OIDC userinfo JSON")
    }

    async fn verify_id_token(
        &self,
        discovery: &OidcDiscovery,
        id_token: &str,
        expected_nonce: &str,
    ) -> Result<serde_json::Value> {
        let parts: Vec<&str> = id_token.split('.').collect();
        if parts.len() != 3 {
            bail!("malformed OIDC id_token JWT");
        }
        let header_bytes = URL_SAFE_NO_PAD
            .decode(parts[0])
            .context("invalid base64url in id_token header")?;
        let payload_bytes = URL_SAFE_NO_PAD
            .decode(parts[1])
            .context("invalid base64url in id_token payload")?;
        let sig_bytes = URL_SAFE_NO_PAD
            .decode(parts[2])
            .context("invalid base64url in id_token signature")?;

        let header: JwtHeader =
            serde_json::from_slice(&header_bytes).context("invalid JSON in id_token header")?;
        let signing_input = format!("{}.{}", parts[0], parts[1]);

        match header.alg.as_str() {
            "HS256" | "HS384" | "HS512" => {
                let secret = self.config.client_secret.as_deref().ok_or_else(|| {
                    anyhow!(
                        "id_token signed with {} but OIDC_CLIENT_SECRET is not configured",
                        header.alg
                    )
                })?;
                verify_hmac_signature(&header.alg, secret, signing_input.as_bytes(), &sig_bytes)?;
            }
            "RS256" | "RS384" | "RS512" | "ES256" | "ES384" => {
                let jwks_uri = discovery
                    .jwks_uri
                    .as_deref()
                    .ok_or_else(|| anyhow!("OIDC discovery missing jwks_uri"))?;
                let jwks = self.fetch_jwks(jwks_uri, false).await?;
                if verify_jwks_signature(&jwks, &header, signing_input.as_bytes(), &sig_bytes)
                    .is_err()
                {
                    // Retry once with freshly fetched JWKS in case of key rotation
                    let refreshed = self.fetch_jwks(jwks_uri, true).await?;
                    verify_jwks_signature(
                        &refreshed,
                        &header,
                        signing_input.as_bytes(),
                        &sig_bytes,
                    )?;
                }
            }
            other => {
                bail!("unsupported id_token signing algorithm: {other}");
            }
        }

        let claims: serde_json::Value =
            serde_json::from_slice(&payload_bytes).context("invalid JSON in id_token payload")?;
        validate_id_token_claims(
            &claims,
            &discovery.issuer,
            &self.config.client_id,
            expected_nonce,
            Utc::now().timestamp(),
        )?;

        Ok(claims)
    }
}

pub fn generate_random_token(byte_len: usize) -> String {
    let mut buf = vec![0u8; byte_len];
    rand::rng().fill(&mut buf[..]);
    URL_SAFE_NO_PAD.encode(buf)
}

pub fn compute_pkce_s256(verifier: &str) -> String {
    let mut hasher = Sha256::new();
    hasher.update(verifier.as_bytes());
    let digest = hasher.finalize();
    URL_SAFE_NO_PAD.encode(digest)
}

fn verify_hmac_signature(alg: &str, secret: &str, message: &[u8], sig: &[u8]) -> Result<()> {
    let ring_alg = match alg {
        "HS256" => hmac::HMAC_SHA256,
        "HS384" => hmac::HMAC_SHA384,
        "HS512" => hmac::HMAC_SHA512,
        _ => bail!("unsupported HMAC algorithm: {alg}"),
    };
    let key = hmac::Key::new(ring_alg, secret.as_bytes());
    hmac::verify(&key, message, sig).map_err(|_| anyhow!("id_token {alg} signature invalid"))
}

fn verify_jwks_signature(
    jwks: &JwksDocument,
    header: &JwtHeader,
    message: &[u8],
    sig: &[u8],
) -> Result<()> {
    let expected_kty = if header.alg.starts_with("RS") {
        "RSA"
    } else if header.alg.starts_with("ES") {
        "EC"
    } else {
        bail!("unsupported asymmetric algorithm: {}", header.alg);
    };

    let candidates: Vec<&Jwk> = jwks
        .keys
        .iter()
        .filter(|k| k.kty == expected_kty)
        .filter(|k| k.key_use.as_deref().is_none_or(|u| u == "sig"))
        .filter(|k| match (&header.kid, &k.kid) {
            (Some(hk), Some(kk)) => hk == kk,
            (Some(_), None) => false,
            (None, _) => true,
        })
        .filter(|k| k.alg.as_deref().is_none_or(|a| a == header.alg))
        .collect();

    if candidates.is_empty() {
        bail!(
            "no matching JWK found for alg={} kid={:?}",
            header.alg,
            header.kid
        );
    }

    for jwk in candidates {
        if verify_single_jwk(jwk, &header.alg, message, sig).is_ok() {
            return Ok(());
        }
    }

    bail!("id_token signature verification failed against JWKS")
}

fn verify_single_jwk(jwk: &Jwk, alg: &str, message: &[u8], sig: &[u8]) -> Result<()> {
    match alg {
        "RS256" | "RS384" | "RS512" => {
            let n_b64 = jwk.n.as_deref().ok_or_else(|| anyhow!("RSA JWK missing n"))?;
            let e_b64 = jwk.e.as_deref().ok_or_else(|| anyhow!("RSA JWK missing e"))?;
            let n_raw = URL_SAFE_NO_PAD.decode(n_b64)?;
            let e_raw = URL_SAFE_NO_PAD.decode(e_b64)?;
            let n = trim_leading_zeros(&n_raw);
            let e = trim_leading_zeros(&e_raw);

            let ring_alg: &signature::RsaParameters = match alg {
                "RS256" => &signature::RSA_PKCS1_2048_8192_SHA256,
                "RS384" => &signature::RSA_PKCS1_2048_8192_SHA384,
                "RS512" => &signature::RSA_PKCS1_2048_8192_SHA512,
                _ => unreachable!(),
            };
            let key = signature::RsaPublicKeyComponents { n, e };
            key.verify(ring_alg, message, sig)
                .map_err(|_| anyhow!("RSA signature verification failed"))
        }
        "ES256" | "ES384" => {
            let crv = jwk
                .crv
                .as_deref()
                .ok_or_else(|| anyhow!("EC JWK missing crv"))?;
            let (coord_len, ring_alg): (usize, &dyn signature::VerificationAlgorithm) =
                match (alg, crv) {
                    ("ES256", "P-256") => (32, &signature::ECDSA_P256_SHA256_FIXED),
                    ("ES384", "P-384") => (48, &signature::ECDSA_P384_SHA384_FIXED),
                    _ => bail!("mismatched EC algorithm {alg} and curve {crv}"),
                };
            let x_b64 = jwk.x.as_deref().ok_or_else(|| anyhow!("EC JWK missing x"))?;
            let y_b64 = jwk.y.as_deref().ok_or_else(|| anyhow!("EC JWK missing y"))?;
            let x = pad_coordinate(&URL_SAFE_NO_PAD.decode(x_b64)?, coord_len)?;
            let y = pad_coordinate(&URL_SAFE_NO_PAD.decode(y_b64)?, coord_len)?;

            let mut uncompressed = Vec::with_capacity(1 + coord_len * 2);
            uncompressed.push(0x04);
            uncompressed.extend_from_slice(&x);
            uncompressed.extend_from_slice(&y);

            let peer = signature::UnparsedPublicKey::new(ring_alg, uncompressed);
            peer.verify(message, sig)
                .map_err(|_| anyhow!("ECDSA signature verification failed"))
        }
        _ => bail!("unsupported JWK algorithm: {alg}"),
    }
}

fn trim_leading_zeros(bytes: &[u8]) -> &[u8] {
    match bytes.iter().position(|&b| b != 0) {
        Some(idx) => &bytes[idx..],
        None => bytes,
    }
}

fn pad_coordinate(bytes: &[u8], expected_len: usize) -> Result<Vec<u8>> {
    let trimmed = trim_leading_zeros(bytes);
    if trimmed.len() > expected_len {
        bail!("EC JWK coordinate exceeds expected length {expected_len}");
    }
    let mut out = vec![0u8; expected_len];
    let offset = expected_len - trimmed.len();
    out[offset..].copy_from_slice(trimmed);
    Ok(out)
}

fn validate_id_token_claims(
    claims: &serde_json::Value,
    expected_issuer: &str,
    expected_client_id: &str,
    expected_nonce: &str,
    now_ts: i64,
) -> Result<()> {
    let iss = claims
        .get("iss")
        .and_then(|v| v.as_str())
        .ok_or_else(|| anyhow!("id_token missing iss claim"))?;
    if iss.trim_end_matches('/') != expected_issuer.trim_end_matches('/') {
        bail!("id_token issuer mismatch: expected {expected_issuer}, got {iss}");
    }

    match claims.get("aud") {
        Some(serde_json::Value::String(aud)) => {
            if aud != expected_client_id {
                bail!("id_token audience mismatch");
            }
        }
        Some(serde_json::Value::Array(auds)) => {
            let matches = auds
                .iter()
                .filter_map(|v| v.as_str())
                .any(|a| a == expected_client_id);
            if !matches {
                bail!("id_token audience list does not include client_id");
            }
            if auds.len() > 1 {
                let azp = claims
                    .get("azp")
                    .and_then(|v| v.as_str())
                    .ok_or_else(|| anyhow!("multi-audience id_token missing azp claim"))?;
                if azp != expected_client_id {
                    bail!("id_token azp mismatch");
                }
            }
        }
        _ => bail!("id_token missing aud claim"),
    }

    let exp = claims
        .get("exp")
        .and_then(|v| v.as_i64())
        .ok_or_else(|| anyhow!("id_token missing exp claim"))?;
    if now_ts > exp + CLOCK_SKEW_SECS {
        bail!("id_token has expired");
    }

    if let Some(nbf) = claims.get("nbf").and_then(|v| v.as_i64())
        && now_ts + CLOCK_SKEW_SECS < nbf
    {
        bail!("id_token is not yet valid (nbf)");
    }

    let nonce = claims
        .get("nonce")
        .and_then(|v| v.as_str())
        .ok_or_else(|| anyhow!("id_token missing nonce claim"))?;
    if !constant_time_eq_str(nonce, expected_nonce) {
        bail!("id_token nonce mismatch");
    }

    Ok(())
}

fn extract_user_profile(
    issuer: &str,
    id_claims: Option<&serde_json::Value>,
    userinfo_claims: Option<&serde_json::Value>,
) -> Result<OidcUserProfile> {
    let id_sub = id_claims.and_then(|c| non_empty_claim(c, "sub"));
    let ui_sub = userinfo_claims.and_then(|c| non_empty_claim(c, "sub"));

    if let (Some(a), Some(b)) = (&id_sub, &ui_sub)
        && a != b
    {
        bail!("OIDC userinfo sub does not match id_token sub");
    }

    let subject = ui_sub
        .or(id_sub)
        .ok_or_else(|| anyhow!("OIDC claims missing sub"))?;

    let pick = |keys: &[&str]| -> Option<String> {
        for key in keys {
            if let Some(v) = userinfo_claims.and_then(|c| non_empty_claim(c, key)) {
                return Some(v);
            }
        }
        for key in keys {
            if let Some(v) = id_claims.and_then(|c| non_empty_claim(c, key)) {
                return Some(v);
            }
        }
        None
    };

    let email = pick(&["email"]);
    let preferred_username = pick(&["preferred_username", "nickname"]);
    let name = pick(&["name", "preferred_username", "nickname", "given_name"])
        .or_else(|| email.clone())
        .unwrap_or_else(|| subject.clone());

    let raw_avatar = pick(&["picture", "avatar", "avatar_url"]);
    let avatar_url = raw_avatar.and_then(|raw| normalize_avatar_url(&raw, issuer));

    Ok(OidcUserProfile {
        issuer: issuer.to_string(),
        subject,
        name,
        email,
        preferred_username,
        avatar_url,
    })
}

fn non_empty_claim(claims: &serde_json::Value, key: &str) -> Option<String> {
    claims
        .get(key)
        .and_then(|v| v.as_str())
        .map(|s| s.trim().to_string())
        .filter(|s| !s.is_empty())
}

fn normalize_avatar_url(raw: &str, issuer: &str) -> Option<String> {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return None;
    }
    if trimmed.starts_with("data:image/") {
        return Some(trimmed.to_string());
    }
    if let Ok(parsed) = Url::parse(trimmed) {
        return match parsed.scheme() {
            "https" | "http" => Some(parsed.to_string()),
            _ => None,
        };
    }
    // Authentik may emit a root-relative path such as `/media/public/...`
    if trimmed.starts_with('/')
        && let Ok(issuer_url) = Url::parse(issuer)
        && let Ok(resolved) = issuer_url.join(trimmed)
        && matches!(resolved.scheme(), "https" | "http")
    {
        return Some(resolved.to_string());
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;

    fn make_hs256_jwt(payload: &serde_json::Value, secret: &str) -> String {
        let header = URL_SAFE_NO_PAD.encode(br#"{"alg":"HS256","typ":"JWT"}"#);
        let body = URL_SAFE_NO_PAD.encode(serde_json::to_vec(payload).unwrap());
        let signing_input = format!("{header}.{body}");
        let key = hmac::Key::new(hmac::HMAC_SHA256, secret.as_bytes());
        let tag = hmac::sign(&key, signing_input.as_bytes());
        let sig = URL_SAFE_NO_PAD.encode(tag.as_ref());
        format!("{signing_input}.{sig}")
    }

    #[test]
    fn pkce_s256_matches_rfc7636_vector() {
        // RFC 7636 Appendix B test vector
        let verifier = "dBjftJeZ4CVP-mB92K27uhbUJU1p1r_wW1gFWFOEjXk";
        let expected = "E9Melhoa2OwvFrEMTJguCHaoeK1t8URWbuGJSstw-cM";
        assert_eq!(compute_pkce_s256(verifier), expected);
    }

    #[test]
    fn hs256_signature_and_claims_validation() {
        let now = Utc::now().timestamp();
        let payload = serde_json::json!({
            "iss": "https://auth.example.com/application/o/mc-mcp/",
            "sub": "user-123",
            "aud": "client-abc",
            "exp": now + 300,
            "nonce": "nonce-xyz",
            "name": "Kevin",
            "email": "kevin@example.com"
        });
        let jwt = make_hs256_jwt(&payload, "super-secret");
        let parts: Vec<&str> = jwt.split('.').collect();
        let signing_input = format!("{}.{}", parts[0], parts[1]);
        let sig = URL_SAFE_NO_PAD.decode(parts[2]).unwrap();

        assert!(
            verify_hmac_signature("HS256", "super-secret", signing_input.as_bytes(), &sig).is_ok()
        );
        assert!(
            verify_hmac_signature("HS256", "wrong-secret", signing_input.as_bytes(), &sig).is_err()
        );

        assert!(
            validate_id_token_claims(
                &payload,
                "https://auth.example.com/application/o/mc-mcp",
                "client-abc",
                "nonce-xyz",
                now
            )
            .is_ok()
        );

        assert!(
            validate_id_token_claims(
                &payload,
                "https://auth.example.com/application/o/mc-mcp/",
                "client-abc",
                "wrong-nonce",
                now
            )
            .is_err()
        );

        assert!(
            validate_id_token_claims(
                &payload,
                "https://auth.example.com/application/o/mc-mcp/",
                "wrong-client",
                "nonce-xyz",
                now
            )
            .is_err()
        );

        assert!(
            validate_id_token_claims(
                &payload,
                "https://auth.example.com/application/o/mc-mcp/",
                "client-abc",
                "nonce-xyz",
                now + 600
            )
            .is_err()
        );
    }

    #[test]
    fn authentik_claims_extraction_handles_relative_avatar_and_fallbacks() {
        let id_claims = serde_json::json!({
            "sub": "abc-123",
            "preferred_username": "kevin",
            "email": "kevin@example.com"
        });
        let userinfo = serde_json::json!({
            "sub": "abc-123",
            "name": "Kevin Dev",
            "email": "kevin@example.com",
            "avatar": "/media/public/avatars/kevin.png"
        });

        let profile = extract_user_profile(
            "https://auth.example.com/application/o/mc-mcp/",
            Some(&id_claims),
            Some(&userinfo),
        )
        .expect("extract profile");

        assert_eq!(profile.subject, "abc-123");
        assert_eq!(profile.name, "Kevin Dev");
        assert_eq!(profile.email.as_deref(), Some("kevin@example.com"));
        assert_eq!(profile.preferred_username.as_deref(), Some("kevin"));
        assert_eq!(
            profile.avatar_url.as_deref(),
            Some("https://auth.example.com/media/public/avatars/kevin.png")
        );

        // Rejects dangerous avatar schemes
        assert_eq!(
            normalize_avatar_url("javascript:alert(1)", "https://auth.example.com/"),
            None
        );
        // Accepts HTTPS picture URL
        assert_eq!(
            normalize_avatar_url(
                "https://cdn.example.com/avatar.webp",
                "https://auth.example.com/"
            ),
            Some("https://cdn.example.com/avatar.webp".to_string())
        );
    }

    #[tokio::test]
    async fn full_oidc_es256_discovery_jwks_token_and_userinfo_roundtrip() {
        use axum::{Json, Router, extract::State, routing::{get, post}};
        use ring::rand::SystemRandom;
        use ring::signature::{EcdsaKeyPair, KeyPair};
        use std::collections::HashMap;
        use tokio::net::TcpListener;

        let rng = SystemRandom::new();
        let pkcs8 = EcdsaKeyPair::generate_pkcs8(&signature::ECDSA_P256_SHA256_FIXED_SIGNING, &rng)
            .expect("generate EC P-256 key");
        let key_pair = Arc::new(
            EcdsaKeyPair::from_pkcs8(&signature::ECDSA_P256_SHA256_FIXED_SIGNING, pkcs8.as_ref(), &rng)
                .expect("load EC key"),
        );
        let pub_bytes = key_pair.public_key().as_ref();
        assert_eq!(pub_bytes.len(), 65);
        assert_eq!(pub_bytes[0], 0x04);
        let jwk_x = URL_SAFE_NO_PAD.encode(&pub_bytes[1..33]);
        let jwk_y = URL_SAFE_NO_PAD.encode(&pub_bytes[33..65]);

        let listener = TcpListener::bind("127.0.0.1:0").await.expect("bind");
        let addr = listener.local_addr().expect("local addr");
        let base_url = format!("http://{addr}/application/o/mc-mcp");
        let expected_nonce_cell: Arc<RwLock<String>> = Arc::new(RwLock::new(String::new()));
        let expected_challenge_cell: Arc<RwLock<String>> = Arc::new(RwLock::new(String::new()));

        #[derive(Clone)]
        struct MockState {
            base_url: String,
            jwk_x: String,
            jwk_y: String,
            key_pair: Arc<EcdsaKeyPair>,
            nonce: Arc<RwLock<String>>,
            challenge: Arc<RwLock<String>>,
        }

        let mock_state = MockState {
            base_url: base_url.clone(),
            jwk_x,
            jwk_y,
            key_pair,
            nonce: expected_nonce_cell.clone(),
            challenge: expected_challenge_cell.clone(),
        };

        let app = Router::new()
            .route(
                "/application/o/mc-mcp/.well-known/openid-configuration",
                get(|State(s): State<MockState>| async move {
                    Json(serde_json::json!({
                        "issuer": format!("{}/", s.base_url),
                        "authorization_endpoint": format!("{}/authorize/", s.base_url),
                        "token_endpoint": format!("{}/token/", s.base_url),
                        "userinfo_endpoint": format!("{}/userinfo/", s.base_url),
                        "jwks_uri": format!("{}/jwks/", s.base_url),
                    }))
                }),
            )
            .route(
                "/application/o/mc-mcp/jwks/",
                get(|State(s): State<MockState>| async move {
                    Json(serde_json::json!({
                        "keys": [{
                            "kty": "EC",
                            "crv": "P-256",
                            "use": "sig",
                            "alg": "ES256",
                            "kid": "authentik-ec-1",
                            "x": s.jwk_x,
                            "y": s.jwk_y,
                        }]
                    }))
                }),
            )
            .route(
                "/application/o/mc-mcp/token/",
                post(|State(s): State<MockState>, body: String| async move {
                    let params: HashMap<String, String> = url::form_urlencoded::parse(body.as_bytes())
                        .into_owned()
                        .collect();
                    assert_eq!(params.get("grant_type").map(String::as_str), Some("authorization_code"));
                    assert_eq!(params.get("code").map(String::as_str), Some("test-auth-code"));
                    assert_eq!(params.get("client_id").map(String::as_str), Some("mc-mcp-client"));
                    assert_eq!(params.get("client_secret").map(String::as_str), Some("mc-mcp-secret"));
                    let verifier = params.get("code_verifier").expect("code_verifier");
                    assert_eq!(compute_pkce_s256(verifier), *s.challenge.read().await);

                    let header = URL_SAFE_NO_PAD
                        .encode(br#"{"alg":"ES256","typ":"JWT","kid":"authentik-ec-1"}"#);
                    let payload = serde_json::json!({
                        "iss": format!("{}/", s.base_url),
                        "sub": "authentik-user-42",
                        "aud": "mc-mcp-client",
                        "exp": Utc::now().timestamp() + 300,
                        "nonce": *s.nonce.read().await,
                        "preferred_username": "kevin",
                    });
                    let body_b64 = URL_SAFE_NO_PAD.encode(serde_json::to_vec(&payload).unwrap());
                    let signing_input = format!("{header}.{body_b64}");
                    let rng = SystemRandom::new();
                    let sig = s.key_pair.sign(&rng, signing_input.as_bytes()).unwrap();
                    let id_token = format!("{signing_input}.{}", URL_SAFE_NO_PAD.encode(sig.as_ref()));

                    Json(serde_json::json!({
                        "access_token": "mock-access-token",
                        "token_type": "Bearer",
                        "id_token": id_token,
                    }))
                }),
            )
            .route(
                "/application/o/mc-mcp/userinfo/",
                get(|| async move {
                    Json(serde_json::json!({
                        "sub": "authentik-user-42",
                        "name": "Kevin",
                        "email": "kevin@example.com",
                        "preferred_username": "kevin",
                        "avatar": "/media/public/avatar.png",
                    }))
                }),
            )
            .with_state(mock_state);

        let server = tokio::spawn(async move {
            axum::serve(listener, app).await.unwrap();
        });

        let client = OidcClient::new(OidcConfig {
            issuer_url: base_url.clone(),
            client_id: "mc-mcp-client".to_string(),
            client_secret: Some("mc-mcp-secret".to_string()),
            redirect_uri: Some("http://localhost:8080/api/auth/oidc/callback".to_string()),
            scopes: "openid profile email".to_string(),
            provider_name: "Authentik".to_string(),
        })
        .expect("create OIDC client");

        let auth_req = client
            .build_authorization_request("http://localhost:8080/api/auth/oidc/callback")
            .await
            .expect("build auth url");
        assert!(auth_req.url.contains("code_challenge_method=S256"));
        assert!(auth_req.url.contains("client_id=mc-mcp-client"));

        *expected_nonce_cell.write().await = auth_req.nonce.clone();
        *expected_challenge_cell.write().await = compute_pkce_s256(&auth_req.pkce_verifier);

        let profile = client
            .exchange_and_verify(
                "test-auth-code",
                "http://localhost:8080/api/auth/oidc/callback",
                &auth_req.pkce_verifier,
                &auth_req.nonce,
            )
            .await
            .expect("exchange and verify");

        assert_eq!(profile.subject, "authentik-user-42");
        assert_eq!(profile.name, "Kevin");
        assert_eq!(profile.email.as_deref(), Some("kevin@example.com"));
        assert_eq!(profile.preferred_username.as_deref(), Some("kevin"));
        assert_eq!(
            profile.avatar_url.as_deref(),
            Some(format!("http://{addr}/media/public/avatar.png").as_str())
        );

        server.abort();
    }
}
