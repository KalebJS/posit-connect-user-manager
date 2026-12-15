use serde::{Deserialize, Serialize};

/// A Posit Connect user.
#[derive(Debug, Clone, Deserialize)]
pub struct User {
    pub guid: String,
    #[serde(default)]
    pub username: String,
    #[serde(default)]
    pub first_name: String,
    #[serde(default)]
    pub last_name: String,
    #[serde(default)]
    pub email: String,
    #[serde(default)]
    pub user_role: String,
    #[serde(default)]
    pub locked: bool,
    #[serde(default)]
    pub confirmed: bool,
    #[serde(default)]
    #[allow(dead_code)]
    pub active_time: Option<String>,
}

impl User {
    /// "First Last", or the username when no name is available.
    pub fn display_name(&self) -> String {
        let name = format!("{} {}", self.first_name.trim(), self.last_name.trim())
            .trim()
            .to_string();
        if name.is_empty() {
            if self.username.is_empty() {
                self.guid.clone()
            } else {
                self.username.clone()
            }
        } else {
            name
        }
    }

    /// "@username", or a short GUID fallback.
    pub fn handle(&self) -> String {
        if self.username.is_empty() {
            let short: String = self.guid.chars().take(8).collect();
            short
        } else {
            format!("@{}", self.username)
        }
    }

    /// "@username (First Last)" or a GUID fallback.
    pub fn label(&self) -> String {
        let username = if self.username.is_empty() {
            self.guid.clone()
        } else {
            format!("@{}", self.username)
        };
        let name = self.display_name();
        if name.is_empty() || name == self.username || name == self.guid {
            username
        } else {
            format!("{} ({})", username, name)
        }
    }

    pub fn sort_key(&self) -> String {
        if self.username.is_empty() {
            self.guid.to_lowercase()
        } else {
            self.username.to_lowercase()
        }
    }

    /// All fields used by the fuzzy filter.
    pub fn search_text(&self) -> String {
        format!(
            "{} {} {} {} {}",
            self.username, self.first_name, self.last_name, self.email, self.user_role
        )
    }
}

/// A Posit Connect content item (application, report, API, ...).
#[derive(Debug, Clone, Deserialize)]
pub struct ContentItem {
    pub guid: String,
    #[serde(default)]
    pub name: String,
    #[serde(default)]
    pub title: Option<String>,
    #[serde(default)]
    pub access_type: Option<String>,
    #[serde(default)]
    pub archived: bool,
    #[serde(default)]
    pub owner_guid: Option<String>,
    #[serde(default)]
    pub app_role: Option<String>,
    #[serde(default)]
    #[allow(dead_code)]
    pub content_category: Option<String>,
    #[serde(default)]
    #[allow(dead_code)]
    pub dashboard_url: Option<String>,
}

impl ContentItem {
    pub fn display_title(&self) -> &str {
        self.title.as_deref().unwrap_or(&self.name)
    }

    pub fn access_type(&self) -> &str {
        self.access_type.as_deref().unwrap_or("unknown")
    }

    /// Whether the configured API key has owner or contributor-level access.
    pub fn is_owner_or_contributor(&self) -> bool {
        self.app_role.as_deref().is_some_and(|role| {
            matches!(
                role.to_ascii_lowercase().as_str(),
                "owner" | "editor" | "contributor"
            )
        })
    }

    pub fn search_text(&self) -> String {
        format!(
            "{} {} {} {}",
            self.display_title(),
            self.name,
            self.owner_guid.as_deref().unwrap_or(""),
            self.access_type()
        )
    }
}

/// A permission entry from `GET /__api__/v1/content/{guid}/permissions`.
#[derive(Debug, Clone, Deserialize, Serialize, PartialEq, Eq)]
pub struct Permission {
    /// Permission entry ID. The owner entry can be synthetic/absent on some
    /// Connect versions, so this is optional.
    #[serde(default)]
    pub id: Option<String>,
    #[serde(default)]
    pub content_guid: Option<String>,
    #[serde(default)]
    pub principal_guid: String,
    #[serde(default)]
    pub principal_type: String,
    #[serde(default)]
    pub role: String,
}

