use super::types::{ContentItem, Paginated, Permission, User};
use crate::error::AppError;
use reqwest::StatusCode;
use serde::de::DeserializeOwned;
use std::sync::Arc;

const PAGE_SIZE: u32 = 500;
const MAX_PAGES: u32 = 100;

#[derive(Clone)]
pub struct ConnectClient {
    inner: Arc<ClientInner>,
}

struct ClientInner {
    client: reqwest::Client,
    base_url: String,
    api_key: String,
}

/// Normalize a user-supplied server URL to a base ending in `/__api__`.
///
/// Accepts `https://connect.example.com`, `https://connect.example.com/__api__`,
/// and (for convenience) `https://connect.example.com/__api__/v1`.
pub fn normalize_base_url(input: &str) -> String {
    let trimmed = input.trim().trim_end_matches('/');
    if trimmed.is_empty() {
        return String::new();
    }
    let trimmed = trimmed.strip_suffix("/v1").unwrap_or(trimmed);
    if trimmed.ends_with("/__api__") {
        trimmed.to_string()
    } else {
        format!("{trimmed}/__api__")
    }
}

pub fn parse_list<T: DeserializeOwned>(text: &str, what: &str) -> Result<Vec<T>, AppError> {
    if let Ok(items) = serde_json::from_str::<Vec<T>>(text) {
        return Ok(items);
    }
    if let Ok(page) = serde_json::from_str::<Paginated<T>>(text) {
        return Ok(page.results);
    }
    Err(AppError::Api(format!(
        "Unexpected {} response: {}",
        what,
        truncate(text.trim(), 300)
    )))
}

fn truncate(text: &str, max: usize) -> String {
    if text.chars().count() <= max {
        text.to_string()
    } else {
        let mut out: String = text.chars().take(max).collect();
        out.push('…');
        out
    }
}

fn api_error(status: StatusCode, body: &str, context: &str) -> AppError {
    let detail = truncate(body.trim(), 240);
    let hint = match status.as_u16() {
        401 => "check that the API key is valid",
        403 => "the API key role lacks permission, or you do not own/collaborate on this content",
        404 => "check the server URL and content GUID",
        _ => "",
    };
    let mut message = format!("{} failed: HTTP {}", context, status);
    if !detail.is_empty() {
        message.push_str(" — ");
        message.push_str(&detail);
    }
    if !hint.is_empty() {
        message.push_str(" (");
        message.push_str(hint);
        message.push(')');
    }
    AppError::Api(message)
}

impl ConnectClient {
    pub fn new(base_url: impl Into<String>, api_key: impl Into<String>) -> Self {
        let base_url = normalize_base_url(&base_url.into());
        Self {
            inner: Arc::new(ClientInner {
                client: build_http_client(),
                base_url,
                api_key: api_key.into(),
            }),
        }
    }

    fn auth_header(&self) -> String {
        format!("Key {}", self.inner.api_key)
    }

    fn url(&self, path: &str) -> String {
        format!("{}{}", self.inner.base_url, path)
    }

    async fn get_text(&self, path: &str, context: &str) -> Result<String, AppError> {
        let resp = self
            .inner
            .client
            .get(self.url(path))
            .header("Authorization", self.auth_header())
            .send()
            .await?;
        self.handle_response(resp, context).await
    }

    async fn handle_response(
        &self,
        resp: reqwest::Response,
        context: &str,
    ) -> Result<String, AppError> {
        let status = resp.status();
        if status.is_success() {
            return Ok(resp.text().await?);
        }
        let body = resp.text().await.unwrap_or_default();
        Err(api_error(status, &body, context))
    }

    async fn get_paginated<T: DeserializeOwned>(
        &self,
        path: &str,
        what: &str,
    ) -> Result<Vec<T>, AppError> {
        let mut page_number = 1u32;
        let mut collected: Vec<T> = Vec::new();

        loop {
            let resp = self
                .inner
                .client
                .get(self.url(path))
                .query(&[
                    ("page_number", page_number.to_string()),
                    ("page_size", PAGE_SIZE.to_string()),
                ])
                .header("Authorization", self.auth_header())
                .send()
                .await?;

            let text = self
                .handle_response(resp, &format!("listing {}", what))
                .await?;

            // Newer/older Connect versions use either a plain array or an
            // offset-paginated wrapper for list endpoints.
            if let Ok(items) = serde_json::from_str::<Vec<T>>(&text) {
                collected.extend(items);
                break;
            }

            let page: Paginated<T> = serde_json::from_str(&text).map_err(|_| {
                AppError::Api(format!(
                    "Unexpected {} response: {}",
                    what,
                    truncate(text.trim(), 300)
                ))
            })?;

            let page_len = page.results.len();
            collected.extend(page.results);

            if page.total > 0 && collected.len() as i64 >= page.total {
                break;
            }
            if page_len == 0 {
                break;
            }

            page_number += 1;
            if page_number > MAX_PAGES {
                return Err(AppError::Api(format!(
                    "Stopped after {} pages of {}; the list may be incomplete",
                    MAX_PAGES, what
                )));
            }
        }

        Ok(collected)
    }

