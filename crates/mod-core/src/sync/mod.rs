pub mod client;
pub mod discovery;
pub mod emulators;
pub mod names;
pub mod portable_config;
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
pub use emulators::{
    apply_zip_to_single_file, detect_extra_emulator_roots, first_zip_entry_filename,
    pack_single_file_to_zip, read_param_sfo_title, scan_extra_emulator_items,
};
pub use names::{
    generate_auth_token, generate_device_id, generate_japanese_name, generate_pairing_pin,
};
pub use portable_config::{
    create_emulator_backup_bundle, filter_ppsspp_ini, filter_ps2_ini, filter_retroarch_cfg,
    inspect_emulator_backup_bundle, is_retroarch_portable_key, merge_ppsspp_ini, merge_ps2_ini,
    merge_retroarch_cfg, restore_emulator_backup_bundle, scan_available_bundle_sections,
    BundleRestoreResult, BundleSectionSummary, EmulatorBackupBundleManifest,
    BUNDLE_MANIFEST_FILENAME,
};
pub use protocol::{
    load_backup_retention, load_batch_ignored_ids, load_configured_sync_port, load_emulator_roots,
    load_or_create_identity, load_paired_peers, load_preferred_profile, remove_paired_peer,
    save_batch_ignored_ids, save_emulator_roots, save_paired_peers, upsert_paired_peer,
    DeviceIdentity, DiscoveredPeer, EmulatorSyncRoot, PairRequest, PairResponse, PairedPeer,
    ServerInfoResponse, SwitchProfileInfo, SyncBackupRecord, SyncCompareStatus, SyncConflictInfo,
    SyncInventory, SyncItem, SyncItemComparison, SyncItemStorage, SyncKind, SyncPlatform,
    SyncTransferResult, DEFAULT_BACKUP_MAX_MODS, DEFAULT_BACKUP_MAX_SAVES,
    SETTING_BACKUP_MAX_MODS, SETTING_BACKUP_MAX_SAVES, SETTING_BATCH_IGNORED_IDS,
    SETTING_CUSTOM_MOD_DIR, SETTING_CUSTOM_SAVE_DIR, SETTING_DEVICE_ID, SETTING_DEVICE_NAME,
    SETTING_EMU_ROOTS, SETTING_PAIRED_PEERS, SETTING_PREFERRED_PROFILE, SETTING_SAVE_HASH_CACHE,
    SETTING_SYNC_PORT, SYNC_DEFAULT_PORT, SYNC_DISCOVERY_PORT,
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
    find_yuzu_save_zero_root, is_profile_hex, is_switch_save_title_id, list_switch_profiles,
    list_sync_backups, load_backup_record, load_save_hash_cache, pack_directory_to_zip,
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
                        staged_file: None,
                        is_single_file: false,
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
                    staged_file: None,
                    is_single_file: false,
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
        extra[0x20] = 1; // SaveDataType::Account
        fs::write(ryu_slot.join("ExtraData0"), &extra).unwrap();

        // Add a newer Ryujinx Cache slot (SaveDataType=5) for the same game; it MUST be ignored.
        let ryu_cache_slot = ryu.join("bis/user/save/0000000000000002");
        fs::create_dir_all(ryu_cache_slot.join("0")).unwrap();
        fs::write(ryu_cache_slot.join("0/cache.bin"), b"not-a-save").unwrap();
        let mut cache_extra = vec![0u8; 0x40];
        cache_extra[0..8].copy_from_slice(&tid_num.to_le_bytes());
        cache_extra[0x20] = 5; // SaveDataType::Cache
        fs::write(ryu_cache_slot.join("ExtraData0"), &cache_extra).unwrap();

        let profiles = list_switch_profiles(std::slice::from_ref(&yuzu));
        assert_eq!(profiles.len(), 2);

        let titles = BTreeMap::new();
        let saves_all = scan_switch_saves_in_roots(&[yuzu.clone(), ryu.clone()], &titles, None).unwrap();
        assert_eq!(saves_all.len(), 3);
        assert!(saves_all.iter().any(|s| s.title_id == tid_xb3 && s.game_name == "Xenoblade 3"));
        let smt_save = saves_all
            .iter()
            .find(|s| s.title_id == tid_smt)
            .expect("SMT V Account save must be detected");
        assert_eq!(smt_save.game_name, "Shin Megami Tensei V: Vengeance");
        assert!(
            smt_save
                .local_path
                .as_deref()
                .unwrap_or("")
                .contains("0000000000000001"),
            "Account save slot 1 must not be shadowed by Cache slot 2"
        );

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

    #[test]
    fn retroarch_portable_config_merge_and_selective_bundle_restore() {
        let tmp = tempdir().unwrap();
        let src_ra = tmp.path().join("pc_retroarch");
        let dst_ra = tmp.path().join("handheld_retroarch");
        let backups = tmp.path().join("backups");
        fs::create_dir_all(src_ra.join("config/mGBA")).unwrap();
        fs::create_dir_all(src_ra.join("config/remaps/mGBA")).unwrap();
        fs::create_dir_all(src_ra.join("saves/mGBA")).unwrap();
        fs::create_dir_all(&dst_ra).unwrap();
        fs::create_dir_all(dst_ra.join("saves")).unwrap();

        fs::write(
            src_ra.join("retroarch.cfg"),
            "system_directory = \"C:\\\\RetroArch\\\\system\"\n\
             video_driver = \"d3d11\"\n\
             video_filter = \"C:\\\\RetroArch\\\\filters\\\\Normal2x.filt\"\n\
             input_overlay = \":/overlays/gba.cfg\"\n\
             rewind_enable = \"true\"\n\
             run_ahead_enabled = \"true\"\n\
             input_enable_hotkey_btn = \"8\"\n\
             cheevos_token = \"SECRET\"\n",
        )
        .unwrap();
        fs::write(src_ra.join("config/mGBA/mGBA.opt"), "mgba_solar_sensor_level = \"3\"\n").unwrap();
        fs::write(src_ra.join("config/remaps/mGBA/mGBA.rmp"), "input_player1_btn_a = \"0\"\n").unwrap();
        fs::write(src_ra.join("saves/mGBA/Mother 3.srm"), b"pc-save-data").unwrap();

        // Target handheld already has Android paths, Vulkan driver, a non-UTF-8 byte in a local
        // device label, and its own save!
        let mut dst_cfg_bytes = b"system_directory = \"/storage/emulated/0/RetroArch/system\"\n\
video_driver = \"vulkan\"\n\
audio_device = \"Audio"
            .to_vec();
        dst_cfg_bytes.push(0xFF);
        dst_cfg_bytes.extend_from_slice(b"Dev\"\nrewind_enable = \"false\"\n");
        fs::write(dst_ra.join("retroarch.cfg"), &dst_cfg_bytes).unwrap();
        fs::write(dst_ra.join("saves/Mother 3.srm"), b"handheld-save-keep").unwrap();

        let bundle_zip = tmp.path().join("ra_backup.zip");
        let manifest = create_emulator_backup_bundle(
            SyncPlatform::Retroarch,
            &src_ra,
            &bundle_zip,
            &[
                "cfg".to_string(),
                "core_options".to_string(),
                "remaps".to_string(),
                "saves".to_string(),
            ],
            "MyPC",
        )
        .unwrap();
        assert_eq!(manifest.platform, SyncPlatform::Retroarch);
        assert_eq!(manifest.sections.len(), 4);

        let inspected = inspect_emulator_backup_bundle(&bundle_zip).unwrap();
        assert_eq!(inspected.sections.len(), 4);

        // Selectively restore ONLY cfg + core_options + remaps (do NOT overwrite saves!)
        let res = restore_emulator_backup_bundle(
            &bundle_zip,
            &dst_ra,
            &[
                "cfg".to_string(),
                "core_options".to_string(),
                "remaps".to_string(),
            ],
            &backups,
        )
        .unwrap();
        assert_eq!(res.merged_configs, 1);
        assert!(res.backup_zip.is_some());

        let merged_cfg = fs::read_to_string(dst_ra.join("retroarch.cfg")).unwrap();
        // Device-specific paths and driver MUST be preserved!
        assert!(merged_cfg.contains("system_directory = \"/storage/emulated/0/RetroArch/system\""));
        assert!(merged_cfg.contains("video_driver = \"vulkan\""));
        // Portable user settings MUST be merged!
        assert!(merged_cfg.contains("rewind_enable = \"true\""));
        assert!(merged_cfg.contains("run_ahead_enabled = \"true\""));
        assert!(merged_cfg.contains("input_enable_hotkey_btn = \"8\""));
        // Private tokens and device-specific value paths MUST NOT leak; relative paths MUST stay!
        assert!(!merged_cfg.contains("SECRET"));
        assert!(!merged_cfg.contains("Normal2x.filt"));
        assert!(merged_cfg.contains("input_overlay = \":/overlays/gba.cfg\""));
        // Core options & remaps restored!
        assert!(dst_ra.join("config/mGBA/mGBA.opt").is_file());
        assert!(dst_ra.join("config/remaps/mGBA/mGBA.rmp").is_file());
        // Unselected saves MUST remain untouched!
        assert_eq!(
            fs::read(dst_ra.join("saves/Mother 3.srm")).unwrap(),
            b"handheld-save-keep"
        );
    }

    #[test]
    fn single_file_save_sync_and_ps2_ini_merge_and_param_sfo() {
        let tmp = tempdir().unwrap();

        // 1. Single-file save sync does not touch sibling saves
        let src_dir = tmp.path().join("src_saves");
        let dst_dir = tmp.path().join("dst_saves");
        let backups = tmp.path().join("backups");
        fs::create_dir_all(&src_dir).unwrap();
        fs::create_dir_all(&dst_dir).unwrap();
        fs::write(src_dir.join("GameA.srm"), b"new-srm-payload").unwrap();
        fs::write(dst_dir.join("GameA.srm"), b"old-srm-payload").unwrap();
        fs::write(dst_dir.join("GameB.srm"), b"untouched-sibling").unwrap();

        let zip_path = tmp.path().join("gamea.zip");
        pack_single_file_to_zip(&src_dir.join("GameA.srm"), &zip_path).unwrap();
        let (written, bkp) = apply_zip_to_single_file(
            &zip_path,
            &dst_dir.join("GameA.srm"),
            &backups,
            "ra:gamea.srm",
            "GameA",
        )
        .unwrap();
        assert_eq!(written, 1);
        let bkp_path = bkp.expect("single-file backup must be created");
        assert_eq!(fs::read(dst_dir.join("GameA.srm")).unwrap(), b"new-srm-payload");
        assert_eq!(fs::read(dst_dir.join("GameB.srm")).unwrap(), b"untouched-sibling");
        assert_eq!(
            first_zip_entry_filename(&zip_path).as_deref(),
            Some("GameA.srm")
        );

        // Restoring a single-file backup must restore the file itself, never turning it into a folder.
        let staging_dir = tmp.path().join("staging_restore");
        let (restored_files, restored_target) =
            restore_sync_backup_desktop(&backups, &staging_dir, &bkp_path.to_string_lossy())
                .unwrap();
        assert_eq!(restored_files, 1);
        assert_eq!(restored_target, dst_dir.join("GameA.srm"));
        assert!(dst_dir.join("GameA.srm").is_file());
        assert_eq!(fs::read(dst_dir.join("GameA.srm")).unwrap(), b"old-srm-payload");
        assert_eq!(fs::read(dst_dir.join("GameB.srm")).unwrap(), b"untouched-sibling");

        // 2. PS2 INI portable merge keeps local [Folders] & Renderer (including UTF-8 BOM)
        let local_ini = "\u{feff}[Folders]\nBios = /android/bios\n\n[EmuCore/GS]\nRenderer = 14\nupscale_multiplier = 1\n";
        let remote_ini = "\u{feff}[Folders]\nBios = C:\\PS2\\bios\n\n[EmuCore/GS]\nRenderer = 12\nupscale_multiplier = 3\n\n[EmuCore/Speedhacks]\nvuThread = true\n";
        let merged = merge_ps2_ini(local_ini, &filter_ps2_ini(remote_ini));
        assert!(merged.contains("Bios = /android/bios"));
        assert!(merged.contains("Renderer = 14"));
        assert!(merged.contains("upscale_multiplier = 3"));
        assert!(merged.contains("vuThread = true"));
        assert!(!merged.contains("C:\\PS2\\bios"));

        // 3. Synthetic PARAM.SFO parser reads UTF-8 TITLE cleanly
        let key_bytes = b"TITLE\0";
        let val_bytes = b"Sol Trigger\0";
        let key_table_start = 20u32 + 16u32;
        let data_table_start = key_table_start + 8u32;
        let mut sfo = Vec::new();
        sfo.extend_from_slice(b"\x00PSF");
        sfo.extend_from_slice(&[1, 1, 0, 0]);
        sfo.extend_from_slice(&key_table_start.to_le_bytes());
        sfo.extend_from_slice(&data_table_start.to_le_bytes());
        sfo.extend_from_slice(&1u32.to_le_bytes());
        // Entry 0: key_off=0, fmt=0x0204, len=12, max_len=12, data_off=0
        sfo.extend_from_slice(&0u16.to_le_bytes());
        sfo.extend_from_slice(&0x0204u16.to_le_bytes());
        sfo.extend_from_slice(&(val_bytes.len() as u32).to_le_bytes());
        sfo.extend_from_slice(&(val_bytes.len() as u32).to_le_bytes());
        sfo.extend_from_slice(&0u32.to_le_bytes());
        sfo.extend_from_slice(key_bytes);
        sfo.extend_from_slice(&[0, 0]); // pad to 8
        sfo.extend_from_slice(val_bytes);
        let sfo_path = tmp.path().join("PARAM.SFO");
        fs::write(&sfo_path, &sfo).unwrap();
        assert_eq!(read_param_sfo_title(&sfo_path).as_deref(), Some("Sol Trigger"));
    }

    #[test]
    fn switch_title_id_distinguishes_base_dlc_update_and_switch2() {
        assert!(is_switch_save_title_id("010074F013262000"));
        assert!(is_switch_save_title_id("040074F013262001"));
        assert!(is_switch_save_title_id("04007EF01F8AE000"));
        // Switch 1 DLC and Update IDs must never be treated as standalone save directories.
        assert!(!is_switch_save_title_id("010074F013262001"));
        assert!(!is_switch_save_title_id("010074F013262800"));
        assert!(!is_switch_save_title_id("010074F013263001"));

        let mut map = BTreeMap::new();
        map.insert("010074F013262000".to_string(), "Xenoblade 3".to_string());
        map.insert(
            "040074F013262001".to_string(),
            "Xenoblade 3 (Switch 2)".to_string(),
        );
        assert_eq!(resolve_game_name("010074F013262000", &map, None), "Xenoblade 3");
        assert_eq!(
            resolve_game_name("040074F013262001", &map, None),
            "Xenoblade 3 (Switch 2)"
        );
        assert_eq!(
            resolve_game_name("010074F013262800", &map, None),
            "Xenoblade 3 (Update)"
        );
        assert_eq!(
            resolve_game_name("010074F013263001", &map, None),
            "Xenoblade 3 (DLC)"
        );
        assert_eq!(
            resolve_game_name("010074F013262001", &map, None),
            "Xenoblade 3 (DLC)"
        );
    }
}
