//! Storage for cloud app sign-ins (OAuth). A remote client is a `mcp_client_token` row with
//! `kind = 'remote'`, so scopes, client exclusion and Revoke work as for a local client. Its
//! `token_hash` and `token_salt` hold a random value no `kmcp_` secret can match, so it can never
//! authenticate through the local path. Codes and tokens live in `mcp_oauth_code` and
//! `mcp_oauth_token`, hashed with SHA-256. Neither table is synced or backed up.

use rusqlite::{params, OptionalExtension};
use sha2::{Digest, Sha256};

use crate::Store;

#[derive(Debug, Clone, PartialEq)]
pub struct NewOauthCode {
    pub code_hash: String,
    pub client_id: i64,
    pub code_challenge: String,
    pub redirect_uri: String,
    pub scopes: Vec<String>,
    pub expires_at_unix_ms: i64,
}

#[derive(Debug, Clone, PartialEq)]
pub struct OauthCode {
    pub client_id: i64,
    pub code_challenge: String,
    pub redirect_uri: String,
    pub scopes: Vec<String>,
    pub expires_at_unix_ms: i64,
}

/// `kind` is `"access"` or `"refresh"`.
#[derive(Debug, Clone, PartialEq)]
pub struct NewOauthToken {
    pub token_hash: String,
    pub client_id: i64,
    pub kind: String,
    pub family: String,
    pub expires_at_unix_ms: i64,
}

#[derive(Debug, Clone, PartialEq)]
pub enum RefreshUse {
    Ok { client_id: i64, family: String },
    /// The token was used before: the client is revoked.
    Reused { client_id: i64 },
    Unknown,
}

/// A signed-in cloud app, for the settings card.
#[derive(Debug, Clone, PartialEq)]
pub struct RemoteClient {
    pub id: i64,
    pub name: String,
    pub scopes: Vec<String>,
    pub redirect_uris: Vec<String>,
    pub token_endpoint_auth_method: String,
    pub created_at_unix_ms: i64,
    pub approved_at_unix_ms: Option<i64>,
    pub revoked_at_unix_ms: Option<i64>,
}

fn random_hex() -> String {
    use rand::RngCore;
    let mut b = [0u8; 32];
    rand::thread_rng().fill_bytes(&mut b);
    hex::encode(b)
}

/// 32 random bytes, base64url without padding: a client secret.
fn random_b64url() -> String {
    use base64::Engine;
    use rand::RngCore;
    let mut b = [0u8; 32];
    rand::rngs::OsRng.fill_bytes(&mut b);
    base64::engine::general_purpose::URL_SAFE_NO_PAD.encode(b)
}

/// The SHA-256 hex of a code, token or client secret: the form this store keeps and looks up.
pub fn hash_oauth_secret(s: &str) -> String {
    hex::encode(Sha256::digest(s.as_bytes()))
}

fn insert_oauth_code_in(conn: &rusqlite::Connection, c: &NewOauthCode) -> rusqlite::Result<()> {
    let scopes = serde_json::to_string(&c.scopes).unwrap_or_else(|_| "[]".to_string());
    conn.execute(
        "INSERT INTO mcp_oauth_code \
         (code_hash, client_id, code_challenge, redirect_uri, scopes, expires_at_unix_ms) \
         VALUES (?1, ?2, ?3, ?4, ?5, ?6)",
        params![c.code_hash, c.client_id, c.code_challenge, c.redirect_uri, scopes, c.expires_at_unix_ms],
    )?;
    Ok(())
}

/// Deletes a client's codes and tokens (inside the caller's transaction).
pub(crate) fn delete_oauth_rows_in(conn: &rusqlite::Connection, client_id: i64) -> rusqlite::Result<()> {
    conn.execute("DELETE FROM mcp_oauth_code WHERE client_id = ?1", params![client_id])?;
    conn.execute("DELETE FROM mcp_oauth_token WHERE client_id = ?1", params![client_id])?;
    Ok(())
}