/// Offset-paginated response used by `/v1/users`, `/v1/groups`, etc.
#[derive(Debug, Clone, Deserialize)]
pub struct Paginated<T> {
    #[serde(default)]
    #[allow(dead_code)]
    pub current_page: i64,
    #[serde(default)]
    pub total: i64,
    pub results: Vec<T>,
}

#[cfg(test)]
mod tests {
    use super::*;

    fn user() -> User {
        User {
            guid: "guid-1".into(),
            username: "jdoe".into(),
            first_name: "Jon".into(),
            last_name: "Doe".into(),
            email: "jon@example.com".into(),
            user_role: "publisher".into(),
            locked: false,
            confirmed: true,
            active_time: None,
        }
    }

    #[test]
    fn user_label_includes_username_and_name() {
        assert_eq!(user().label(), "@jdoe (Jon Doe)");
    }

    #[test]
    fn user_handle_uses_username_or_short_guid() {
        assert_eq!(user().handle(), "@jdoe");
        let mut u = user();
        u.username.clear();
        assert_eq!(u.handle(), "guid-1");
    }

    #[test]
    fn user_label_falls_back_to_username_without_name() {
        let mut u = user();
        u.first_name.clear();
        u.last_name.clear();
        assert_eq!(u.label(), "@jdoe");
    }

    #[test]
    fn user_label_falls_back_to_guid_without_username() {
        let mut u = user();
        u.username.clear();
        u.first_name.clear();
        u.last_name.clear();
        assert_eq!(u.label(), "guid-1");
    }

    #[test]
    fn user_search_text_contains_all_fields() {
        let text = user().search_text();
        for needle in ["jdoe", "Jon", "Doe", "jon@example.com", "publisher"] {
            assert!(text.contains(needle), "missing {needle} in {text}");
        }
    }

    #[test]
    fn content_title_falls_back_to_name() {
        let item = ContentItem {
            guid: "c1".into(),
            name: "quarterly-report".into(),
            title: None,
            access_type: None,
            archived: false,
            owner_guid: None,
            app_role: None,
            content_category: None,
            dashboard_url: None,
        };
        assert_eq!(item.display_title(), "quarterly-report");
        assert_eq!(item.access_type(), "unknown");
    }

    #[test]
    fn permission_allows_missing_id() {
        let p: Permission = serde_json::from_str(
            r#"{"principal_guid":"u1","principal_type":"user","role":"owner"}"#,
        )
        .unwrap();
        assert_eq!(p.id, None);
        assert_eq!(p.role, "owner");
    }

    #[test]
    fn permission_parses_full_entry() {
        let p: Permission = serde_json::from_str(
            r#"{"id":"412","content_guid":"c1","principal_guid":"u1","principal_type":"user","role":"viewer"}"#,
        )
        .unwrap();
        assert_eq!(p.id.as_deref(), Some("412"));
        assert_eq!(p.content_guid.as_deref(), Some("c1"));
        assert_eq!(p.principal_type, "user");
    }

    #[test]
    fn paginated_response_parses() {
        let page: Paginated<User> = serde_json::from_str(
            r#"{"current_page":1,"total":1,"results":[{"guid":"g","username":"u"}]}"#,
        )
        .unwrap();
        assert_eq!(page.total, 1);
        assert_eq!(page.results.len(), 1);
    }

    #[test]
    fn paginated_response_defaults_missing_metadata() {
        let page: Paginated<User> =
            serde_json::from_str(r#"{"results":[{"guid":"g","username":"u"}]}"#).unwrap();
        assert_eq!(page.current_page, 0);
        assert_eq!(page.total, 0);
        assert_eq!(page.results.len(), 1);
    }
}
