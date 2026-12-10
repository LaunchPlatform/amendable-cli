//! Blocking HTTP client for the Amendable v1 API.

use std::fmt;
use std::time::Duration;

use serde_json::Value;

use crate::error::Error;

const USER_AGENT: &str = concat!("amendable-cli/", env!("CARGO_PKG_VERSION"));

/// Per-request HTTP timeout; matches typical CLI interactive patience without hanging CI.
const REQUEST_TIMEOUT: Duration = Duration::from_secs(30);

/// Authentication mode for an API request.
#[non_exhaustive]
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Auth {
    /// Send the request without an `Authorization` header.
    None,
    /// Send the configured access token as `Authorization: Bearer <token>`.
    Bearer,
}

/// Controls whether webhook delivery listings include full event payloads.
#[non_exhaustive]
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DeliveryPayload {
    /// Omit full webhook delivery payloads from the response.
    Omit,
    /// Include full webhook delivery payloads in the response.
    Include,
}

/// Blocking client for the Amendable HTTP API.
pub struct Client {
    api_url: String,
    token: Option<String>,
    http: reqwest::blocking::Client,
}

const _: () = {
    const fn assert_send_sync<T: Send + Sync>() {}
    assert_send_sync::<Client>();
};

impl fmt::Debug for Client {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Client")
            .field("api_url", &self.api_url)
            .field("token", &self.token.as_ref().map(|_| "[REDACTED]"))
            .finish_non_exhaustive()
    }
}

impl Client {
    /// Builds a new API client targeting `api_url` with an optional Bearer access token.
    ///
    /// # Errors
    ///
    /// Returns [`Error::Http`] if the underlying `reqwest` client cannot be initialized.
    pub fn new(api_url: &str, token: Option<&str>) -> Result<Self, Error> {
        let http = reqwest::blocking::Client::builder()
            .timeout(REQUEST_TIMEOUT)
            .user_agent(USER_AGENT)
            .build()?;
        Ok(Self {
            api_url: api_url.trim_end_matches('/').to_string(),
            token: token.map(str::to_string),
            http,
        })
    }

    fn headers(&self, auth: Auth) -> Result<reqwest::header::HeaderMap, Error> {
        let mut headers = reqwest::header::HeaderMap::new();
        headers.insert(
            reqwest::header::ACCEPT,
            reqwest::header::HeaderValue::from_static("application/json"),
        );
        match auth {
            Auth::None => {}
            Auth::Bearer => {
                let token = self.token.as_deref().ok_or(Error::NotLoggedIn)?;
                headers.insert(
                    reqwest::header::AUTHORIZATION,
                    reqwest::header::HeaderValue::from_str(&format!("Bearer {token}"))
                        .map_err(|err| Error::message(err.to_string()))?,
                );
            }
        }
        Ok(headers)
    }

    /// Sends an HTTP request to `path` under the configured API base URL.
    ///
    /// # Errors
    ///
    /// Returns [`Error::NotLoggedIn`] if `auth` is [`Auth::Bearer`] and no token is configured,
    /// [`Error::Http`] on transport failure, [`Error::Api`] when the status code is not in
    /// `expected`, or [`Error::Json`] if a non-empty response body is not valid JSON.
    pub fn request(
        &self,
        method: reqwest::Method,
        path: &str,
        auth: Auth,
        json: Option<&Value>,
        query: &[(&str, String)],
        expected: &[u16],
    ) -> Result<Value, Error> {
        let url = format!("{}{path}", self.api_url);
        let mut builder = self.http.request(method, url).headers(self.headers(auth)?);
        if !query.is_empty() {
            builder = builder.query(query);
        }
        if let Some(body) = json {
            builder = builder.json(body);
        }
        let response = builder.send()?;
        let status = response.status();
        let status_code = status.as_u16();
        if !expected.contains(&status_code) {
            let detail = match response.json::<Value>() {
                Ok(payload) => detail_from_body(&payload),
                Err(_) => "request failed".to_string(),
            };
            return Err(Error::api(status_code, detail));
        }
        if status == reqwest::StatusCode::NO_CONTENT {
            return Ok(Value::Null);
        }
        let bytes = response.bytes()?;
        if bytes.is_empty() {
            return Ok(Value::Null);
        }
        Ok(serde_json::from_slice(&bytes)?)
    }

    /// Starts a browser-based login grant session for `hostname`.
    ///
    /// # Errors
    ///
    /// Returns an error on transport failure, non-201 API status, or invalid JSON response.
    pub fn create_auth_session(&self, hostname: &str) -> Result<Value, Error> {
        self.request(
            reqwest::Method::POST,
            "/v1/auth/sessions",
            Auth::None,
            Some(&serde_json::json!({ "hostname": hostname })),
            &[],
            &[201],
        )
    }

