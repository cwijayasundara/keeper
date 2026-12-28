//! Token auth, roles and actor identity.
use axum::http::Method;
use serde::{Deserialize, Serialize};

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Role {
    Viewer,
    Operator,
    Admin,
}

impl Role {
    pub fn parse(s: &str) -> Option<Role> {
        match s.trim().to_ascii_lowercase().as_str() {
            "viewer" => Some(Role::Viewer),
            "operator" => Some(Role::Operator),
            "admin" => Some(Role::Admin),
            _ => None,
        }
    }
    pub fn name(self) -> &'static str {
        match self {
            Role::Viewer => "viewer",
            Role::Operator => "operator",
            Role::Admin => "admin",
        }
    }
}

/// The caller identity attached to every authenticated request.
#[derive(Clone, Debug, Serialize)]
pub struct Actor {
    pub name: String,
    pub role: Role,
}

impl Actor {
    pub fn local_admin() -> Actor {
        Actor {
            name: "local".into(),
            role: Role::Admin,
        }
    }
}

#[derive(Clone, Debug)]
pub struct TokenEntry {
    pub token: String,
    pub actor: String,
    pub role: Role,
}

/// Configured bearer tokens. Empty = auth disabled (dev mode: every caller is `local`/admin).
#[derive(Clone, Debug, Default)]
pub struct Auth {
    pub entries: Vec<TokenEntry>,
}

impl Auth {
    /// Parse `token:actor:role,token2:actor2:role2` (the token itself may contain ':').
    pub fn parse(spec: &str) -> anyhow::Result<Auth> {
        let mut entries = Vec::new();
        for part in spec.split(',').map(str::trim).filter(|p| !p.is_empty()) {
            let mut it = part.rsplitn(3, ':');
            let role_s = it.next().unwrap_or_default();
            let actor = it.next().unwrap_or_default().trim();
            let token = it.next().unwrap_or_default();
            let role = Role::parse(role_s).ok_or_else(|| {
                anyhow::anyhow!(
                    "invalid role '{role_s}' in auth tokens (use viewer|operator|admin)"
                )
            })?;
            if token.is_empty() || actor.is_empty() {
                anyhow::bail!("auth token entries must be token:actor:role");
            }
            entries.push(TokenEntry {
                token: token.to_string(),
                actor: actor.to_string(),
                role,
            });
        }
        Ok(Auth { entries })
    }

    pub fn enabled(&self) -> bool {
        !self.entries.is_empty()
    }

    /// Constant-time-ish comparison so a wrong token does not short-circuit on prefix.
    pub fn authenticate(&self, token: &str) -> Option<Actor> {
        let given = token.as_bytes();
        let mut matched: Option<&TokenEntry> = None;
        for e in &self.entries {
            let cand = e.token.as_bytes();
            let mut diff = (given.len() ^ cand.len()) as u8;
            let n = given.len().max(cand.len());
            for i in 0..n {
                let a = *given.get(i).unwrap_or(&0);
                let b = *cand.get(i).unwrap_or(&0);
                diff |= a ^ b;
            }
            if diff == 0 {
                matched = Some(e);
            }
        }
        matched.map(|e| Actor {
            name: e.actor.clone(),
            role: e.role,
        })
    }
}

pub fn bearer(header: Option<&str>) -> Option<&str> {
    let h = header?.trim();
    let rest = h
        .strip_prefix("Bearer ")
        .or_else(|| h.strip_prefix("bearer "))?;
    let t = rest.trim();
    if t.is_empty() { None } else { Some(t) }
}

/// Role required for a route, or `None` when the route is public.
pub fn required_role(method: &Method, path: &str) -> Option<Role> {
    if matches!(path, "/api/health" | "/healthz" | "/readyz") {
        return None;
    }
    if path == "/api/audit" {
        return Some(Role::Admin);
    }
    if path == "/api/control/kill" || path == "/api/control/clock" {
        return Some(if method == Method::GET {
            Role::Viewer
        } else {
            Role::Admin
        });
    }
    if path.starts_with("/api/events/") && path.ends_with("/retry") {
        return Some(Role::Admin);
    }
    if path.starts_with("/api/sandboxes/") {
        return Some(Role::Admin);
    }
    if method == Method::GET || method == Method::HEAD || method == Method::OPTIONS {
        return Some(Role::Viewer);
    }
    Some(Role::Operator)
}
