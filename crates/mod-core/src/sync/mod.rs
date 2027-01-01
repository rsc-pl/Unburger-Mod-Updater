pub mod client;
pub mod discovery;
pub mod names;
pub mod protocol;
pub mod server;
pub mod storage;
pub mod titles;

pub use client::{
    fetch_peer_info, fetch_peer_inventory, pair_with_peer, pull_zip_from_peer,
    pull_zip_from_peer_with_progress, push_zip_to_peer, push_zip_to_peer_with_progress,
    PulledZipInfo,
};
pub use discovery::{detect_local_lan_ips, snapshot_discovered_peers, spawn_lan_discovery};
pub use names::{
    generate_auth_token, generate_device_id, generate_japanese_name, generate_pairing_pin,
};
pub use protocol::{
    load_backup_retention, load_batch_ignored_ids, load_configured_sync_port,
    load_or_create_identity, load_paired_peers, load_preferred_profile, remove_paired_peer,
    save_batch_ignored_ids, save_paired_peers, upsert_paired_peer, DeviceIdentity, DiscoveredPeer,
    PairRequest, PairResponse, PairedPeer, ServerInfoResponse, SwitchProfileInfo, SyncBackupRecord,
    SyncCompareStatus, SyncConflictInfo, SyncInventory, SyncItem, SyncItemComparison, SyncKind,
    SyncTransferResult, DEFAULT_BACKUP_MAX_MODS, DEFAULT_BACKUP_MAX_SAVES,
    SETTING_BACKUP_MAX_MODS, SETTING_BACKUP_MAX_SAVES, SETTING_BATCH_IGNORED_IDS,
    SETTING_CUSTOM_MOD_DIR, SETTING_CUSTOM_SAVE_DIR, SETTING_DEVICE_ID, SETTING_DEVICE_NAME,
    SETTING_PAIRED_PEERS, SETTING_PREFERRED_PROFILE, SETTING_SAVE_HASH_CACHE, SETTING_SYNC_PORT,
    SYNC_DEFAULT_PORT, SYNC_DISCOVERY_PORT,
};
pub use server::{
    constant_time_eq, percent_decode, percent_encode, start_sync_server, BoxFuture,
    IncomingZipRequest, PreparedOutgoingZip, SyncServerBackend,
};
pub use storage::{
    apply_zip_to_directory, apply_zip_to_directory_with_progress, build_catalog_title_map,
    build_sync_item_from_dir, compare_item_lists, compute_file_sha256, compute_mod_dir_stats,
    compute_save_dir_stats, compute_save_dir_stats_cached, copy_dir_recursive, create_sync_backup,
    delete_mod_desktop, delete_sync_backup, find_preferred_yuzu_profile_dir,
    find_yuzu_save_zero_root, is_profile_hex, list_switch_profiles, list_sync_backups,
    load_backup_record, load_save_hash_cache, pack_directory_to_zip,
    pack_directory_to_zip_with_progress, prepare_restore_backup_for_saf, prune_sync_backups,
    resolve_desktop_target_dir, resolve_game_name, restore_sync_backup_desktop, safe_backup_slug,
    save_save_hash_cache, scan_switch_mods_in_roots, scan_switch_saves_in_roots,
    scan_switch_saves_in_roots_cached, toggle_mod_disabled_desktop, unpack_zip_safely,
    unpack_zip_safely_with_progress, DirStats, DISABLED_MODS_DIR_NAME,
};
pub use titles::{builtin_switch_title, clean_switch_title};

#[cfg(test)]
mod tests {
    use std::collections::BTreeMap;
    use std::fs;
    use std::path::PathBuf;
    use std::sync::Arc;

    use chrono::Utc;
    use tempfile::tempdir;
    use tokio::sync::watch;

    use crate::error::Result;
    use crate::state::StateStore;

    use super::*;

    struct TestSyncBackend {
        db_path: PathBuf,
        emu_root: PathBuf,
        staging: PathBuf,
        backups: PathBuf,
        pin: String,
    }