impl Store {
    /// Adds an unapproved remote client with scope `read`. Returns its id and, for
    /// `client_secret_post`, the plaintext secret (shown once; only its hash is stored).
    pub fn insert_remote_client(
        &self,
        name: &str,
        redirect_uris: &[String],
        auth_method: &str,
    ) -> rusqlite::Result<(i64, Option<String>)> {
        if auth_method != "none" && auth_method != "client_secret_post" {
            return Err(rusqlite::Error::InvalidParameterName(format!("auth method {auth_method}")));
        }
        let secret = (auth_method == "client_secret_post").then(random_b64url);
        let secret_hash = secret.as_deref().map(hash_oauth_secret);
        // A random value no `kmcp_` secret can match: the hash of 32 random bytes under a random salt.
        let salt = random_hex();
        let hash = crate::token::hash_secret(&random_hex(), &salt);
        let uris = serde_json::to_string(redirect_uris).unwrap_or_else(|_| "[]".to_string());
        self.conn.execute(
            "INSERT INTO mcp_client_token (name, token_hash, token_salt, scopes, created_at_unix_ms, \
             kind, redirect_uris, token_endpoint_auth_method, client_secret_hash) \
             VALUES (?1, ?2, ?3, '[\"read\"]', ?4, 'remote', ?5, ?6, ?7)",
            params![name, hash, salt, crate::now_unix_ms(), uris, auth_method, secret_hash],
        )?;
        Ok((self.conn.last_insert_rowid(), secret))
    }

    /// True when `secret` is the client's secret. A `none` client, an unknown id and a local row never match.
    pub fn check_client_secret(&self, client_id: i64, secret: &str) -> rusqlite::Result<bool> {
        use subtle::ConstantTimeEq;
        let stored: Option<Option<String>> = self
            .conn
            .query_row(
                "SELECT client_secret_hash FROM mcp_client_token WHERE id = ?1 AND kind = 'remote'",
                params![client_id],
                |r| r.get(0),
            )
            .optional()?;
        let Some(Some(stored)) = stored else { return Ok(false) };
        let actual = hash_oauth_secret(secret);
        Ok(actual.len() == stored.len() && bool::from(actual.as_bytes().ct_eq(stored.as_bytes())))
    }

    pub fn approve_remote_client(&self, id: i64, scopes: &[String], now: i64) -> rusqlite::Result<()> {
        let json = serde_json::to_string(scopes).unwrap_or_else(|_| "[]".to_string());
        self.conn.execute(
            "UPDATE mcp_client_token SET scopes = ?1, approved_at_unix_ms = ?2 WHERE id = ?3 AND kind = 'remote'",
            params![json, now, id],
        )?;
        Ok(())
    }

    pub fn list_remote_clients(&self, approved_only: bool) -> rusqlite::Result<Vec<RemoteClient>> {
        let mut stmt = self.conn.prepare(
            "SELECT id, name, scopes, redirect_uris, token_endpoint_auth_method, created_at_unix_ms, \
             approved_at_unix_ms, revoked_at_unix_ms FROM mcp_client_token \
             WHERE kind = 'remote' AND (?1 = 0 OR approved_at_unix_ms IS NOT NULL) \
             ORDER BY created_at_unix_ms DESC, id DESC",
        )?;
        let rows = stmt.query_map(params![approved_only as i64], |r| {
            let scopes: String = r.get(2)?;
            let uris: Option<String> = r.get(3)?;
            Ok(RemoteClient {
                id: r.get(0)?,
                name: r.get(1)?,
                scopes: serde_json::from_str(&scopes).unwrap_or_default(),
                redirect_uris: uris.and_then(|u| serde_json::from_str(&u).ok()).unwrap_or_default(),
                token_endpoint_auth_method: r.get::<_, Option<String>>(4)?.unwrap_or_else(|| "none".into()),
                created_at_unix_ms: r.get(5)?,
                approved_at_unix_ms: r.get(6)?,
                revoked_at_unix_ms: r.get(7)?,
            })
        })?;
        rows.collect()
    }