    /// Polls an existing login grant session until the user grants access.
    ///
    /// # Errors
    ///
    /// Returns an error on transport failure, unexpected API status, or invalid JSON response.
    pub fn poll_auth_session(&self, session_id: &str, secret_token: &str) -> Result<Value, Error> {
        self.request(
            reqwest::Method::GET,
            &format!("/v1/auth/sessions/{session_id}/poll"),
            Auth::None,
            None,
            &[("secret_token", secret_token.to_string())],
            &[200, 202],
        )
    }

    /// Lists repositories visible to the configured access token.
    ///
    /// # Errors
    ///
    /// Returns [`Error::NotLoggedIn`] if no token is configured, or an API/transport error.
    pub fn list_repositories(&self) -> Result<Value, Error> {
        self.request(
            reqwest::Method::GET,
            "/v1/repositories",
            Auth::Bearer,
            None,
            &[],
            &[200],
        )
    }

    /// Creates a repository with an optional description and BYO storage bucket ID.
    ///
    /// # Errors
    ///
    /// Returns [`Error::NotLoggedIn`] if no token is configured, or an API/transport error.
    pub fn create_repository(
        &self,
        name: &str,
        description: Option<&str>,
        storage_bucket_id: Option<&str>,
    ) -> Result<Value, Error> {
        let mut body = serde_json::Map::new();
        body.insert("name".into(), Value::String(name.to_string()));
        if let Some(description) = description.filter(|v| !v.is_empty()) {
            body.insert("description".into(), Value::String(description.to_string()));
        }
        if let Some(storage_bucket_id) = storage_bucket_id.filter(|v| !v.is_empty()) {
            body.insert(
                "storage_bucket_id".into(),
                Value::String(storage_bucket_id.to_string()),
            );
        }
        self.request(
            reqwest::Method::POST,
            "/v1/repositories",
            Auth::Bearer,
            Some(&Value::Object(body)),
            &[],
            &[201],
        )
    }

    /// Fetches metadata for a single repository `username/name`.
    ///
    /// # Errors
    ///
    /// Returns [`Error::NotLoggedIn`] if no token is configured, or an API/transport error.
    pub fn get_repository(&self, username: &str, name: &str) -> Result<Value, Error> {
        self.request(
            reqwest::Method::GET,
            &format!("/v1/repos/{username}/{name}"),
            Auth::Bearer,
            None,
            &[],
            &[200],
        )
    }

    /// Deletes the repository `username/name`.
    ///
    /// # Errors
    ///
    /// Returns [`Error::NotLoggedIn`] if no token is configured, or an API/transport error.
    pub fn delete_repository(&self, username: &str, name: &str) -> Result<(), Error> {
        self.request(
            reqwest::Method::DELETE,
            &format!("/v1/repos/{username}/{name}"),
            Auth::Bearer,
            None,
            &[],
            &[204],
        )?;
        Ok(())
    }

    /// Retrieves repository, storage, and monthly transfer usage for the account.
    ///
    /// # Errors
    ///
    /// Returns [`Error::NotLoggedIn`] if no token is configured, or an API/transport error.
    pub fn get_usage(&self) -> Result<Value, Error> {
        self.request(
            reqwest::Method::GET,
            "/v1/account/usage",
            Auth::Bearer,
            None,
            &[],
            &[200],
        )
    }

    /// Lists access tokens for the authenticated account.
    ///
    /// # Errors
    ///
    /// Returns [`Error::NotLoggedIn`] if no token is configured, or an API/transport error.
    pub fn list_access_tokens(&self) -> Result<Value, Error> {
        self.request(
            reqwest::Method::GET,
            "/v1/access-tokens",
            Auth::Bearer,
            None,
            &[],
            &[200],
        )
    }

    /// Creates a new access token with the requested scope, grants, and optional repository IDs.
    ///
    /// # Errors
    ///
    /// Returns [`Error::NotLoggedIn`] if no token is configured, or an API/transport error.
    pub fn create_access_token(
        &self,
        name: Option<&str>,
        scope: &str,
        grants: &[String],
        repository_ids: Option<&[String]>,
    ) -> Result<Value, Error> {
        let mut body = serde_json::json!({
            "name": name,
            "scope": scope,
            "grants": grants,
        });
        if let Some(ids) = repository_ids.filter(|v| !v.is_empty()) {
            body["repository_ids"] = serde_json::json!(ids);
        }
        self.request(
            reqwest::Method::POST,
            "/v1/access-tokens",
            Auth::Bearer,
            Some(&body),
            &[],
            &[201],
        )
    }