    impl SyncServerBackend for TestSyncBackend {
        fn server_info(&self) -> ServerInfoResponse {
            let store = StateStore::open(&self.db_path).unwrap();
            let id = load_or_create_identity(&store).unwrap();
            ServerInfoResponse {
                device_id: id.device_id,
                name: id.name,
                os: id.os,
                app_version: "0.2.0".to_string(),
            }
        }

        fn staging_dir(&self) -> PathBuf {
            self.staging.clone()
        }

        fn verify_pin(&self, pin: &str) -> bool {
            constant_time_eq(&self.pin, pin)
        }

        fn is_valid_token(&self, token: &str) -> bool {
            let Ok(store) = StateStore::open(&self.db_path) else {
                return false;
            };
            let Ok(peers) = load_paired_peers(&store) else {
                return false;
            };
            peers.iter().any(|p| constant_time_eq(&p.token, token))
        }

        fn accept_pair(&self, req: PairRequest, remote_ip: String) -> Result<PairResponse> {
            let store = StateStore::open(&self.db_path)?;
            let id = load_or_create_identity(&store)?;
            let token = generate_auth_token();
            upsert_paired_peer(
                &store,
                PairedPeer {
                    device_id: req.device_id,
                    name: req.name,
                    os: req.os,
                    host: remote_ip,
                    port: req.port,
                    token: token.clone(),
                    paired_at: Utc::now().to_rfc3339(),
                },
            )?;
            Ok(PairResponse {
                device_id: id.device_id,
                name: id.name,
                os: id.os,
                token,
            })
        }

        fn get_inventory(&self) -> BoxFuture<'_, Result<SyncInventory>> {
            Box::pin(async move {
                let store = StateStore::open(&self.db_path)?;
                let id = load_or_create_identity(&store)?;
                let titles = BTreeMap::new();
                let saves = scan_switch_saves_in_roots(std::slice::from_ref(&self.emu_root), &titles, None)?;
                let mods = scan_switch_mods_in_roots(std::slice::from_ref(&self.emu_root), &[], &titles)?;
                Ok(SyncInventory {
                    device_id: id.device_id,
                    device_name: id.name,
                    os: id.os,
                    saves,
                    mods,
                })
            })
        }