    /// Deletes remote clients never approved, with their codes and tokens. Run when the sign-in
    /// window closes. Returns how many clients went.
    pub fn delete_unapproved_remote_clients(&self) -> rusqlite::Result<usize> {
        let tx = rusqlite::Transaction::new_unchecked(&self.conn, rusqlite::TransactionBehavior::Immediate)?;
        tx.execute(
            "DELETE FROM mcp_oauth_code WHERE client_id IN \
             (SELECT id FROM mcp_client_token WHERE kind = 'remote' AND approved_at_unix_ms IS NULL)",
            [],
        )?;
        tx.execute(
            "DELETE FROM mcp_oauth_token WHERE client_id IN \
             (SELECT id FROM mcp_client_token WHERE kind = 'remote' AND approved_at_unix_ms IS NULL)",
            [],
        )?;
        let n = tx.execute(
            "DELETE FROM mcp_client_token WHERE kind = 'remote' AND approved_at_unix_ms IS NULL",
            [],
        )?;
        tx.commit()?;
        Ok(n)
    }

    /// Stores a new code. A hash already stored is refused, never replaced.
    /// Approves the client with `scopes` and stores its code, in one transaction: both happen or
    /// neither does.
    pub fn approve_remote_client_with_code(
        &self,
        id: i64,
        scopes: &[String],
        now: i64,
        code: &NewOauthCode,
    ) -> rusqlite::Result<()> {
        let tx = rusqlite::Transaction::new_unchecked(&self.conn, rusqlite::TransactionBehavior::Immediate)?;
        let json = serde_json::to_string(scopes).unwrap_or_else(|_| "[]".to_string());
        let n = tx.execute(
            "UPDATE mcp_client_token SET scopes = ?1, approved_at_unix_ms = ?2 \
             WHERE id = ?3 AND kind = 'remote' AND revoked_at_unix_ms IS NULL",
            params![json, now, id],
        )?;
        if n != 1 || code.client_id != id {
            return Err(rusqlite::Error::QueryReturnedNoRows);
        }
        insert_oauth_code_in(&tx, code)?;
        tx.commit()
    }

    pub fn put_oauth_code(&self, c: &NewOauthCode) -> rusqlite::Result<()> {
        insert_oauth_code_in(&self.conn, c)
    }

    /// Takes `client_id`'s code: it is deleted whether or not it has expired; an expired one gives
    /// `None`. A code belonging to another client gives `None` and is left untouched.
    pub fn take_oauth_code(&self, code_hash: &str, client_id: i64, now: i64) -> rusqlite::Result<Option<OauthCode>> {
        let tx = rusqlite::Transaction::new_unchecked(&self.conn, rusqlite::TransactionBehavior::Immediate)?;
        let row = tx
            .query_row(
                "SELECT client_id, code_challenge, redirect_uri, scopes, expires_at_unix_ms \
                 FROM mcp_oauth_code WHERE code_hash = ?1 AND client_id = ?2",
                params![code_hash, client_id],
                |r| {
                    let scopes: String = r.get(3)?;
                    Ok(OauthCode {
                        client_id: r.get(0)?,
                        code_challenge: r.get(1)?,
                        redirect_uri: r.get(2)?,
                        scopes: serde_json::from_str(&scopes).unwrap_or_default(),
                        expires_at_unix_ms: r.get(4)?,
                    })
                },
            )
            .optional()?;
        if row.is_some() {
            tx.execute("DELETE FROM mcp_oauth_code WHERE code_hash = ?1 AND client_id = ?2", params![code_hash, client_id])?;
        }
        tx.commit()?;
        Ok(row.filter(|c| c.expires_at_unix_ms > now))
    }