    pub async fn list_users(&self) -> Result<Vec<User>, AppError> {
        self.get_paginated("/v1/users", "users").await
    }

    pub async fn list_content(&self) -> Result<Vec<ContentItem>, AppError> {
        let text = self.get_text("/v1/content", "listing content").await?;
        parse_list(&text, "content")
    }

    pub async fn list_permissions(&self, content_guid: &str) -> Result<Vec<Permission>, AppError> {
        let path = format!("/v1/content/{}/permissions", content_guid);
        let text = self
            .get_text(&path, &format!("listing permissions for {}", content_guid))
            .await?;
        parse_list(&text, "permissions")
    }

    pub async fn add_permission(
        &self,
        content_guid: &str,
        principal_guid: &str,
        role: &str,
    ) -> Result<Permission, AppError> {
        let path = format!("/v1/content/{}/permissions", content_guid);
        let body = serde_json::json!({
            "principal_guid": principal_guid,
            "principal_type": "user",
            "role": role,
            "send_email": false,
        });
        let resp = self
            .inner
            .client
            .post(self.url(&path))
            .header("Authorization", self.auth_header())
            .json(&body)
            .send()
            .await?;
        let text = self
            .handle_response(resp, &format!("adding permission to {}", content_guid))
            .await?;
        serde_json::from_str(&text).map_err(|e| {
            AppError::Api(format!(
                "Unexpected add-permission response for {}: {}",
                content_guid, e
            ))
        })
    }

    pub async fn update_permission(
        &self,
        content_guid: &str,
        permission_id: &str,
        principal_guid: &str,
        role: &str,
    ) -> Result<Permission, AppError> {
        let path = format!("/v1/content/{}/permissions/{}", content_guid, permission_id);
        let body = serde_json::json!({
            "principal_guid": principal_guid,
            "principal_type": "user",
            "role": role,
        });
        let resp = self
            .inner
            .client
            .put(self.url(&path))
            .header("Authorization", self.auth_header())
            .json(&body)
            .send()
            .await?;
        let text = self
            .handle_response(
                resp,
                &format!("updating permission {} on {}", permission_id, content_guid),
            )
            .await?;
        serde_json::from_str(&text).map_err(|e| {
            AppError::Api(format!(
                "Unexpected update-permission response for {}: {}",
                content_guid, e
            ))
        })
    }

    pub async fn delete_permission(
        &self,
        content_guid: &str,
        permission_id: &str,
    ) -> Result<(), AppError> {
        let path = format!("/v1/content/{}/permissions/{}", content_guid, permission_id);
        let resp = self
            .inner
            .client
            .delete(self.url(&path))
            .header("Authorization", self.auth_header())
            .send()
            .await?;

        // Deleting an already-removed permission is idempotent for the caller.
        if resp.status() == StatusCode::NOT_FOUND {
            return Ok(());
        }
        self.handle_response(
            resp,
            &format!(
                "removing permission {} from {}",
                permission_id, content_guid
            ),
        )
        .await?;
        Ok(())
    }

    pub async fn set_access_type(
        &self,
        content_guid: &str,
        access_type: &str,
    ) -> Result<(), AppError> {
        let path = format!("/v1/content/{}", content_guid);
        let body = serde_json::json!({ "access_type": access_type });
        let resp = self
            .inner
            .client
            .patch(self.url(&path))
            .header("Authorization", self.auth_header())
            .json(&body)
            .send()
            .await?;
        self.handle_response(resp, &format!("changing access type for {}", content_guid))
            .await?;
        Ok(())
    }
}