        fn prepare_outgoing_zip(
            &self,
            kind: SyncKind,
            item_id: String,
        ) -> BoxFuture<'_, Result<PreparedOutgoingZip>> {
            Box::pin(async move {
                let titles = BTreeMap::new();
                let items = match kind {
                    SyncKind::Save => {
                        scan_switch_saves_in_roots(std::slice::from_ref(&self.emu_root), &titles, None)?
                    }
                    SyncKind::Mod => {
                        scan_switch_mods_in_roots(std::slice::from_ref(&self.emu_root), &[], &titles)?
                    }
                };
                let item = items
                    .into_iter()
                    .find(|i| i.id.eq_ignore_ascii_case(&item_id))
                    .ok_or_else(|| crate::error::CoreError::NotFound(item_id.clone()))?;
                let src = PathBuf::from(item.local_path.as_deref().unwrap_or(""));
                let zip_path = self
                    .staging
                    .join(format!("out_{}.zip", safe_backup_slug(&item.id)));
                let sha256 = pack_directory_to_zip(&src, &zip_path, kind)?;
                Ok(PreparedOutgoingZip {
                    zip_path,
                    sha256,
                    item,
                })
            })
        }

        fn receive_incoming_zip(
            &self,
            req: IncomingZipRequest,
        ) -> BoxFuture<'_, Result<SyncTransferResult>> {
            Box::pin(async move {
                let titles = BTreeMap::new();
                let existing = match req.kind {
                    SyncKind::Save => {
                        scan_switch_saves_in_roots(std::slice::from_ref(&self.emu_root), &titles, None)?
                    }
                    SyncKind::Mod => {
                        scan_switch_mods_in_roots(std::slice::from_ref(&self.emu_root), &[], &titles)?
                    }
                };
                if !req.force
                    && let Some(local) = existing
                        .iter()
                        .find(|i| i.id.eq_ignore_ascii_case(&req.item_id))
                    && local.last_modified_ms > req.last_modified_ms
                {
                    return Ok(SyncTransferResult {
                        ok: false,
                        conflict: Some(SyncConflictInfo {
                            kind: req.kind,
                            id: req.item_id,
                            local_last_modified: local.last_modified.clone(),
                            local_last_modified_ms: local.last_modified_ms,
                            incoming_last_modified: req.last_modified,
                            incoming_last_modified_ms: req.last_modified_ms,
                            message: "Destination has a newer version".to_string(),
                        }),
                        backup_path: None,
                        target_path: local.local_path.clone(),
                        staged_dir: None,
                        target_source_root: None,
                        rel_target_subpath: None,
                        files_written: 0,
                        sha256: req.zip_sha256,
                        message: "Conflict".to_string(),
                    });
                }

                let target_dir = resolve_desktop_target_dir(
                    req.kind,
                    &req.item_id,
                    &existing,
                    std::slice::from_ref(&self.emu_root),
                    None,
                )?;
                let (files_written, backup) = apply_zip_to_directory(
                    &req.zip_path,
                    &target_dir,
                    &self.staging,
                    &self.backups,
                    req.kind,
                    &req.item_id,
                    &req.game_name,
                )?;
                Ok(SyncTransferResult {
                    ok: true,
                    conflict: None,
                    backup_path: backup.map(|p| p.to_string_lossy().to_string()),
                    target_path: Some(target_dir.to_string_lossy().to_string()),
                    staged_dir: None,
                    target_source_root: None,
                    rel_target_subpath: None,
                    files_written,
                    sha256: req.zip_sha256,
                    message: "Synced".to_string(),
                })
            })
        }
    }

    #[test]
    fn scans_yuzu_depth3_profiles_ryujinx_and_mods() {
        let dir = tempdir().unwrap();
        let yuzu = dir.path().join("eden");
        let prof1 = "00000000000000000000000000000001";
        let prof2 = "00000000000000000000000000000002";
        let tid_xb3 = "010074F013262000";
        let tid_fe = "0100A6301214E000";

        let save1 = yuzu
            .join("nand/user/save/0000000000000000")
            .join(prof1)
            .join(tid_xb3);
        fs::create_dir_all(&save1).unwrap();
        fs::write(save1.join("bf3game00.sav"), b"save-data-v1").unwrap();

        let save2 = yuzu
            .join("nand/user/save/0000000000000000")
            .join(prof2)
            .join(tid_fe);
        fs::create_dir_all(&save2).unwrap();
        fs::write(save2.join("slot0.bin"), b"fe-save").unwrap();

        let mod_dir = yuzu.join("load").join(tid_xb3).join("Unburger-Fix");
        fs::create_dir_all(mod_dir.join("romfs")).unwrap();
        fs::write(mod_dir.join("romfs/msg.bdat"), b"patched-text").unwrap();

        // Ryujinx layout with extraData0
        let ryu = dir.path().join("ryujinx");
        let tid_smt = "010069C01AB82000";
        let ryu_slot = ryu.join("bis/user/save/0000000000000001");
        fs::create_dir_all(ryu_slot.join("0")).unwrap();
        fs::write(ryu_slot.join("0/SysSave"), b"ryu-save").unwrap();
        let tid_num = u64::from_str_radix(tid_smt, 16).unwrap();
        let mut extra = vec![0u8; 0x40];
        extra[0..8].copy_from_slice(&tid_num.to_le_bytes());
        fs::write(ryu_slot.join("extraData0"), &extra).unwrap();

        let profiles = list_switch_profiles(std::slice::from_ref(&yuzu));
        assert_eq!(profiles.len(), 2);

        let titles = BTreeMap::new();
        let saves_all = scan_switch_saves_in_roots(&[yuzu.clone(), ryu.clone()], &titles, None).unwrap();
        assert_eq!(saves_all.len(), 3);
        assert!(saves_all.iter().any(|s| s.title_id == tid_xb3 && s.game_name == "Xenoblade 3"));
        assert!(saves_all.iter().any(|s| s.title_id == tid_smt && s.game_name == "Shin Megami Tensei V: Vengeance"));

        let saves_prof2 = scan_switch_saves_in_roots(std::slice::from_ref(&yuzu), &titles, Some(prof2)).unwrap();
        assert_eq!(saves_prof2.len(), 1);
        assert_eq!(saves_prof2[0].title_id, tid_fe);

        let mods = scan_switch_mods_in_roots(&[yuzu], &[], &titles).unwrap();
        assert_eq!(mods.len(), 1);
        assert_eq!(mods[0].id, format!("{tid_xb3}/Unburger-Fix"));
        assert_eq!(mods[0].game_name, "Xenoblade 3");
    }

    #[test]
    fn creates_and_restores_sync_backups_and_allocates_ryujinx_slot() {
        let dir = tempdir().unwrap();
        let backups = dir.path().join("backups");
        let staging = dir.path().join("staging");
        let target = dir.path().join("save_target");
        fs::create_dir_all(&target).unwrap();
        fs::write(target.join("main.sav"), b"original-progress").unwrap();

        let incoming_src = dir.path().join("incoming");
        fs::create_dir_all(&incoming_src).unwrap();
        fs::write(incoming_src.join("main.sav"), b"new-progress").unwrap();
        let zip_path = staging.join("incoming.zip");
        pack_directory_to_zip(&incoming_src, &zip_path, SyncKind::Save).unwrap();

        let (written, backup_opt) = apply_zip_to_directory(
            &zip_path,
            &target,
            &staging,
            &backups,
            SyncKind::Save,
            "010074F013262000",
            "Xenoblade 3",
        )
        .unwrap();
        assert_eq!(written, 1);
        assert_eq!(fs::read(target.join("main.sav")).unwrap(), b"new-progress");
        let backup_zip = backup_opt.expect("backup should be created");

        let listed = list_sync_backups(&backups).unwrap();
        assert_eq!(listed.len(), 1);
        assert_eq!(listed[0].game_name, "Xenoblade 3");

        let (restored_files, restored_dir) =
            restore_sync_backup_desktop(&backups, &staging, &backup_zip.to_string_lossy()).unwrap();
        assert_eq!(restored_files, 1);
        assert_eq!(restored_dir, target);
        assert_eq!(fs::read(target.join("main.sav")).unwrap(), b"original-progress");

        // Ryujinx new save allocation
        let ryu = dir.path().join("ryu");
        fs::create_dir_all(ryu.join("mods/contents")).unwrap();
        fs::write(ryu.join("Config.json"), b"{}").unwrap();
        let allocated = resolve_desktop_target_dir(
            SyncKind::Save,
            "010074F013262000",
            &[],
            std::slice::from_ref(&ryu),
            None,
        )
        .unwrap();
        assert!(allocated.ends_with("0000000000000001/0"));
        assert!(allocated.parent().unwrap().join("extraData0").is_file());
    }

    #[tokio::test]
    async fn full_lan_pair_inventory_push_conflict_and_pull_roundtrip() {
        let server_dir = tempdir().unwrap();
        let client_dir = tempdir().unwrap();

        let server_emu = server_dir.path().join("eden");
        let prof = "00000000000000000000000000000001";
        let tid_existing = "010074F013262000";
        let tid_new_only_on_client = "0100A6301214E000";

        let srv_save = server_emu
            .join("nand/user/save/0000000000000000")
            .join(prof)
            .join(tid_existing);
        fs::create_dir_all(&srv_save).unwrap();
        fs::write(srv_save.join("save0.dat"), b"server-save-bytes").unwrap();

        let backend = Arc::new(TestSyncBackend {
            db_path: server_dir.path().join("state.db"),
            emu_root: server_emu.clone(),
            staging: server_dir.path().join("staging"),
            backups: server_dir.path().join("backups"),
            pin: "424242".to_string(),
        });

        let (tx, rx) = watch::channel(false);
        let port = start_sync_server(0, backend.clone(), rx).await.unwrap();

        let info = fetch_peer_info("127.0.0.1", port).await.unwrap();
        assert_eq!(info.app_version, "0.2.0");

        let client_store = StateStore::open(&client_dir.path().join("state.db")).unwrap();
        let client_id = load_or_create_identity(&client_store).unwrap();

        // Wrong PIN rejected
        assert!(pair_with_peer("127.0.0.1", port, "000000", &client_id, SYNC_DEFAULT_PORT)
            .await
            .is_err());

        // Right PIN succeeds and returns Bearer token
        let paired = pair_with_peer("127.0.0.1", port, "424242", &client_id, SYNC_DEFAULT_PORT)
            .await
            .unwrap();
        assert_eq!(paired.token.len(), 64);

        // Fetch remote inventory
        let inv = fetch_peer_inventory(&paired).await.unwrap();
        assert_eq!(inv.saves.len(), 1);
        assert_eq!(inv.saves[0].title_id, tid_existing);

        // Push a brand new game save that does not exist on server yet
        let new_save_src = client_dir.path().join("new_save");
        fs::create_dir_all(&new_save_src).unwrap();
        fs::write(new_save_src.join("slot1.sav"), b"brand-new-game").unwrap();
        let zip_new = client_dir.path().join("new.zip");
        let sha_new = pack_directory_to_zip(&new_save_src, &zip_new, SyncKind::Save).unwrap();

        let push_res = push_zip_to_peer(
            &paired,
            SyncKind::Save,
            tid_new_only_on_client,
            "Fire Emblem Engage",
            &Utc::now().to_rfc3339(),
            Utc::now().timestamp_millis(),
            &zip_new,
            &sha_new,
            false,
        )
        .await
        .unwrap();
        assert!(push_res.ok);
        assert_eq!(push_res.files_written, 1);

        // Pushing an OLDER timestamp over existing save triggers 409 conflict
        let old_src = client_dir.path().join("old_save");
        fs::create_dir_all(&old_src).unwrap();
        fs::write(old_src.join("save0.dat"), b"older-save").unwrap();
        let zip_old = client_dir.path().join("old.zip");
        let sha_old = pack_directory_to_zip(&old_src, &zip_old, SyncKind::Save).unwrap();

        let conflict_res = push_zip_to_peer(
            &paired,
            SyncKind::Save,
            tid_existing,
            "Xenoblade 3",
            "2020-01-01T00:00:00Z",
            1_577_836_800_000,
            &zip_old,
            &sha_old,
            false,
        )
        .await
        .unwrap();
        assert!(!conflict_res.ok);
        assert!(conflict_res.conflict.is_some());

        // Forced push succeeds and creates a backup on server
        let forced_res = push_zip_to_peer(
            &paired,
            SyncKind::Save,
            tid_existing,
            "Xenoblade 3",
            "2020-01-01T00:00:00Z",
            1_577_836_800_000,
            &zip_old,
            &sha_old,
            true,
        )
        .await
        .unwrap();
        assert!(forced_res.ok);
        assert!(forced_res.backup_path.is_some());

        // Pull from server verifies SHA-256 and unpacks cleanly
        let pulled_zip = client_dir.path().join("pulled.zip");
        let pulled_info = pull_zip_from_peer(&paired, SyncKind::Save, tid_existing, &pulled_zip)
            .await
            .unwrap();
        assert_eq!(pulled_info.game_name, "Xenoblade 3");
        let unpacked = client_dir.path().join("unpacked");
        unpack_zip_safely(&pulled_zip, &unpacked).unwrap();
        assert_eq!(fs::read(unpacked.join("save0.dat")).unwrap(), b"older-save");

        let _ = tx.send(true);
    }

    #[test]
    fn handles_special_mod_names_and_cross_platform_case_insensitive_digests() {
        let dir = tempdir().unwrap();
        let emu = dir.path().join("eden");
        fs::create_dir_all(emu.join("load")).unwrap();
        let tid = "010074F013262000";

        // Mod names containing '+' and '...' must resolve and roundtrip through percent encoding.
        let special_id = format!("{tid}/60FPS + Dynamic Res...");
        assert_eq!(percent_decode(&percent_encode(&special_id)), special_id);
        let target = resolve_desktop_target_dir(
            SyncKind::Mod,
            &special_id,
            &[],
            std::slice::from_ref(&emu),
            None,
        )
        .unwrap();
        assert!(target.ends_with("60FPS + Dynamic Res..."));

        // Different directory casing ('RomFS' vs 'romfs') + Android '.nomedia' must produce identical digests.
        let mod_a = dir.path().join("mod_a");
        let mod_b = dir.path().join("mod_b");
        fs::create_dir_all(mod_a.join("romfs")).unwrap();
        fs::create_dir_all(mod_b.join("RomFS")).unwrap();
        fs::write(mod_a.join("romfs/Data.bdat"), b"hello-world").unwrap();
        fs::write(mod_b.join("RomFS/data.bdat"), b"hello-world").unwrap();
        fs::write(mod_b.join(".nomedia"), b"").unwrap();

        let stats_a = compute_mod_dir_stats(&mod_a).unwrap();
        let stats_b = compute_mod_dir_stats(&mod_b).unwrap();
        assert_eq!(stats_a.sha256, stats_b.sha256);
        assert_eq!(stats_a.file_count, stats_b.file_count);
    }

    #[test]
    fn embedded_switch_titledb_resolves_titles_offline() {
        assert_eq!(builtin_switch_title("010074F013262000"), Some("Xenoblade 3"));
        assert_eq!(
            builtin_switch_title("010065301A2E0000"),
            Some("Star Ocean: The Second Story R")
        );
        assert_eq!(
            builtin_switch_title("010069401ADB8000"),
            Some("Unicorn Overlord")
        );
        assert_eq!(
            builtin_switch_title("0100F2C0115B6000"),
            Some("The Legend of Zelda: Tears of the Kingdom")
        );
    }

    #[test]
    fn toggle_and_delete_mod_with_backup_and_pruning() {
        let tmp = tempdir().unwrap();
        let emu = tmp.path().join("eden");
        let backups = tmp.path().join("backups");
        let tid = "010074F013262000";
        let mod_dir = emu.join("load").join(tid).join("MyMod");
        fs::create_dir_all(mod_dir.join("romfs")).unwrap();
        fs::write(mod_dir.join("romfs").join("data.bin"), b"hello").unwrap();

        // Disable mod -> moved into .unburger_disabled_mods
        let disabled_dir = toggle_mod_disabled_desktop(&mod_dir, &emu, tid, "MyMod", false).unwrap();
        assert!(!mod_dir.exists());
        assert!(disabled_dir.is_dir());

        let titles = BTreeMap::new();
        let scanned_disabled =
            scan_switch_mods_in_roots(std::slice::from_ref(&emu), &[], &titles).unwrap();
        assert_eq!(scanned_disabled.len(), 1);
        assert!(scanned_disabled[0].disabled);

        // Re-enable mod -> back in load/<TID>/MyMod
        let enabled_dir = toggle_mod_disabled_desktop(&disabled_dir, &emu, tid, "MyMod", true).unwrap();
        assert_eq!(enabled_dir, mod_dir);
        assert!(mod_dir.is_dir());
        let scanned_enabled =
            scan_switch_mods_in_roots(std::slice::from_ref(&emu), &[], &titles).unwrap();
        assert_eq!(scanned_enabled.len(), 1);
        assert!(!scanned_enabled[0].disabled);

        // Create 3 backups then delete mod (4th backup), then prune down to 2
        for _ in 0..3 {
            let _ = create_sync_backup(
                &backups,
                SyncKind::Mod,
                &format!("{tid}/MyMod"),
                "Xenoblade 3",
                &mod_dir,
                None,
                None,
            )
            .unwrap();
            std::thread::sleep(std::time::Duration::from_millis(5));
        }
        let del_bkp = delete_mod_desktop(&mod_dir, &backups, &format!("{tid}/MyMod"), "Xenoblade 3").unwrap();
        assert!(del_bkp.is_some());
        assert!(!mod_dir.exists());
        assert_eq!(list_sync_backups(&backups).unwrap().len(), 4);

        let (removed, freed) = prune_sync_backups(&backups, 5, 2).unwrap();
        assert_eq!(removed, 2);
        assert!(freed > 0);
        assert_eq!(list_sync_backups(&backups).unwrap().len(), 2);
    }
}