    /// Stores a new token. A hash already stored is refused, never replaced, so a used refresh
    /// token cannot be written again to clear its used mark.
    pub fn put_oauth_token(&self, t: &NewOauthToken) -> rusqlite::Result<()> {
        if t.kind != "access" && t.kind != "refresh" {
            return Err(rusqlite::Error::InvalidParameterName(format!("token kind {}", t.kind)));
        }
        self.conn.execute(
            "INSERT INTO mcp_oauth_token \
             (token_hash, client_id, kind, family, expires_at_unix_ms, used_at_unix_ms) \
             VALUES (?1, ?2, ?3, ?4, ?5, NULL)",
            params![t.token_hash, t.client_id, t.kind, t.family, t.expires_at_unix_ms],
        )?;
        Ok(())
    }

    /// Marks `client_id`'s refresh token used. A second use revokes the client (its codes and
    /// tokens go too). A token belonging to another client gives `Unknown` and is left untouched.
    pub fn use_refresh_token(&self, hash: &str, client_id: i64, now: i64) -> rusqlite::Result<RefreshUse> {
        let tx = rusqlite::Transaction::new_unchecked(&self.conn, rusqlite::TransactionBehavior::Immediate)?;
        let row: Option<(i64, String, i64, Option<i64>)> = tx
            .query_row(
                "SELECT client_id, family, expires_at_unix_ms, used_at_unix_ms FROM mcp_oauth_token \
                 WHERE token_hash = ?1 AND kind = 'refresh' AND client_id = ?2",
                params![hash, client_id],
                |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?)),
            )
            .optional()?;
        let Some((client_id, family, expires, used)) = row else { return Ok(RefreshUse::Unknown) };
        if used.is_some() {
            tx.execute(
                "UPDATE mcp_client_token SET revoked_at_unix_ms = coalesce(revoked_at_unix_ms, ?1) WHERE id = ?2",
                params![now, client_id],
            )?;
            delete_oauth_rows_in(&tx, client_id)?;
            tx.commit()?;
            return Ok(RefreshUse::Reused { client_id });
        }
        let live: bool = tx.query_row(
            "SELECT EXISTS(SELECT 1 FROM mcp_client_token WHERE id = ?1 AND kind = 'remote' \
             AND approved_at_unix_ms IS NOT NULL AND revoked_at_unix_ms IS NULL)",
            params![client_id],
            |r| r.get(0),
        )?;
        if expires <= now || !live {
            return Ok(RefreshUse::Unknown);
        }
        tx.execute("UPDATE mcp_oauth_token SET used_at_unix_ms = ?1 WHERE token_hash = ?2", params![now, hash])?;
        tx.commit()?;
        Ok(RefreshUse::Ok { client_id, family })
    }

    /// The client id behind a live access token: unexpired, and the client approved and not revoked.
    pub fn find_access_token(&self, hash: &str, now: i64) -> rusqlite::Result<Option<i64>> {
        self.conn
            .query_row(
                "SELECT t.client_id FROM mcp_oauth_token t JOIN mcp_client_token c ON c.id = t.client_id \
                 WHERE t.token_hash = ?1 AND t.kind = 'access' AND t.expires_at_unix_ms > ?2 \
                 AND c.kind = 'remote' AND c.approved_at_unix_ms IS NOT NULL AND c.revoked_at_unix_ms IS NULL",
                params![hash, now],
                |r| r.get(0),
            )
            .optional()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{NewMcpClientToken, Store};

    const NOW: i64 = 1_800_000_000_000;

    fn uris() -> Vec<String> {
        vec!["https://claude.ai/api/mcp/auth_callback".to_string()]
    }

    fn approved_client(s: &Store) -> i64 {
        let (id, _) = s.insert_remote_client("Claude", &uris(), "none").unwrap();
        s.approve_remote_client(id, &["read".to_string()], NOW).unwrap();
        id
    }

    fn code(hash: &str, client_id: i64, expires: i64) -> NewOauthCode {
        NewOauthCode {
            code_hash: hash.into(),
            client_id,
            code_challenge: "chal".into(),
            redirect_uri: uris()[0].clone(),
            scopes: vec!["read".into()],
            expires_at_unix_ms: expires,
        }
    }

    fn tok(hash: &str, client_id: i64, kind: &str, family: &str, expires: i64) -> NewOauthToken {
        NewOauthToken {
            token_hash: hash.into(),
            client_id,
            kind: kind.into(),
            family: family.into(),
            expires_at_unix_ms: expires,
        }
    }

    #[test]
    fn a_code_can_be_taken_once() {
        let s = Store::open_in_memory().unwrap();
        let id = approved_client(&s);
        s.put_oauth_code(&code("c1", id, NOW + 60_000)).unwrap();
        let got = s.take_oauth_code("c1", id, NOW).unwrap().unwrap();
        assert_eq!(got.client_id, id);
        assert_eq!(got.code_challenge, "chal");
        assert_eq!(got.redirect_uri, uris()[0]);
        assert_eq!(got.scopes, vec!["read"]);
        assert!(s.take_oauth_code("c1", id, NOW).unwrap().is_none());
    }

    #[test]
    fn an_expired_code_is_gone() {
        let s = Store::open_in_memory().unwrap();
        let id = approved_client(&s);
        s.put_oauth_code(&code("c1", id, NOW + 1000)).unwrap();
        assert!(s.take_oauth_code("c1", id, NOW + 1000).unwrap().is_none());
        // It was deleted by the failed take, so an earlier clock does not revive it.
        assert!(s.take_oauth_code("c1", id, NOW).unwrap().is_none());
        assert!(s.take_oauth_code("never-stored", id, NOW).unwrap().is_none());
    }

    #[test]
    fn a_refresh_token_can_be_used_once_and_reuse_revokes_the_client() {
        let s = Store::open_in_memory().unwrap();
        let id = approved_client(&s);
        s.put_oauth_token(&tok("r1", id, "refresh", "fam", NOW + 100_000)).unwrap();
        s.put_oauth_token(&tok("a1", id, "access", "fam", NOW + 100_000)).unwrap();
        assert_eq!(s.find_access_token("a1", NOW).unwrap(), Some(id));
        assert_eq!(
            s.use_refresh_token("r1", id, NOW).unwrap(),
            RefreshUse::Ok { client_id: id, family: "fam".into() }
        );
        assert_eq!(s.use_refresh_token("r1", id, NOW + 1).unwrap(), RefreshUse::Reused { client_id: id });
        assert!(s.get_mcp_client_token(id).unwrap().unwrap().revoked_at_unix_ms.is_some());
        assert_eq!(s.find_access_token("a1", NOW + 1).unwrap(), None);
        assert_eq!(s.use_refresh_token("nope", id, NOW).unwrap(), RefreshUse::Unknown);
    }

    #[test]
    fn an_expired_or_access_token_is_not_a_usable_refresh_token() {
        let s = Store::open_in_memory().unwrap();
        let id = approved_client(&s);
        s.put_oauth_token(&tok("r1", id, "refresh", "fam", NOW + 10)).unwrap();
        s.put_oauth_token(&tok("a1", id, "access", "fam", NOW + 100_000)).unwrap();
        assert_eq!(s.use_refresh_token("r1", id, NOW + 10).unwrap(), RefreshUse::Unknown);
        assert_eq!(s.use_refresh_token("a1", id, NOW).unwrap(), RefreshUse::Unknown);
        // An access token that has expired finds nothing; a refresh token is not an access token.
        s.put_oauth_token(&tok("a2", id, "access", "fam", NOW + 5)).unwrap();
        assert_eq!(s.find_access_token("a2", NOW + 5).unwrap(), None);
        assert_eq!(s.find_access_token("r1", NOW).unwrap(), None);
    }

    #[test]
    fn revoking_the_client_kills_its_access_and_refresh_tokens() {
        for with_items in [false, true] {
            let s = Store::open_in_memory().unwrap();
            let id = approved_client(&s);
            let other = approved_client(&s);
            s.put_oauth_token(&tok("a1", id, "access", "f", NOW + 100_000)).unwrap();
            s.put_oauth_token(&tok("r1", id, "refresh", "f", NOW + 100_000)).unwrap();
            s.put_oauth_token(&tok("a2", other, "access", "g", NOW + 100_000)).unwrap();
            s.put_oauth_code(&code("c1", id, NOW + 100_000)).unwrap();
            if with_items {
                s.revoke_mcp_client_token_with_items(id, false).unwrap();
            } else {
                s.revoke_mcp_client_token(id).unwrap();
            }
            assert_eq!(s.find_access_token("a1", NOW).unwrap(), None);
            assert_eq!(s.use_refresh_token("r1", id, NOW).unwrap(), RefreshUse::Unknown);
            assert!(s.take_oauth_code("c1", id, NOW).unwrap().is_none());
            assert_eq!(s.find_access_token("a2", NOW).unwrap(), Some(other));
        }
    }

    #[test]
    fn an_unapproved_remote_client_has_no_live_token() {
        let s = Store::open_in_memory().unwrap();
        let (id, _) = s.insert_remote_client("Claude", &uris(), "none").unwrap();
        s.put_oauth_token(&tok("a1", id, "access", "f", NOW + 100_000)).unwrap();
        assert_eq!(s.find_access_token("a1", NOW).unwrap(), None);
        let row = s.get_mcp_client_token(id).unwrap().unwrap();
        assert_eq!(row.scopes, vec!["read"]);
        assert_eq!(s.list_remote_clients(true).unwrap().len(), 0);
        assert_eq!(s.list_remote_clients(false).unwrap().len(), 1);
        // The window closes: unapproved rows (and anything hanging off them) go; approved stay.
        let ok = approved_client(&s);
        s.put_oauth_code(&code("c1", id, NOW + 100_000)).unwrap();
        assert_eq!(s.delete_unapproved_remote_clients().unwrap(), 1);
        assert!(s.get_mcp_client_token(id).unwrap().is_none());
        assert!(s.take_oauth_code("c1", id, NOW).unwrap().is_none());
        assert!(s.get_mcp_client_token(ok).unwrap().is_some());
        s.approve_remote_client(ok, &["read".into(), "write".into()], NOW).unwrap();
        let listed = s.list_remote_clients(true).unwrap();
        assert_eq!(listed.len(), 1);
        assert_eq!(listed[0].scopes, vec!["read", "write"]);
        assert_eq!(listed[0].redirect_uris, uris());
        assert_eq!(listed[0].approved_at_unix_ms, Some(NOW));
    }

    #[test]
    fn local_tokens_still_authenticate() {
        let s = Store::open_in_memory().unwrap();
        let g = crate::token::generate_token();
        let id = s
            .insert_mcp_client_token(&NewMcpClientToken {
                name: "Claude Code".into(),
                token_hash: g.hash.clone(),
                token_salt: g.salt.clone(),
                scopes: vec!["memory".into()],
            })
            .unwrap();
        let row = s.get_mcp_client_token(id).unwrap().unwrap();
        assert!(crate::token::verify_secret(&g.plaintext_secret, &row.token_salt, &row.token_hash));
        assert_eq!(s.list_mcp_client_tokens().unwrap().len(), 1);
        s.revoke_mcp_client_token(id).unwrap();
        assert!(s.get_mcp_client_token(id).unwrap().unwrap().revoked_at_unix_ms.is_some());
    }

    #[test]
    fn remote_clients_are_not_in_the_local_list() {
        let s = Store::open_in_memory().unwrap();
        let local = s
            .insert_mcp_client_token(&NewMcpClientToken {
                name: "local".into(),
                token_hash: "h".into(),
                token_salt: "s".into(),
                scopes: vec!["memory".into()],
            })
            .unwrap();
        let remote = approved_client(&s);
        let listed = s.list_mcp_client_tokens().unwrap();
        assert_eq!(listed.iter().map(|t| t.id).collect::<Vec<_>>(), vec![local]);
        let remotes = s.list_remote_clients(false).unwrap();
        assert_eq!(remotes.iter().map(|t| t.id).collect::<Vec<_>>(), vec![remote]);
    }

    #[test]
    fn a_remote_row_never_matches_a_kmcp_secret() {
        let s = Store::open_in_memory().unwrap();
        let id = approved_client(&s);
        let row = s.get_mcp_client_token(id).unwrap().unwrap();
        assert_eq!(row.token_hash.len(), 64);
        assert!(!row.token_salt.is_empty());
        // The stored value is the hash of 32 random bytes nobody holds: guesses fail.
        for guess in ["", "kmcp", "secret", &"0".repeat(64), &row.token_hash, &row.token_salt] {
            assert!(!crate::token::verify_secret(guess, &row.token_salt, &row.token_hash));
        }
        // Two remote rows do not share a value.
        let other = approved_client(&s);
        let o = s.get_mcp_client_token(other).unwrap().unwrap();
        assert_ne!(o.token_hash, row.token_hash);
        assert_ne!(o.token_salt, row.token_salt);
    }

    #[test]
    fn a_client_secret_is_returned_once_and_checked() {
        let s = Store::open_in_memory().unwrap();
        let (id, secret) = s.insert_remote_client("Claude", &uris(), "client_secret_post").unwrap();
        let secret = secret.expect("a client_secret_post client gets a secret");
        assert_eq!(secret.len(), 43, "32 random bytes, base64url");
        assert!(s.check_client_secret(id, &secret).unwrap());
        assert!(!s.check_client_secret(id, "wrong").unwrap());
        assert!(!s.check_client_secret(id, "").unwrap());
        assert!(!s.check_client_secret(id + 99, &secret).unwrap());
        // Only a hash is stored.
        let c = s.list_remote_clients(false).unwrap();
        assert_eq!(c[0].token_endpoint_auth_method, "client_secret_post");
        let stored: String = s
            .conn
            .query_row("SELECT client_secret_hash FROM mcp_client_token WHERE id = ?1", [id], |r| r.get(0))
            .unwrap();
        assert_ne!(stored, secret);
        assert_eq!(stored, hash_oauth_secret(&secret));
        // A second client gets a different secret.
        let (_, other) = s.insert_remote_client("Claude", &uris(), "client_secret_post").unwrap();
        assert_ne!(other.unwrap(), secret);
    }

    #[test]
    fn a_none_client_has_no_secret() {
        let s = Store::open_in_memory().unwrap();
        let (id, secret) = s.insert_remote_client("Claude", &uris(), "none").unwrap();
        assert!(secret.is_none());
        assert!(!s.check_client_secret(id, "").unwrap());
        assert!(!s.check_client_secret(id, "anything").unwrap());
        assert!(s.insert_remote_client("x", &uris(), "private_key_jwt").is_err());
    }

    #[test]
    fn an_old_database_gets_the_new_columns_and_keeps_its_rows() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("old.sqlite");
        {
            let c = rusqlite::Connection::open(&path).unwrap();
            c.execute_batch(
                "CREATE TABLE mcp_client_token (id INTEGER PRIMARY KEY AUTOINCREMENT, name TEXT NOT NULL,
                 token_hash TEXT NOT NULL, token_salt TEXT NOT NULL, scopes TEXT NOT NULL,
                 created_at_unix_ms INTEGER NOT NULL, revoked_at_unix_ms INTEGER);
                 INSERT INTO mcp_client_token (name, token_hash, token_salt, scopes, created_at_unix_ms)
                 VALUES ('old', 'h', 's', '[\"memory\"]', 5);",
            )
            .unwrap();
        }
        let s = Store::open(&path, dir.path()).unwrap();
        let listed = s.list_mcp_client_tokens().unwrap();
        assert_eq!(listed.len(), 1);
        assert_eq!(listed[0].name, "old");
        let kind: String = s
            .conn
            .query_row("SELECT kind FROM mcp_client_token WHERE name = 'old'", [], |r| r.get(0))
            .unwrap();
        assert_eq!(kind, "local");
        s.insert_remote_client("r", &uris(), "none").unwrap();
    }

    #[test]
    fn writing_a_stored_code_or_token_again_fails_and_does_not_rearm_it() {
        let s = Store::open_in_memory().unwrap();
        let id = approved_client(&s);
        let r = hash_oauth_secret("refresh-plaintext");
        s.put_oauth_token(&tok(&r, id, "refresh", "fam", NOW + 100_000)).unwrap();
        assert!(matches!(s.use_refresh_token(&r, id, NOW).unwrap(), RefreshUse::Ok { .. }));
        // Writing the used refresh token again must not clear its used mark.
        assert!(s.put_oauth_token(&tok(&r, id, "refresh", "fam", NOW + 100_000)).is_err());
        assert_eq!(s.use_refresh_token(&r, id, NOW + 1).unwrap(), RefreshUse::Reused { client_id: id });
        let other = approved_client(&s);
        let c = hash_oauth_secret("code-plaintext");
        s.put_oauth_code(&code(&c, other, NOW + 60_000)).unwrap();
        assert!(s.put_oauth_code(&code(&c, other, NOW + 60_000)).is_err());
        assert_eq!(hash_oauth_secret("abc"), "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad");
    }

    #[test]
    fn another_clients_refresh_token_is_refused_and_not_spent() {
        let s = Store::open_in_memory().unwrap();
        let id = approved_client(&s);
        let other = approved_client(&s);
        s.put_oauth_token(&tok("r1", id, "refresh", "fam", NOW + 100_000)).unwrap();
        assert_eq!(s.use_refresh_token("r1", other, NOW).unwrap(), RefreshUse::Unknown);
        assert!(s.get_mcp_client_token(other).unwrap().unwrap().revoked_at_unix_ms.is_none());
        // Still unused for its owner.
        assert_eq!(
            s.use_refresh_token("r1", id, NOW).unwrap(),
            RefreshUse::Ok { client_id: id, family: "fam".into() }
        );
        // Reuse by another client neither revokes anyone nor reports reuse.
        assert_eq!(s.use_refresh_token("r1", other, NOW).unwrap(), RefreshUse::Unknown);
        assert!(s.get_mcp_client_token(id).unwrap().unwrap().revoked_at_unix_ms.is_none());
    }

    #[test]
    fn another_clients_code_is_refused_and_not_spent() {
        let s = Store::open_in_memory().unwrap();
        let id = approved_client(&s);
        let other = approved_client(&s);
        s.put_oauth_code(&code("c1", id, NOW + 60_000)).unwrap();
        assert!(s.take_oauth_code("c1", other, NOW).unwrap().is_none());
        assert_eq!(s.take_oauth_code("c1", id, NOW).unwrap().unwrap().client_id, id);
    }

    #[test]
    fn approval_and_code_are_stored_together_or_not_at_all() {
        let s = Store::open_in_memory().unwrap();
        let (id, _) = s.insert_remote_client("Claude", &uris(), "none").unwrap();
        // The code hash is already taken: the insert fails, so the approval is rolled back.
        s.put_oauth_code(&code("dup", id, NOW + 60_000)).unwrap();
        assert!(s.approve_remote_client_with_code(id, &["read".into()], NOW, &code("dup", id, NOW + 60_000)).is_err());
        assert!(s.list_remote_clients(true).unwrap().is_empty());
        // A revoked or unknown client is not approved and gets no code.
        assert!(s.approve_remote_client_with_code(id + 99, &["read".into()], NOW, &code("c9", id + 99, NOW)).is_err());
        // The good case.
        s.approve_remote_client_with_code(id, &["read".into()], NOW, &code("c2", id, NOW + 60_000)).unwrap();
        assert_eq!(s.list_remote_clients(true).unwrap().len(), 1);
        assert!(s.take_oauth_code("c2", id, NOW).unwrap().is_some());
        s.revoke_mcp_client_token(id).unwrap();
        assert!(s.approve_remote_client_with_code(id, &["read".into()], NOW, &code("c3", id, NOW + 60_000)).is_err());
        assert!(s.take_oauth_code("c3", id, NOW).unwrap().is_none());
    }
}