    /// Revokes the access token identified by `token_id`.
    ///
    /// # Errors
    ///
    /// Returns [`Error::NotLoggedIn`] if no token is configured, or an API/transport error.
    pub fn delete_access_token(&self, token_id: &str) -> Result<(), Error> {
        self.request(
            reqwest::Method::DELETE,
            &format!("/v1/access-tokens/{token_id}"),
            Auth::Bearer,
            None,
            &[],
            &[204],
        )?;
        Ok(())
    }

    /// Lists account webhooks.
    ///
    /// # Errors
    ///
    /// Returns [`Error::NotLoggedIn`] if no token is configured, or an API/transport error.
    pub fn list_webhooks(&self) -> Result<Value, Error> {
        self.request(
            reqwest::Method::GET,
            "/v1/webhooks",
            Auth::Bearer,
            None,
            &[],
            &[200],
        )
    }

    /// Creates an active webhook subscribed to `events` at `url`.
    ///
    /// # Errors
    ///
    /// Returns [`Error::NotLoggedIn`] if no token is configured, or an API/transport error.
    pub fn create_webhook(&self, url: &str, events: &[String]) -> Result<Value, Error> {
        self.request(
            reqwest::Method::POST,
            "/v1/webhooks",
            Auth::Bearer,
            Some(&serde_json::json!({
                "url": url,
                "events": events,
                "active": true,
            })),
            &[],
            &[201],
        )
    }

    /// Queues a synthetic `ping` delivery for `webhook_id`.
    ///
    /// # Errors
    ///
    /// Returns [`Error::NotLoggedIn`] if no token is configured, or an API/transport error.
    pub fn ping_webhook(&self, webhook_id: &str) -> Result<Value, Error> {
        self.request(
            reqwest::Method::POST,
            &format!("/v1/webhooks/{webhook_id}/ping"),
            Auth::Bearer,
            None,
            &[],
            &[202],
        )
    }

    /// Deletes the webhook identified by `webhook_id`.
    ///
    /// # Errors
    ///
    /// Returns [`Error::NotLoggedIn`] if no token is configured, or an API/transport error.
    pub fn delete_webhook(&self, webhook_id: &str) -> Result<(), Error> {
        self.request(
            reqwest::Method::DELETE,
            &format!("/v1/webhooks/{webhook_id}"),
            Auth::Bearer,
            None,
            &[],
            &[204],
        )?;
        Ok(())
    }

    /// Lists recent deliveries for `webhook_id`, optionally including event payloads.
    ///
    /// # Errors
    ///
    /// Returns [`Error::NotLoggedIn`] if no token is configured, or an API/transport error.
    pub fn list_webhook_deliveries(
        &self,
        webhook_id: &str,
        payload: DeliveryPayload,
    ) -> Result<Value, Error> {
        let include = match payload {
            DeliveryPayload::Include => "true",
            DeliveryPayload::Omit => "false",
        };
        self.request(
            reqwest::Method::GET,
            &format!("/v1/webhooks/{webhook_id}/deliveries"),
            Auth::Bearer,
            None,
            &[("include_payload", include.to_string())],
            &[200],
        )
    }

    /// Exchanges an external OIDC ID token for a short-lived Amendable access token.
    ///
    /// # Errors
    ///
    /// Returns an error on transport failure, non-200 API status, or invalid JSON response.
    pub fn exchange_oidc_token(&self, id_token: &str) -> Result<Value, Error> {
        self.request(
            reqwest::Method::POST,
            "/v1/oidc/token",
            Auth::None,
            Some(&serde_json::json!({ "id_token": id_token })),
            &[],
            &[200],
        )
    }
}

fn detail_from_body(payload: &Value) -> String {
    match payload.get("detail") {
        Some(Value::String(text)) => text.clone(),
        Some(other) => other.to_string(),
        None => payload.to_string(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn debug_redacts_token() {
        let client = Client::new("https://api.amendable.io", Some("secret-bearer-token"))
            .expect("build client");
        let rendered = format!("{client:?}");
        assert!(
            !rendered.contains("secret-bearer-token"),
            "Client Debug must not leak token: {rendered}"
        );
        assert!(
            rendered.contains("[REDACTED]"),
            "Client Debug should indicate token presence: {rendered}"
        );
    }

    #[test]
    fn detail_from_body_extracts_string_or_fallback() {
        assert_eq!(
            detail_from_body(&serde_json::json!({"detail": "Repo not found"})),
            "Repo not found",
            "string detail should be unwrapped without quotes"
        );
        assert_eq!(
            detail_from_body(&serde_json::json!({"detail": ["a", "b"]})),
            "[\"a\",\"b\"]",
            "non-string detail should serialize as JSON"
        );
        assert_eq!(
            detail_from_body(&serde_json::json!({"error": "oops"})),
            "{\"error\":\"oops\"}",
            "missing detail should serialize whole body"
        );
    }
}
