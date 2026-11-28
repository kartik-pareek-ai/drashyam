use base64::Engine;
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::path::PathBuf;

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct MovieBoxSession {
    pub token: String,
    pub user_id: Option<String>,
    pub expires_at: Option<u64>,
    pub created_at: u64,
}

impl MovieBoxSession {
    pub fn new(token: String, user_id: Option<String>, expires_at: Option<u64>) -> Self {
        let created_at = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap_or_default()
            .as_secs();
        Self {
            token,
            user_id,
            expires_at,
            created_at,
        }
    }

    pub fn from_token_and_payload(token: String, explicit_uid: Option<String>) -> Self {
        let (jwt_uid, jwt_exp) = parse_jwt_claims(&token);
        let user_id = explicit_uid.or(jwt_uid);
        Self::new(token, user_id, jwt_exp)
    }

    pub fn is_valid(&self) -> bool {
        if self.token.trim().is_empty() {
            return false;
        }
        let now = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap_or_default()
            .as_secs();

        if let Some(exp) = self.expires_at {
            now.saturating_add(60) < exp
        } else {
            now < self.created_at.saturating_add(7 * 24 * 3600)
        }
    }
}

pub fn parse_jwt_claims(token: &str) -> (Option<String>, Option<u64>) {
    let parts: Vec<&str> = token.split('.').collect();
    let Some(&payload_b64) = parts.get(1) else {
        return (None, None);
    };
    let pad_len = (4 - (payload_b64.len() % 4)) % 4;
    let padded = format!("{}{}", payload_b64, "=".repeat(pad_len));

    let decoded = base64::engine::general_purpose::URL_SAFE_NO_PAD
        .decode(payload_b64)
        .or_else(|_| base64::engine::general_purpose::URL_SAFE.decode(&padded))
        .or_else(|_| base64::engine::general_purpose::STANDARD.decode(&padded))
        .ok();

    let Some(bytes) = decoded else {
        return (None, None);
    };

    let Ok(val) = serde_json::from_slice::<Value>(&bytes) else {
        return (None, None);
    };

    let uid = val
        .get("userId")
        .or_else(|| val.get("uid"))
        .or_else(|| val.get("sub"))
        .and_then(|v| {
            v.as_str()
                .map(|s| s.to_string())
                .or_else(|| v.as_i64().map(|n| n.to_string()))
                .or_else(|| v.as_u64().map(|n| n.to_string()))
        });

    let exp = val.get("exp").and_then(|v| {
        if let Some(n) = v.as_u64() {
            Some(n)
        } else if let Some(n) = v.as_i64() {
            Some(n as u64)
        } else if let Some(s) = v.as_str() {
            s.parse::<u64>().ok()
        } else {
            None
        }
    });

    (uid, exp)
}

pub const SESSION_CACHE_FILE: &str = "moviebox_session.bin";

pub fn session_cache_path() -> PathBuf {
    crate::storage::data_dir().map(|d| d.join(SESSION_CACHE_FILE)).unwrap_or_else(|_| std::path::PathBuf::from(SESSION_CACHE_FILE))
}

pub fn load_persisted_session() -> Option<MovieBoxSession> {
    let path = session_cache_path();
    let raw = std::fs::read_to_string(path).ok()?;
    serde_json::from_str(&raw).ok()
}

pub fn save_session(session: &MovieBoxSession) {
    let path = session_cache_path();
    if let Ok(raw) = serde_json::to_string(session) {
        let _ = std::fs::write(path, raw);
    }
}

pub fn clear_persisted_session() {
    let path = session_cache_path();
    let _ = std::fs::remove_file(path);
}