fn build_http_client() -> reqwest::Client {
    let mut builder = reqwest::Client::builder().timeout(std::time::Duration::from_secs(30));

    // Trust a corporate CA bundle when configured.
    if let Ok(path) = std::env::var("SSL_CERT_FILE") {
        if let Ok(pem) = std::fs::read(&path) {
            if let Ok(cert) = reqwest::Certificate::from_pem(&pem) {
                builder = builder.add_root_certificate(cert);
            }
        }
    }

    if let Ok(dir) = std::env::var("SSL_CERT_DIR") {
        if let Ok(entries) = std::fs::read_dir(&dir) {
            for entry in entries.flatten() {
                let path = entry.path();
                if path.extension().and_then(|s| s.to_str()) == Some("pem") {
                    if let Ok(pem) = std::fs::read(&path) {
                        if let Ok(cert) = reqwest::Certificate::from_pem(&pem) {
                            builder = builder.add_root_certificate(cert);
                        }
                    }
                }
            }
        }
    }

    builder.build().expect("failed to build reqwest client")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn base_url_appends_api_prefix() {
        assert_eq!(
            normalize_base_url("https://connect.example.com"),
            "https://connect.example.com/__api__"
        );
        assert_eq!(
            normalize_base_url("https://connect.example.com/"),
            "https://connect.example.com/__api__"
        );
        assert_eq!(
            normalize_base_url("https://connect.example.com/__api__/"),
            "https://connect.example.com/__api__"
        );
        assert_eq!(
            normalize_base_url("https://connect.example.com/__api__/v1/"),
            "https://connect.example.com/__api__"
        );
    }

    #[test]
    fn base_url_empty_stays_empty() {
        assert_eq!(normalize_base_url(""), "");
        assert_eq!(normalize_base_url("   "), "");
    }

    #[test]
    fn parse_list_accepts_plain_array() {
        let items: Vec<User> = parse_list(r#"[{"guid":"g","username":"u"}]"#, "users").unwrap();
        assert_eq!(items.len(), 1);
        assert_eq!(items[0].username, "u");
    }

    #[test]
    fn parse_list_accepts_paginated_wrapper() {
        let items: Vec<User> = parse_list(
            r#"{"current_page":1,"total":1,"results":[{"guid":"g","username":"u"}]}"#,
            "users",
        )
        .unwrap();
        assert_eq!(items.len(), 1);
    }

    #[test]
    fn parse_list_rejects_unexpected_shape() {
        let err = parse_list::<User>(r#"{"unexpected":true}"#, "users").unwrap_err();
        assert!(err.to_string().contains("Unexpected users response"));
    }

    #[test]
    fn forbidden_error_mentions_api_key_permission() {
        let err = api_error(StatusCode::FORBIDDEN, "denied", "listing users");
        let msg = err.to_string();
        assert!(msg.contains("HTTP 403"), "{msg}");
        assert!(msg.contains("API key role lacks permission"), "{msg}");
    }

    #[test]
    fn not_found_error_mentions_guid() {
        let err = api_error(StatusCode::NOT_FOUND, "", "listing content");
        let msg = err.to_string();
        assert!(msg.contains("HTTP 404"), "{msg}");
        assert!(msg.contains("content GUID"), "{msg}");
    }

    #[test]
    fn error_body_is_truncated() {
        let body = "x".repeat(1000);
        let err = api_error(StatusCode::INTERNAL_SERVER_ERROR, &body, "listing users");
        let msg = err.to_string();
        assert!(msg.chars().count() < 400, "message too long: {}", msg.len());
    }
}

#[cfg(test)]
mod http_tests {
    use super::*;
    use serde_json::json;
    use wiremock::matchers::{body_json, header, method, path, query_param};
    use wiremock::{Mock, MockServer, ResponseTemplate};

    fn user_json(guid: &str, username: &str) -> serde_json::Value {
        json!({
            "guid": guid,
            "username": username,
            "first_name": "Test",
            "last_name": "User",
            "email": format!("{}@example.com", username),
            "user_role": "publisher",
            "locked": false,
            "confirmed": true
        })
    }

    #[tokio::test]
    async fn list_users_follows_pagination_until_total() {
        let server = MockServer::start().await;

        Mock::given(method("GET"))
            .and(path("/__api__/v1/users"))
            .and(query_param("page_number", "1"))
            .and(query_param("page_size", "500"))
            .and(header("Authorization", "Key test-key"))
            .respond_with(ResponseTemplate::new(200).set_body_json(json!({
                "current_page": 1,
                "total": 2,
                "results": [user_json("u1", "alice")]
            })))
            .mount(&server)
            .await;

        Mock::given(method("GET"))
            .and(path("/__api__/v1/users"))
            .and(query_param("page_number", "2"))
            .and(query_param("page_size", "500"))
            .respond_with(ResponseTemplate::new(200).set_body_json(json!({
                "current_page": 2,
                "total": 2,
                "results": [user_json("u2", "bob")]
            })))
            .mount(&server)
            .await;

        let client = ConnectClient::new(server.uri(), "test-key");
        let users = client.list_users().await.unwrap();
        assert_eq!(users.len(), 2);
        assert_eq!(users[0].username, "alice");
        assert_eq!(users[1].username, "bob");
    }

    #[tokio::test]
    async fn list_content_accepts_plain_array() {
        let server = MockServer::start().await;
        Mock::given(method("GET"))
            .and(path("/__api__/v1/content"))
            .respond_with(ResponseTemplate::new(200).set_body_json(json!([
                {
                    "guid": "c1",
                    "name": "sales",
                    "title": "Sales",
                    "access_type": "acl"
                }
            ])))
            .mount(&server)
            .await;

        let client = ConnectClient::new(server.uri(), "key");
        let content = client.list_content().await.unwrap();
        assert_eq!(content.len(), 1);
        assert_eq!(content[0].display_title(), "Sales");
    }

    #[tokio::test]
    async fn add_permission_sends_user_principal_and_records_response_id() {
        let server = MockServer::start().await;
        Mock::given(method("POST"))
            .and(path("/__api__/v1/content/c1/permissions"))
            .and(header("Authorization", "Key key"))
            .and(body_json(json!({
                "principal_guid": "u1",
                "principal_type": "user",
                "role": "viewer",
                "send_email": false
            })))
            .respond_with(ResponseTemplate::new(201).set_body_json(json!({
                "id": "42",
                "content_guid": "c1",
                "principal_guid": "u1",
                "principal_type": "user",
                "role": "viewer"
            })))
            .mount(&server)
            .await;

        let client = ConnectClient::new(server.uri(), "key");
        let permission = client.add_permission("c1", "u1", "viewer").await.unwrap();
        assert_eq!(permission.id.as_deref(), Some("42"));
        assert_eq!(permission.role, "viewer");
    }

    #[tokio::test]
    async fn update_permission_sends_role_and_parses_response() {
        let server = MockServer::start().await;
        Mock::given(method("PUT"))
            .and(path("/__api__/v1/content/c1/permissions/42"))
            .and(body_json(json!({
                "principal_guid": "u1",
                "principal_type": "user",
                "role": "owner"
            })))
            .respond_with(ResponseTemplate::new(200).set_body_json(json!({
                "id": "42",
                "content_guid": "c1",
                "principal_guid": "u1",
                "principal_type": "user",
                "role": "owner"
            })))
            .mount(&server)
            .await;

        let client = ConnectClient::new(server.uri(), "key");
        let permission = client
            .update_permission("c1", "42", "u1", "owner")
            .await
            .unwrap();
        assert_eq!(permission.role, "owner");
    }

    #[tokio::test]
    async fn delete_permission_treats_404_as_success() {
        let server = MockServer::start().await;
        Mock::given(method("DELETE"))
            .and(path("/__api__/v1/content/c1/permissions/42"))
            .respond_with(ResponseTemplate::new(404).set_body_json(json!({
                "error": "Permission not found"
            })))
            .mount(&server)
            .await;

        let client = ConnectClient::new(server.uri(), "key");
        client.delete_permission("c1", "42").await.unwrap();
    }

    #[tokio::test]
    async fn set_access_type_sends_patch_body() {
        let server = MockServer::start().await;
        Mock::given(method("PATCH"))
            .and(path("/__api__/v1/content/c1"))
            .and(body_json(json!({"access_type": "acl"})))
            .respond_with(ResponseTemplate::new(200).set_body_json(json!({
                "guid": "c1",
                "name": "sales",
                "access_type": "acl"
            })))
            .mount(&server)
            .await;

        let client = ConnectClient::new(server.uri(), "key");
        client.set_access_type("c1", "acl").await.unwrap();
    }

    #[tokio::test]
    async fn list_permissions_reports_forbidden_helpfully() {
        let server = MockServer::start().await;
        Mock::given(method("GET"))
            .and(path("/__api__/v1/content/c1/permissions"))
            .respond_with(ResponseTemplate::new(403).set_body_string("denied"))
            .mount(&server)
            .await;

        let client = ConnectClient::new(server.uri(), "key");
        let error = client.list_permissions("c1").await.unwrap_err().to_string();
        assert!(error.contains("HTTP 403"), "{error}");
        assert!(error.contains("API key role lacks permission"), "{error}");
    }
}
