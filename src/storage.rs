//! SQLite-first persistence layer built on `rusqlite` (bundled SQLite).
//!
//! Local-first by default; every contact, remark history record, task,
//! preview, execution report, permission capability and audit entry lives in
//! one local database file that can be backed up / restored.

use std::fs;
use std::path::{Path, PathBuf};

use chrono::{DateTime, Utc};
use rusqlite::{params, Connection, OptionalExtension};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use thiserror::Error;

use crate::config::sqlite_path;
use crate::models::{
    utcnow, AuditEntry, ContactProfile, ExecutionReport, OperationPreview, PermissionCapability,
    PermissionKind, TaskPlan, TaskStatus,
};

#[derive(Debug, Error)]
pub enum StorageError {
    #[error("sqlite error: {0}")]
    Sqlite(#[from] rusqlite::Error),
    #[error("json error: {0}")]
    Json(#[from] serde_json::Error),
    #[error("io error: {0}")]
    Io(#[from] std::io::Error),
    #[error("{0}")]
    Other(String),
}

pub type Result<T> = std::result::Result<T, StorageError>;

fn sqlite_limit(limit: usize, what: &str) -> Result<i64> {
    i64::try_from(limit).map_err(|_| {
        StorageError::Other(format!(
            "{what} limit {limit} exceeds SQLite max ({})",
            i64::MAX
        ))
    })
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct RemarkHistoryRecord {
    pub id: i64,
    pub contact_id: String,
    pub task_id: Option<String>,
    pub old_remark: Option<String>,
    pub new_remark: Option<String>,
    pub status: String,
    pub changed_by: String,
    pub changed_at: String,
}

pub struct Storage {
    conn: Connection,
    db_url: String,
    path: Option<PathBuf>,
}

fn parse_ts(raw: &str) -> DateTime<Utc> {
    DateTime::parse_from_rfc3339(raw)
        .map(|dt| dt.with_timezone(&Utc))
        .unwrap_or_else(|_| Utc::now())
}

/// WAL + NORMAL synchronous keeps single-user writes fast and durable
/// enough for SQLite's crash guarantees; busy_timeout avoids transient
/// SQLITE_BUSY errors under concurrent CLI/MCP access.
fn apply_pragmas(conn: &Connection) -> Result<()> {
    conn.execute_batch(
        "PRAGMA journal_mode = WAL; PRAGMA synchronous = NORMAL; PRAGMA temp_store = MEMORY; PRAGMA busy_timeout = 5000;",
    )?;
    Ok(())
}

fn sidecar_path(path: &Path, suffix: &str) -> PathBuf {
    let mut name = path.as_os_str().to_os_string();
    name.push(suffix);
    PathBuf::from(name)
}

impl Storage {
    pub fn open(db_url: &str) -> Result<Self> {
        let path = sqlite_path(db_url);
        let conn = match &path {
            Some(p) => {
                if let Some(parent) = p.parent() {
                    if !parent.as_os_str().is_empty() {
                        fs::create_dir_all(parent)?;
                    }
                }
                Connection::open(p)?
            }
            None => Connection::open_in_memory()?,
        };
        apply_pragmas(&conn)?;
        let storage = Self {
            conn,
            db_url: db_url.to_string(),
            path,
        };
        storage.init_schema()?;
        Ok(storage)
    }

    pub fn db_url(&self) -> &str {
        &self.db_url
    }

    pub fn file_path(&self) -> Option<&Path> {
        self.path.as_deref()
    }

    fn init_schema(&self) -> Result<()> {
        self.conn.execute_batch(
            r#"
            CREATE TABLE IF NOT EXISTS contacts (
                id TEXT PRIMARY KEY,
                platform TEXT NOT NULL,
                platform_key TEXT NOT NULL,
                origin TEXT DEFAULT 'observed',
                payload TEXT NOT NULL,
                created_at TEXT NOT NULL,
                updated_at TEXT NOT NULL,
                UNIQUE(platform, platform_key)
            );
            CREATE TABLE IF NOT EXISTS contact_tags (
                contact_id TEXT NOT NULL,
                tag TEXT NOT NULL,
                PRIMARY KEY(contact_id, tag)
            );
            CREATE TABLE IF NOT EXISTS remark_history (
                id INTEGER PRIMARY KEY AUTOINCREMENT,
                contact_id TEXT NOT NULL,
                task_id TEXT,
                old_remark TEXT,
                new_remark TEXT,
                status TEXT NOT NULL DEFAULT 'applied',
                changed_by TEXT NOT NULL DEFAULT 'system',
                changed_at TEXT NOT NULL
            );
            CREATE TABLE IF NOT EXISTS tasks (
                id TEXT PRIMARY KEY,
                status TEXT NOT NULL,
                payload TEXT NOT NULL,
                created_at TEXT NOT NULL,
                updated_at TEXT NOT NULL
            );
            CREATE TABLE IF NOT EXISTS previews (
                id TEXT PRIMARY KEY,
                plan_id TEXT NOT NULL,
                payload TEXT NOT NULL,
                created_at TEXT NOT NULL
            );
            CREATE TABLE IF NOT EXISTS executions (
                id INTEGER PRIMARY KEY AUTOINCREMENT,
                plan_id TEXT NOT NULL,
                payload TEXT NOT NULL,
                created_at TEXT NOT NULL
            );
            CREATE TABLE IF NOT EXISTS permission_capabilities (
                platform TEXT NOT NULL,
                app_version TEXT NOT NULL,
                kind TEXT NOT NULL,
                status TEXT NOT NULL,
                payload TEXT NOT NULL,
                PRIMARY KEY(platform, app_version, kind)
            );
            CREATE TABLE IF NOT EXISTS audit_log (
                id INTEGER PRIMARY KEY AUTOINCREMENT,
                ts TEXT NOT NULL,
                actor TEXT NOT NULL,
                action TEXT NOT NULL,
                entity TEXT DEFAULT '',
                entity_id TEXT DEFAULT '',
                detail TEXT NOT NULL
            );
            CREATE TABLE IF NOT EXISTS meta (
                key TEXT PRIMARY KEY,
                value TEXT NOT NULL
            );
            CREATE INDEX IF NOT EXISTS idx_remark_history_contact ON remark_history(contact_id, changed_at);
            CREATE INDEX IF NOT EXISTS idx_tasks_status ON tasks(status);
            CREATE INDEX IF NOT EXISTS idx_previews_plan ON previews(plan_id);
            CREATE INDEX IF NOT EXISTS idx_executions_plan ON executions(plan_id);
            CREATE INDEX IF NOT EXISTS idx_audit_action ON audit_log(action, ts);
            CREATE INDEX IF NOT EXISTS idx_contact_tags_tag ON contact_tags(tag);
            CREATE INDEX IF NOT EXISTS idx_contacts_platform_created ON contacts(platform, created_at);
            "#,
        )?;
        Ok(())
    }

    // ------------------------------------------------------------------ contacts

    pub fn upsert_contact(&self, profile: &mut ContactProfile) -> Result<()> {
        let tx = self.conn.unchecked_transaction()?;
        upsert_contact_in(&tx, profile)?;
        tx.commit()?;
        Ok(())
    }

    pub fn get_contact(&self, contact_id: &str) -> Result<Option<ContactProfile>> {
        let payload: Option<String> = self
            .conn
            .query_row(
                "SELECT payload FROM contacts WHERE id = ?1",
                params![contact_id],
                |r| r.get(0),
            )
            .optional()?;
        match payload {
            Some(raw) => Ok(Some(serde_json::from_str(&raw)?)),
            None => Ok(None),
        }
    }

    pub fn get_contact_by_key(
        &self,
        platform: &str,
        platform_key: &str,
    ) -> Result<Option<ContactProfile>> {
        let payload: Option<String> = self
            .conn
            .query_row(
                "SELECT payload FROM contacts WHERE platform = ?1 AND platform_key = ?2",
                params![platform, platform_key],
                |r| r.get(0),
            )
            .optional()?;
        match payload {
            Some(raw) => Ok(Some(serde_json::from_str(&raw)?)),
            None => Ok(None),
        }
    }

    pub fn list_contacts(&self, platform: Option<&str>) -> Result<Vec<ContactProfile>> {
        let mut contacts = Vec::new();
        if let Some(platform) = platform {
            let mut stmt = self.conn.prepare(
                "SELECT payload FROM contacts WHERE platform = ?1 ORDER BY created_at ASC, rowid ASC",
            )?;
            let rows = stmt.query_map(params![platform], |r| r.get::<_, String>(0))?;
            for row in rows {
                contacts.push(serde_json::from_str::<ContactProfile>(&row?)?);
            }
        } else {
            let mut stmt = self
                .conn
                .prepare("SELECT payload FROM contacts ORDER BY created_at ASC, rowid ASC")?;
            let rows = stmt.query_map([], |r| r.get::<_, String>(0))?;
            for row in rows {
                contacts.push(serde_json::from_str::<ContactProfile>(&row?)?);
            }
        }
        Ok(contacts)
    }

    pub fn delete_contact(&self, contact_id: &str) -> Result<bool> {
        let tx = self.conn.unchecked_transaction()?;
        let affected = tx.execute("DELETE FROM contacts WHERE id = ?1", params![contact_id])?;
        tx.execute(
            "DELETE FROM contact_tags WHERE contact_id = ?1",
            params![contact_id],
        )?;
        tx.commit()?;
        Ok(affected > 0)
    }

    pub fn count_contacts(&self) -> Result<usize> {
        let count: i64 = self
            .conn
            .query_row("SELECT COUNT(*) FROM contacts", [], |r| r.get(0))?;
        Ok(count as usize)
    }

    // ---------------------------------------------------------------------- tags

    pub fn set_contact_tags(
        &self,
        contact_id: &str,
        tags: &[String],
    ) -> Result<Option<ContactProfile>> {
        let Some(mut profile) = self.get_contact(contact_id)? else {
            return Ok(None);
        };
        let mut sorted: Vec<String> = tags.to_vec();
        sorted.sort();
        sorted.dedup();
        profile.tags = sorted;
        self.upsert_contact(&mut profile)?;
        Ok(Some(profile))
    }

    pub fn find_contacts_by_tag(&self, tag: &str) -> Result<Vec<ContactProfile>> {
        let mut stmt = self.conn.prepare(
            "SELECT c.payload FROM contacts c
             JOIN contact_tags t ON t.contact_id = c.id
             WHERE t.tag = ?1",
        )?;
        let rows = stmt.query_map(params![tag], |r| r.get::<_, String>(0))?;
        let mut out = Vec::new();
        for row in rows {
            out.push(serde_json::from_str::<ContactProfile>(&row?)?);
        }
        Ok(out)
    }

    pub fn list_all_tags(&self) -> Result<Vec<(String, usize)>> {
        let mut stmt = self.conn.prepare(
            "SELECT tag, COUNT(*) as n FROM contact_tags GROUP BY tag ORDER BY n DESC, tag ASC",
        )?;
        let rows = stmt.query_map([], |r| {
            Ok((r.get::<_, String>(0)?, r.get::<_, i64>(1)? as usize))
        })?;
        let mut out = Vec::new();
        for row in rows {
            out.push(row?);
        }
        Ok(out)
    }

    // ----------------------------------------------------------- remark history

    pub fn add_remark_history(
        &self,
        contact_id: &str,
        old_remark: Option<&str>,
        new_remark: Option<&str>,
        task_id: Option<&str>,
        changed_by: &str,
        status: &str,
    ) -> Result<()> {
        self.conn.execute(
            "INSERT INTO remark_history (contact_id, task_id, old_remark, new_remark, status, changed_by, changed_at)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7)",
            params![
                contact_id,
                task_id,
                old_remark,
                new_remark,
                status,
                changed_by,
                utcnow().to_rfc3339()
            ],
        )?;
        Ok(())
    }

    pub fn list_remark_history(
        &self,
        contact_id: Option<&str>,
    ) -> Result<Vec<RemarkHistoryRecord>> {
        let mut out = Vec::new();
        if let Some(cid) = contact_id {
            let mut stmt = self.conn.prepare(
                "SELECT id, contact_id, task_id, old_remark, new_remark, status, changed_by, changed_at
                 FROM remark_history WHERE contact_id = ?1 ORDER BY id ASC",
            )?;
            let rows = stmt.query_map(params![cid], |r| {
                Ok(RemarkHistoryRecord {
                    id: r.get(0)?,
                    contact_id: r.get(1)?,
                    task_id: r.get(2)?,
                    old_remark: r.get(3)?,
                    new_remark: r.get(4)?,
                    status: r.get(5)?,
                    changed_by: r.get(6)?,
                    changed_at: r.get(7)?,
                })
            })?;
            for row in rows {
                out.push(row?);
            }
        } else {
            let mut stmt = self.conn.prepare(
                "SELECT id, contact_id, task_id, old_remark, new_remark, status, changed_by, changed_at
                 FROM remark_history ORDER BY id ASC",
            )?;
            let rows = stmt.query_map([], |r| {
                Ok(RemarkHistoryRecord {
                    id: r.get(0)?,
                    contact_id: r.get(1)?,
                    task_id: r.get(2)?,
                    old_remark: r.get(3)?,
                    new_remark: r.get(4)?,
                    status: r.get(5)?,
                    changed_by: r.get(6)?,
                    changed_at: r.get(7)?,
                })
            })?;
            for row in rows {
                out.push(row?);
            }
        }
        Ok(out)
    }

    // --------------------------------------------------------------------- tasks

    pub fn save_task(&self, plan: &TaskPlan) -> Result<()> {
        let payload = serde_json::to_string(plan)?;
        self.conn.execute(
            "INSERT INTO tasks (id, status, payload, created_at, updated_at)
             VALUES (?1, ?2, ?3, ?4, ?5)
             ON CONFLICT(id) DO UPDATE SET status = excluded.status, payload = excluded.payload, updated_at = excluded.updated_at",
            params![
                plan.id,
                serde_json::to_string(&plan.status)?.trim_matches('"'),
                payload,
                plan.created_at.to_rfc3339(),
                plan.updated_at.to_rfc3339(),
            ],
        )?;
        Ok(())
    }

    pub fn get_task(&self, task_id: &str) -> Result<Option<TaskPlan>> {
        let payload: Option<String> = self
            .conn
            .query_row(
                "SELECT payload FROM tasks WHERE id = ?1",
                params![task_id],
                |r| r.get(0),
            )
            .optional()?;
        match payload {
            Some(raw) => Ok(Some(serde_json::from_str(&raw)?)),
            None => Ok(None),
        }
    }

    pub fn list_tasks(&self, limit: usize) -> Result<Vec<TaskPlan>> {
        let limit = sqlite_limit(limit, "list_tasks")?;
        let mut stmt = self
            .conn
            .prepare("SELECT payload FROM tasks ORDER BY created_at DESC LIMIT ?1")?;
        let rows = stmt.query_map(params![limit], |r| r.get::<_, String>(0))?;
        let mut out = Vec::new();
        for row in rows {
            out.push(serde_json::from_str::<TaskPlan>(&row?)?);
        }
        Ok(out)
    }

    /// All stored task plans, without the display-oriented row cap.
    fn list_all_tasks(&self) -> Result<Vec<TaskPlan>> {
        let mut stmt = self
            .conn
            .prepare("SELECT payload FROM tasks ORDER BY created_at DESC")?;
        let rows = stmt.query_map([], |r| r.get::<_, String>(0))?;
        let mut out = Vec::new();
        for row in rows {
            out.push(serde_json::from_str::<TaskPlan>(&row?)?);
        }
        Ok(out)
    }

    pub fn list_tasks_by_status(&self, status: TaskStatus) -> Result<Vec<TaskPlan>> {
        let status_str = serde_json::to_string(&status)?
            .trim_matches('"')
            .to_string();
        let mut stmt = self
            .conn
            .prepare("SELECT payload FROM tasks WHERE status = ?1 ORDER BY created_at DESC")?;
        let rows = stmt.query_map(params![status_str], |r| r.get::<_, String>(0))?;
        let mut out = Vec::new();
        for row in rows {
            out.push(serde_json::from_str::<TaskPlan>(&row?)?);
        }
        Ok(out)
    }

    pub fn save_preview(&self, preview: &OperationPreview) -> Result<()> {
        self.conn.execute(
            "INSERT INTO previews (id, plan_id, payload, created_at) VALUES (?1, ?2, ?3, ?4)",
            params![
                preview.id,
                preview.plan_id,
                serde_json::to_string(preview)?,
                preview.created_at.to_rfc3339()
            ],
        )?;
        Ok(())
    }

    pub fn get_preview(&self, plan_id: &str) -> Result<Option<OperationPreview>> {
        let payload: Option<String> = self
            .conn
            .query_row(
                "SELECT payload FROM previews WHERE plan_id = ?1 ORDER BY created_at DESC, rowid DESC LIMIT 1",
                params![plan_id],
                |r| r.get(0),
            )
            .optional()?;
        match payload {
            Some(raw) => Ok(Some(serde_json::from_str(&raw)?)),
            None => Ok(None),
        }
    }

    pub fn save_report(&self, report: &ExecutionReport) -> Result<()> {
        self.conn.execute(
            "INSERT INTO executions (plan_id, payload, created_at) VALUES (?1, ?2, ?3)",
            params![
                report.plan_id,
                serde_json::to_string(report)?,
                utcnow().to_rfc3339()
            ],
        )?;
        Ok(())
    }

    pub fn get_report(&self, plan_id: &str) -> Result<Option<ExecutionReport>> {
        let payload: Option<String> = self
            .conn
            .query_row(
                "SELECT payload FROM executions WHERE plan_id = ?1 ORDER BY id DESC LIMIT 1",
                params![plan_id],
                |r| r.get(0),
            )
            .optional()?;
        match payload {
            Some(raw) => Ok(Some(serde_json::from_str(&raw)?)),
            None => Ok(None),
        }
    }

    // --------------------------------------------------------------- permissions

    pub fn save_capability(&self, cap: &PermissionCapability) -> Result<()> {
        self.conn.execute(
            "INSERT INTO permission_capabilities (platform, app_version, kind, status, payload)
             VALUES (?1, ?2, ?3, ?4, ?5)
             ON CONFLICT(platform, app_version, kind) DO UPDATE SET status = excluded.status, payload = excluded.payload",
            params![
                cap.platform,
                cap.app_version,
                cap.kind.label(),
                serde_json::to_string(&cap.status)?.trim_matches('"'),
                serde_json::to_string(cap)?
            ],
        )?;
        Ok(())
    }

    pub fn get_capability(
        &self,
        platform: &str,
        kind: PermissionKind,
        app_version: &str,
    ) -> Result<Option<PermissionCapability>> {
        let payload: Option<String> = self
            .conn
            .query_row(
                "SELECT payload FROM permission_capabilities WHERE platform = ?1 AND app_version = ?2 AND kind = ?3",
                params![platform, app_version, kind.label()],
                |r| r.get(0),
            )
            .optional()?;
        match payload {
            Some(raw) => Ok(Some(serde_json::from_str(&raw)?)),
            None => Ok(None),
        }
    }

    pub fn list_capabilities(&self, platform: Option<&str>) -> Result<Vec<PermissionCapability>> {
        let mut out = Vec::new();
        if let Some(p) = platform {
            let mut stmt = self
                .conn
                .prepare("SELECT payload FROM permission_capabilities WHERE platform = ?1")?;
            let rows = stmt.query_map(params![p], |r| r.get::<_, String>(0))?;
            for row in rows {
                out.push(serde_json::from_str::<PermissionCapability>(&row?)?);
            }
        } else {
            let mut stmt = self
                .conn
                .prepare("SELECT payload FROM permission_capabilities")?;
            let rows = stmt.query_map([], |r| r.get::<_, String>(0))?;
            for row in rows {
                out.push(serde_json::from_str::<PermissionCapability>(&row?)?);
            }
        }
        Ok(out)
    }

    // --------------------------------------------------------------------- audit

    pub fn add_audit(
        &self,
        actor: &str,
        action: &str,
        entity: &str,
        entity_id: &str,
        detail: Value,
    ) -> Result<AuditEntry> {
        let ts = utcnow();
        self.conn.execute(
            "INSERT INTO audit_log (ts, actor, action, entity, entity_id, detail) VALUES (?1, ?2, ?3, ?4, ?5, ?6)",
            params![ts.to_rfc3339(), actor, action, entity, entity_id, detail.to_string()],
        )?;
        Ok(AuditEntry {
            id: Some(self.conn.last_insert_rowid()),
            ts,
            actor: actor.to_string(),
            action: action.to_string(),
            entity: entity.to_string(),
            entity_id: entity_id.to_string(),
            detail,
        })
    }

    pub fn list_audit(&self, limit: usize, action: Option<&str>) -> Result<Vec<AuditEntry>> {
        let limit = sqlite_limit(limit, "list_audit")?;
        let mut out = Vec::new();
        let map_row = |r: &rusqlite::Row<'_>| -> rusqlite::Result<(
            i64,
            String,
            String,
            String,
            String,
            String,
            String,
        )> {
            Ok((
                r.get(0)?,
                r.get(1)?,
                r.get(2)?,
                r.get(3)?,
                r.get(4)?,
                r.get(5)?,
                r.get(6)?,
            ))
        };
        if let Some(action) = action {
            let mut stmt = self.conn.prepare(
                "SELECT id, ts, actor, action, entity, entity_id, detail FROM audit_log
                 WHERE action = ?1 ORDER BY id DESC LIMIT ?2",
            )?;
            let rows = stmt.query_map(params![action, limit], map_row)?;
            for row in rows {
                out.push(row_to_audit(row?)?);
            }
        } else {
            let mut stmt = self.conn.prepare(
                "SELECT id, ts, actor, action, entity, entity_id, detail FROM audit_log
                 ORDER BY id DESC LIMIT ?1",
            )?;
            let rows = stmt.query_map(params![limit], map_row)?;
            for row in rows {
                out.push(row_to_audit(row?)?);
            }
        }
        Ok(out)
    }

    /// All audit entries, without the list-view row cap. Used by full JSON
    /// exports so older history is not silently dropped.
    fn list_all_audit(&self) -> Result<Vec<AuditEntry>> {
        let mut stmt = self.conn.prepare(
            "SELECT id, ts, actor, action, entity, entity_id, detail FROM audit_log ORDER BY id DESC",
        )?;
        let rows = stmt.query_map([], |r| {
            Ok((
                r.get(0)?,
                r.get(1)?,
                r.get(2)?,
                r.get(3)?,
                r.get(4)?,
                r.get(5)?,
                r.get(6)?,
            ))
        })?;
        let mut out = Vec::new();
        for row in rows {
            out.push(row_to_audit(row?)?);
        }
        Ok(out)
    }

    // ---------------------------------------------------------------------- meta

    pub fn get_meta(&self, key: &str) -> Result<Option<Value>> {
        let raw: Option<String> = self
            .conn
            .query_row("SELECT value FROM meta WHERE key = ?1", params![key], |r| {
                r.get(0)
            })
            .optional()?;
        match raw {
            Some(raw) => Ok(Some(serde_json::from_str(&raw)?)),
            None => Ok(None),
        }
    }

    pub fn set_meta(&self, key: &str, value: &Value) -> Result<()> {
        self.conn.execute(
            "INSERT INTO meta (key, value) VALUES (?1, ?2)
             ON CONFLICT(key) DO UPDATE SET value = excluded.value",
            params![key, value.to_string()],
        )?;
        Ok(())
    }

    // -------------------------------------------------------------------- backup

    /// Consistent SQLite backup using SQLite's online backup API.
    ///
    /// The snapshot is written to a sibling temp file and renamed into place,
    /// so an existing backup survives a failed backup. Backing up over the
    /// live database file is rejected instead of deleting the open database.
    pub fn backup(&self, dest: &Path) -> Result<PathBuf> {
        let dest = dest.to_path_buf();
        if dest.file_name().is_none() {
            return Err(StorageError::Other(format!(
                "invalid backup path: {}",
                dest.display()
            )));
        }
        if let Some(parent) = dest.parent() {
            if !parent.as_os_str().is_empty() {
                fs::create_dir_all(parent)?;
            }
        }
        if let Some(db_path) = &self.path {
            let same = fs::canonicalize(db_path).ok().is_some_and(|live| {
                if let Ok(existing) = fs::canonicalize(&dest) {
                    existing == live
                } else {
                    dest.parent()
                        .map(|p| {
                            let p = if p.as_os_str().is_empty() {
                                Path::new(".")
                            } else {
                                p
                            };
                            fs::canonicalize(p)
                                .ok()
                                .and_then(|p| dest.file_name().map(|name| p.join(name)))
                                .is_some_and(|candidate| candidate == live)
                        })
                        .unwrap_or(false)
                }
            });
            if same {
                return Err(StorageError::Other(
                    "backup destination must not be the live database file".into(),
                ));
            }
        }
        let tmp_name = format!(
            ".{}.{}.tmp",
            dest.file_name()
                .and_then(|s| s.to_str())
                .unwrap_or("backup"),
            uuid::Uuid::new_v4().simple()
        );
        let tmp = dest.with_file_name(tmp_name);
        if let Err(e) = self
            .conn
            .backup("main", &tmp, None::<fn(rusqlite::backup::Progress)>)
        {
            let _ = fs::remove_file(&tmp);
            return Err(e.into());
        }
        let renamed: std::io::Result<()> = match fs::rename(&tmp, &dest) {
            Ok(()) => Ok(()),
            Err(first) => {
                #[cfg(windows)]
                if dest.exists() {
                    fs::remove_file(&dest)?;
                    if fs::rename(&tmp, &dest).is_ok() {
                        return Ok(dest);
                    }
                }
                Err(first)
            }
        };
        if let Err(e) = renamed {
            let _ = fs::remove_file(&tmp);
            return Err(e.into());
        }
        Ok(dest)
    }

    /// Restore a database file produced by [`Storage::backup`].
    pub fn restore(&mut self, src: &Path) -> Result<()> {
        let Some(dest) = self.path.clone() else {
            return Err(StorageError::Other(
                "cannot restore into an in-memory database".into(),
            ));
        };
        if !src.exists() {
            return Err(StorageError::Other(format!(
                "backup file not found: {}",
                src.display()
            )));
        }
        if same_file(src, &dest) {
            return Err(StorageError::Other(
                "restore source must not be the live database file".into(),
            ));
        }
        {
            let probe = Connection::open(src)?;
            let check: String = probe.query_row("PRAGMA integrity_check", [], |r| r.get(0))?;
            if check != "ok" {
                return Err(StorageError::Other(format!(
                    "backup failed integrity_check: {check}"
                )));
            }
        }
        // Stage the validated snapshot in a sibling temp file before touching
        // the live handle or database. A failed copy (disk full, permission,
        // I/O error) leaves both the open connection and existing data intact.
        let tmp_name = format!(
            ".{}.{}.restore.tmp",
            dest.file_name().and_then(|s| s.to_str()).unwrap_or("db"),
            uuid::Uuid::new_v4().simple()
        );
        let tmp = dest.with_file_name(tmp_name);
        let copy_result = (|| -> std::io::Result<()> {
            let mut input = fs::File::open(src)?;
            let mut output = fs::OpenOptions::new()
                .write(true)
                .create_new(true)
                .open(&tmp)?;
            std::io::copy(&mut input, &mut output)?;
            output.sync_all()?;
            Ok(())
        })();
        if let Err(e) = copy_result {
            let _ = fs::remove_file(&tmp);
            return Err(e.into());
        }

        // Close the current handle (checkpointing WAL) and remove stale
        // WAL/SHM sidecars so they cannot be replayed over the restored file,
        // then atomically swap the complete temp file into place.
        self.conn = Connection::open_in_memory()?;
        let _ = fs::remove_file(sidecar_path(&dest, "-wal"));
        let _ = fs::remove_file(sidecar_path(&dest, "-shm"));
        let _ = fs::remove_file(sidecar_path(&dest, "-journal"));

        let replaced: std::io::Result<()> = match fs::rename(&tmp, &dest) {
            Ok(()) => Ok(()),
            Err(first) => {
                #[cfg(windows)]
                {
                    if dest.exists() {
                        let old = dest.with_file_name(format!(
                            ".{}.{}.restore.old",
                            dest.file_name().and_then(|s| s.to_str()).unwrap_or("db"),
                            uuid::Uuid::new_v4().simple()
                        ));
                        if fs::rename(&dest, &old).is_ok() {
                            match fs::rename(&tmp, &dest) {
                                Ok(()) => {
                                    let _ = fs::remove_file(&old);
                                    Ok(())
                                }
                                Err(second) => {
                                    let _ = fs::rename(&old, &dest);
                                    Err(second)
                                }
                            }
                        } else {
                            Err(first)
                        }
                    } else {
                        Err(first)
                    }
                }
                #[cfg(not(windows))]
                {
                    Err(first)
                }
            }
        };
        if let Err(e) = replaced {
            let _ = fs::remove_file(&tmp);
            // The live file was never overwritten; reopen it so this Storage
            // remains usable after the failed restore instead of staying on
            // the empty in-memory placeholder.
            let conn = Connection::open(&dest)?;
            apply_pragmas(&conn)?;
            self.conn = conn;
            return Err(e.into());
        }
        let conn = Connection::open(&dest)?;
        apply_pragmas(&conn)?;
        self.conn = conn;
        self.init_schema()?;
        Ok(())
    }

    // ------------------------------------------------------------- export/import

    pub fn export_json(&self) -> Result<Value> {
        Ok(json!({
            "version": 1,
            "exported_at": utcnow().to_rfc3339(),
            "contacts": self.list_contacts(None)?,
            "remark_history": self.list_remark_history(None)?,
            "tasks": self.list_all_tasks()?,
            "audit": self.list_all_audit()?,
            "capabilities": self.list_capabilities(None)?,
        }))
    }

    pub fn import_json(&self, data: &Value, replace: bool) -> Result<usize> {
        // Validate every contact before touching the database and perform the
        // replace/inserts in one transaction: a malformed payload must never
        // wipe existing contacts or leave a partially imported address book.
        let raw_contacts = data
            .get("contacts")
            .and_then(Value::as_array)
            .ok_or_else(|| {
                StorageError::Other("import JSON must contain a contacts array".into())
            })?;
        let mut profiles = Vec::with_capacity(raw_contacts.len());
        for raw in raw_contacts {
            profiles.push(serde_json::from_value::<ContactProfile>(raw.clone())?);
        }
        let tx = self.conn.unchecked_transaction()?;
        if replace {
            tx.execute_batch("DELETE FROM contact_tags; DELETE FROM contacts;")?;
        }
        let count = profiles.len();
        for mut profile in profiles {
            upsert_contact_in(&tx, &mut profile)?;
        }
        tx.commit()?;
        Ok(count)
    }
}

/// Upsert a contact on an existing connection/transaction without managing
/// its own transaction, so both single writes and bulk imports stay atomic.
fn upsert_contact_in(conn: &Connection, profile: &mut ContactProfile) -> Result<()> {
    let mut existing: Option<(String, String)> = conn
        .query_row(
            "SELECT id, created_at FROM contacts WHERE id = ?1",
            params![profile.id],
            |r| Ok((r.get(0)?, r.get(1)?)),
        )
        .optional()?;
    if existing.is_none() {
        existing = conn
            .query_row(
                "SELECT id, created_at FROM contacts WHERE platform = ?1 AND platform_key = ?2",
                params![profile.platform, profile.platform_key],
                |r| Ok((r.get(0)?, r.get(1)?)),
            )
            .optional()?;
    }
    if let Some((id, created_at)) = existing {
        profile.id = id;
        profile.created_at = parse_ts(&created_at);
    }
    profile.updated_at = utcnow();
    let payload = serde_json::to_string(profile)?;
    conn.execute(
        "INSERT INTO contacts (id, platform, platform_key, origin, payload, created_at, updated_at)
         VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7)
         ON CONFLICT(id) DO UPDATE SET
           platform = excluded.platform,
           platform_key = excluded.platform_key,
           origin = excluded.origin,
           payload = excluded.payload,
           updated_at = excluded.updated_at",
        params![
            profile.id,
            profile.platform,
            profile.platform_key,
            profile.origin,
            payload,
            profile.created_at.to_rfc3339(),
            profile.updated_at.to_rfc3339(),
        ],
    )?;
    conn.execute(
        "DELETE FROM contact_tags WHERE contact_id = ?1",
        params![profile.id],
    )?;
    for tag in &profile.tags {
        conn.execute(
            "INSERT OR IGNORE INTO contact_tags (contact_id, tag) VALUES (?1, ?2)",
            params![profile.id, tag],
        )?;
    }
    Ok(())
}

fn row_to_audit(row: (i64, String, String, String, String, String, String)) -> Result<AuditEntry> {
    let (id, ts, actor, action, entity, entity_id, detail) = row;
    Ok(AuditEntry {
        id: Some(id),
        ts: parse_ts(&ts),
        actor,
        action,
        entity,
        entity_id,
        detail: serde_json::from_str(&detail)?,
    })
}

/// True when two paths resolve to the same existing file (same path, symlink,
/// or hard link). Used to stop restore from truncating the live database.
fn same_file(a: &Path, b: &Path) -> bool {
    if let (Ok(ca), Ok(cb)) = (fs::canonicalize(a), fs::canonicalize(b)) {
        if ca == cb {
            return true;
        }
    }
    #[cfg(unix)]
    {
        use std::os::unix::fs::MetadataExt;
        if let (Ok(ma), Ok(mb)) = (fs::metadata(a), fs::metadata(b)) {
            return ma.dev() == mb.dev() && ma.ino() == mb.ino();
        }
    }
    false
}

#[cfg(test)]
mod export_tests {
    use super::*;

    #[test]
    fn export_json_keeps_more_than_ten_thousand_audit_rows() {
        let storage = Storage::open("sqlite::memory:").unwrap();
        storage
            .conn
            .execute_batch(
                "WITH RECURSIVE cnt(x) AS (
                    VALUES(1)
                    UNION ALL SELECT x + 1 FROM cnt WHERE x < 10001
                 )
                 INSERT INTO audit_log (ts, actor, action, entity, entity_id, detail)
                 SELECT '2026-01-01T00:00:00Z', 'test', 'bulk', 'contact', 'id', '{}' FROM cnt;",
            )
            .unwrap();
        let exported = storage.export_json().unwrap();
        assert_eq!(exported["audit"].as_array().unwrap().len(), 10001);
    }
}
