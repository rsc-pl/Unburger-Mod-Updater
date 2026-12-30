use std::path::Path;
use std::sync::{Mutex, MutexGuard};

use chrono::Utc;
use rusqlite::{params, Connection, OptionalExtension};
use serde::{Deserialize, Serialize};

use crate::error::Result;

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct InstallationRecord {
    pub id: i64,
    pub game_id: String,
    pub target_id: String,
    pub install_path: String,
    pub install_kind: String,
    pub status: String,
    pub installed_tag: String,
    pub installed_version: String,
    pub installed_asset: Option<String>,
    pub installed_sha256: Option<String>,
    pub title_id: Option<String>,
    pub mod_folder_name: Option<String>,
    pub source_disc_path: Option<String>,
    pub output_disc_path: Option<String>,
    pub ignored_update_tag: Option<String>,
    pub installed_at: String,
    pub updated_at: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct NewInstallation {
    pub game_id: String,
    pub target_id: String,
    pub install_path: String,
    pub install_kind: String,
    pub status: String,
    pub installed_tag: String,
    pub installed_version: String,
    pub installed_asset: Option<String>,
    pub installed_sha256: Option<String>,
    pub title_id: Option<String>,
    pub mod_folder_name: Option<String>,
    pub source_disc_path: Option<String>,
    pub output_disc_path: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct InstalledFileRecord {
    pub rel_path: String,
    pub action: String,
    pub file_sha256: Option<String>,
    pub backup_relpath: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SavedLocation {
    pub id: i64,
    pub kind: String,
    pub label: String,
    pub path_or_uri: String,
    pub last_used_at: String,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CatalogCacheEntry {
    pub catalog_url: String,
    pub etag: Option<String>,
    pub raw_json: String,
    pub fetched_at: String,
}

pub struct StateStore {
    conn: Mutex<Connection>,
}

impl StateStore {
    pub fn open(path: &Path) -> Result<Self> {
        if let Some(parent) = path.parent() {
            std::fs::create_dir_all(parent)?;
        }
        let conn = Connection::open(path)?;
        let store = Self {
            conn: Mutex::new(conn),
        };
        store.configure_and_migrate()?;
        Ok(store)
    }

    pub fn open_in_memory() -> Result<Self> {
        let conn = Connection::open_in_memory()?;
        let store = Self {
            conn: Mutex::new(conn),
        };
        store.configure_and_migrate()?;
        Ok(store)
    }

    fn lock_conn(&self) -> MutexGuard<'_, Connection> {
        self.conn.lock().unwrap_or_else(|e| e.into_inner())
    }

    fn configure_and_migrate(&self) -> Result<()> {
        let conn = self.lock_conn();
        conn.execute_batch(
            "PRAGMA journal_mode = WAL;
             PRAGMA foreign_keys = ON;
             PRAGMA busy_timeout = 5000;",
        )?;

        conn.execute_batch(
            "CREATE TABLE IF NOT EXISTS schema_migrations (
                version INTEGER PRIMARY KEY,
                applied_at TEXT NOT NULL
            );

            CREATE TABLE IF NOT EXISTS installations (
                id                  INTEGER PRIMARY KEY AUTOINCREMENT,
                game_id             TEXT NOT NULL,
                target_id           TEXT NOT NULL,
                install_path        TEXT NOT NULL,
                install_kind        TEXT NOT NULL,
                status              TEXT NOT NULL,
                installed_tag       TEXT NOT NULL,
                installed_version   TEXT NOT NULL,
                installed_asset     TEXT,
                installed_sha256    TEXT,
                title_id            TEXT,
                mod_folder_name     TEXT,
                source_disc_path    TEXT,
                output_disc_path    TEXT,
                ignored_update_tag  TEXT,
                installed_at        TEXT NOT NULL,
                updated_at          TEXT NOT NULL,
                UNIQUE(game_id, target_id, install_path)
            );

            CREATE TABLE IF NOT EXISTS installed_files (
                id                  INTEGER PRIMARY KEY AUTOINCREMENT,
                installation_id     INTEGER NOT NULL REFERENCES installations(id) ON DELETE CASCADE,
                rel_path            TEXT NOT NULL,
                action              TEXT NOT NULL,
                file_sha256         TEXT,
                backup_relpath      TEXT,
                UNIQUE(installation_id, rel_path)
            );

            CREATE TABLE IF NOT EXISTS saved_locations (
                id                  INTEGER PRIMARY KEY AUTOINCREMENT,
                kind                TEXT NOT NULL,
                label               TEXT NOT NULL,
                path_or_uri         TEXT NOT NULL UNIQUE,
                last_used_at        TEXT NOT NULL
            );

            CREATE TABLE IF NOT EXISTS catalog_cache (
                id                  INTEGER PRIMARY KEY CHECK (id = 1),
                catalog_url         TEXT NOT NULL,
                etag                TEXT,
                raw_json            TEXT NOT NULL,
                fetched_at          TEXT NOT NULL
            );

            CREATE TABLE IF NOT EXISTS settings (
                key                 TEXT PRIMARY KEY,
                value               TEXT NOT NULL
            );",
        )?;

        let now = Utc::now().to_rfc3339();
        conn.execute(
            "INSERT OR IGNORE INTO schema_migrations (version, applied_at) VALUES (1, ?1)",
            params![now],
        )?;
        Ok(())
    }

    pub fn upsert_installation(&self, input: &NewInstallation) -> Result<i64> {
        let conn = self.lock_conn();
        let now = Utc::now().to_rfc3339();
        conn.execute(
            "INSERT INTO installations (
                game_id, target_id, install_path, install_kind, status,
                installed_tag, installed_version, installed_asset, installed_sha256,
                title_id, mod_folder_name, source_disc_path, output_disc_path,
                installed_at, updated_at
            ) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12, ?13, ?14, ?14)
            ON CONFLICT(game_id, target_id, install_path) DO UPDATE SET
                install_kind = excluded.install_kind,
                status = excluded.status,
                installed_tag = excluded.installed_tag,
                installed_version = excluded.installed_version,
                installed_asset = excluded.installed_asset,
                installed_sha256 = excluded.installed_sha256,
                title_id = excluded.title_id,
                mod_folder_name = excluded.mod_folder_name,
                source_disc_path = excluded.source_disc_path,
                output_disc_path = excluded.output_disc_path,
                ignored_update_tag = NULL,
                updated_at = excluded.updated_at",
            params![
                input.game_id,
                input.target_id,
                input.install_path,
                input.install_kind,
                input.status,
                input.installed_tag,
                input.installed_version,
                input.installed_asset,
                input.installed_sha256,
                input.title_id,
                input.mod_folder_name,
                input.source_disc_path,
                input.output_disc_path,
                now,
            ],
        )?;

        let id: i64 = conn.query_row(
            "SELECT id FROM installations WHERE game_id = ?1 AND target_id = ?2 AND install_path = ?3",
            params![input.game_id, input.target_id, input.install_path],
            |row| row.get(0),
        )?;
        Ok(id)
    }

    pub fn list_installations(&self) -> Result<Vec<InstallationRecord>> {
        let conn = self.lock_conn();
        let mut stmt = conn.prepare(
            "SELECT id, game_id, target_id, install_path, install_kind, status,
                    installed_tag, installed_version, installed_asset, installed_sha256,
                    title_id, mod_folder_name, source_disc_path, output_disc_path,
                    ignored_update_tag, installed_at, updated_at
             FROM installations
             ORDER BY updated_at DESC",
        )?;

        let rows = stmt.query_map([], |row| {
            Ok(InstallationRecord {
                id: row.get(0)?,
                game_id: row.get(1)?,
                target_id: row.get(2)?,
                install_path: row.get(3)?,
                install_kind: row.get(4)?,
                status: row.get(5)?,
                installed_tag: row.get(6)?,
                installed_version: row.get(7)?,
                installed_asset: row.get(8)?,
                installed_sha256: row.get(9)?,
                title_id: row.get(10)?,
                mod_folder_name: row.get(11)?,
                source_disc_path: row.get(12)?,
                output_disc_path: row.get(13)?,
                ignored_update_tag: row.get(14)?,
                installed_at: row.get(15)?,
                updated_at: row.get(16)?,
            })
        })?;

        let mut list = Vec::new();
        for row in rows {
            list.push(row?);
        }
        Ok(list)
    }

    pub fn set_ignored_update_tag(&self, installation_id: i64, tag: Option<&str>) -> Result<()> {
        let conn = self.lock_conn();
        conn.execute(
            "UPDATE installations SET ignored_update_tag = ?1 WHERE id = ?2",
            params![tag, installation_id],
        )?;
        Ok(())
    }

    pub fn delete_installation(&self, installation_id: i64) -> Result<()> {
        let conn = self.lock_conn();
        conn.execute(
            "DELETE FROM installations WHERE id = ?1",
            params![installation_id],
        )?;
        Ok(())
    }

    pub fn mark_interrupted_installations(&self) -> Result<usize> {
        let conn = self.lock_conn();
        let affected = conn.execute(
            "UPDATE installations SET status = 'rollback_needed' WHERE status = 'in_progress'",
            [],
        )?;
        Ok(affected)
    }

    pub fn replace_installed_files(
        &self,
        installation_id: i64,
        files: &[InstalledFileRecord],
    ) -> Result<()> {
        let conn = self.lock_conn();
        let tx = conn.unchecked_transaction()?;
        tx.execute(
            "DELETE FROM installed_files WHERE installation_id = ?1",
            params![installation_id],
        )?;
        {
            let mut stmt = tx.prepare(
                "INSERT INTO installed_files (installation_id, rel_path, action, file_sha256, backup_relpath)
                 VALUES (?1, ?2, ?3, ?4, ?5)",
            )?;
            for f in files {
                stmt.execute(params![
                    installation_id,
                    f.rel_path,
                    f.action,
                    f.file_sha256,
                    f.backup_relpath,
                ])?;
            }
        }
        tx.commit()?;
        Ok(())
    }

    pub fn list_installed_files(&self, installation_id: i64) -> Result<Vec<InstalledFileRecord>> {
        let conn = self.lock_conn();
        let mut stmt = conn.prepare(
            "SELECT rel_path, action, file_sha256, backup_relpath
             FROM installed_files
             WHERE installation_id = ?1
             ORDER BY rel_path ASC",
        )?;
        let rows = stmt.query_map(params![installation_id], |row| {
            Ok(InstalledFileRecord {
                rel_path: row.get(0)?,
                action: row.get(1)?,
                file_sha256: row.get(2)?,
                backup_relpath: row.get(3)?,
            })
        })?;
        let mut list = Vec::new();
        for row in rows {
            list.push(row?);
        }
        Ok(list)
    }

    pub fn upsert_saved_location(&self, kind: &str, label: &str, path_or_uri: &str) -> Result<()> {
        let conn = self.lock_conn();
        let now = Utc::now().to_rfc3339();
        conn.execute(
            "INSERT INTO saved_locations (kind, label, path_or_uri, last_used_at)
             VALUES (?1, ?2, ?3, ?4)
             ON CONFLICT(path_or_uri) DO UPDATE SET
                kind = excluded.kind,
                label = excluded.label,
                last_used_at = excluded.last_used_at",
            params![kind, label, path_or_uri, now],
        )?;
        Ok(())
    }

    pub fn list_saved_locations(&self) -> Result<Vec<SavedLocation>> {
        let conn = self.lock_conn();
        let mut stmt = conn.prepare(
            "SELECT id, kind, label, path_or_uri, last_used_at
             FROM saved_locations
             ORDER BY last_used_at DESC",
        )?;
        let rows = stmt.query_map([], |row| {
            Ok(SavedLocation {
                id: row.get(0)?,
                kind: row.get(1)?,
                label: row.get(2)?,
                path_or_uri: row.get(3)?,
                last_used_at: row.get(4)?,
            })
        })?;
        let mut list = Vec::new();
        for row in rows {
            list.push(row?);
        }
        Ok(list)
    }

    pub fn save_catalog_cache(
        &self,
        catalog_url: &str,
        etag: Option<&str>,
        raw_json: &str,
    ) -> Result<()> {
        let conn = self.lock_conn();
        let now = Utc::now().to_rfc3339();
        conn.execute(
            "INSERT INTO catalog_cache (id, catalog_url, etag, raw_json, fetched_at)
             VALUES (1, ?1, ?2, ?3, ?4)
             ON CONFLICT(id) DO UPDATE SET
                catalog_url = excluded.catalog_url,
                etag = excluded.etag,
                raw_json = excluded.raw_json,
                fetched_at = excluded.fetched_at",
            params![catalog_url, etag, raw_json, now],
        )?;
        Ok(())
    }

    pub fn load_catalog_cache(&self) -> Result<Option<CatalogCacheEntry>> {
        let conn = self.lock_conn();
        let row = conn
            .query_row(
                "SELECT catalog_url, etag, raw_json, fetched_at FROM catalog_cache WHERE id = 1",
                [],
                |r| {
                    Ok(CatalogCacheEntry {
                        catalog_url: r.get(0)?,
                        etag: r.get(1)?,
                        raw_json: r.get(2)?,
                        fetched_at: r.get(3)?,
                    })
                },
            )
            .optional()?;
        Ok(row)
    }

    pub fn set_setting(&self, key: &str, value: &str) -> Result<()> {
        let conn = self.lock_conn();
        conn.execute(
            "INSERT INTO settings (key, value) VALUES (?1, ?2)
             ON CONFLICT(key) DO UPDATE SET value = excluded.value",
            params![key, value],
        )?;
        Ok(())
    }

    pub fn get_setting(&self, key: &str) -> Result<Option<String>> {
        let conn = self.lock_conn();
        let val = conn
            .query_row(
                "SELECT value FROM settings WHERE key = ?1",
                params![key],
                |r| r.get(0),
            )
            .optional()?;
        Ok(val)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn persists_installations_receipts_and_interrupted_recovery() {
        let store = StateStore::open_in_memory().unwrap();
        let id = store
            .upsert_installation(&NewInstallation {
                game_id: "xc2-pl".to_string(),
                target_id: "switch-layeredfs".to_string(),
                install_path: "/emu/load/0100E95004038000/Unburger-PL".to_string(),
                install_kind: "switch_emu_yuzu".to_string(),
                status: "in_progress".to_string(),
                installed_tag: "v1.4.0".to_string(),
                installed_version: "1.4.0".to_string(),
                installed_asset: Some("xc2_v1.4.0.zip".to_string()),
                installed_sha256: Some("a".repeat(64)),
                title_id: Some("0100E95004038000".to_string()),
                mod_folder_name: Some("Unburger-PL".to_string()),
                source_disc_path: None,
                output_disc_path: None,
            })
            .unwrap();

        store
            .replace_installed_files(
                id,
                &[InstalledFileRecord {
                    rel_path: "romfs/script.bdat".to_string(),
                    action: "created".to_string(),
                    file_sha256: Some("b".repeat(64)),
                    backup_relpath: None,
                }],
            )
            .unwrap();

        let recovered = store.mark_interrupted_installations().unwrap();
        assert_eq!(recovered, 1);

        let all = store.list_installations().unwrap();
        assert_eq!(all.len(), 1);
        assert_eq!(all[0].status, "rollback_needed");

        let files = store.list_installed_files(id).unwrap();
        assert_eq!(files.len(), 1);
        assert_eq!(files[0].rel_path, "romfs/script.bdat");

        store.delete_installation(id).unwrap();
        assert!(store.list_installed_files(id).unwrap().is_empty());
    }
}
