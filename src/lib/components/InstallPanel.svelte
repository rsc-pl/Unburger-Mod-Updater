<script lang="ts">
  import { invoke } from "@tauri-apps/api/core";
  import { listen } from "@tauri-apps/api/event";
  import { open } from "@tauri-apps/plugin-dialog";
  import { onDestroy, tick } from "svelte";
  import { cubicOut } from "svelte/easing";
  import { fade, fly } from "svelte/transition";
  import {
    isAndroidSafAvailable,
    isContentUri,
    safCheckExpectedFiles,
    safDeleteRelPath,
    safGetNativeLibDir,
    safInspectSwitchTree,
    safPickDirectory,
    safPickFile,
    safPullDocumentToCache,
    safPullFileToCache,
    safPushFileFromCache,
    safSetKeepScreenOn,
    safSyncStagingToTree,
  } from "../androidSaf";
  import { resolveLocalized, t, type Locale } from "../i18n";
  import { renderMarkdown } from "../markdown";
  import type {
    CliOptionSpec,
    DetectedLocation,
    DiscHashes,
    GameEntry,
    HostInfo,
    InstallationRecord,
    InstallResult,
    OptionalPatchSpec,
    OptionalPatchStatus,
    SwitchInspection,
    TargetEntry,
    UpdateCheckItem,
  } from "../types";

  let {
    game,
    host,
    locale,
    installations,
    updateItems,
    detectedSwitchEmus,
    defaultSwitch1Dir,
    switch1Dirs = [],
    separateSwitch2,
    defaultSwitch2Dir,
    switch2Dirs = [],
    onStateChanged,
  }: {
    game: GameEntry;
    host: HostInfo;
    locale: Locale;
    installations: InstallationRecord[];
    updateItems: UpdateCheckItem[];
    detectedSwitchEmus: DetectedLocation[];
    defaultSwitch1Dir: string;
    switch1Dirs?: string[];
    separateSwitch2: boolean;
    defaultSwitch2Dir: string;
    switch2Dirs?: string[];
    onStateChanged: () => Promise<void>;
  } = $props();

  let selectedTargetId = $state("");
  let targetDir = $state("");
  let sourceDiscPath = $state("");
  let outputDiscDir = $state("");
  let selectedTitleId = $state("");

  let switchInspection = $state<SwitchInspection | null>(null);
  let switchInspectError = $state<string | null>(null);
  let safSwitchBaseSubpath = $state("");
  let discHashes = $state<DiscHashes | null>(null);
  let discVerifyOk = $state<boolean | null>(null);
  let discInspecting = $state(false);
  let sourceDiscDisplayName = $state("");
  let optionalStatuses = $state<Record<string, OptionalPatchStatus>>({});
  let optionalBusyId = $state<string | null>(null);
  let cliOptionStates = $state<Record<string, boolean>>({});

  let busy = $state(false);
  let progressPct = $state<number | null>(null);
  let progressIndeterminate = $state(false);
  let statusMessage = $state<string | null>(null);
  let errorMessage = $state<string | null>(null);
  let logs = $state<string[]>([]);
  let showFullNotes = $state(false);
  let showDroidDeckGuide = $state(false);
  let notesInnerEl = $state<HTMLDivElement | null>(null);
  let notesExpandedPx = $state(600);
  let progressEl = $state<HTMLDivElement | null>(null);

  const rawChangelog = $derived(resolveLocalized(game.latest_release.changelog, locale).trim());
  const changelogHtml = $derived(rawChangelog ? renderMarkdown(rawChangelog) : "");
  const isLongChangelog = $derived(
    rawChangelog.length > 260 || rawChangelog.split("\n").length > 5
  );

  function toggleFullNotes() {
    if (notesInnerEl) {
      notesExpandedPx = Math.max(notesInnerEl.scrollHeight + 16, 160);
    }
    showFullNotes = !showFullNotes;
  }

  async function scrollToProgress() {
    await tick();
    progressEl?.scrollIntoView({ behavior: "smooth", block: "center" });
  }

  const target: TargetEntry | undefined = $derived(
    game.targets.find((x) => x.id === selectedTargetId) ?? game.targets[0]
  );

  const isPatchTarget = $derived(
    target?.target_kind === "disc_image" || target?.target_kind === "rom_file"
  );

  const existingInstall: InstallationRecord | undefined = $derived(
    installations.find((i) => i.game_id === game.id && i.target_id === target?.id)
  );

  const updateItem: UpdateCheckItem | undefined = $derived(
    updateItems.find((u) => u.game_id === game.id && u.target_id === target?.id)
  );

  const activeAsset = $derived(
    target ? (target.resolved_assets[host.host_key] ?? target.resolved_assets.any) : undefined
  );

  const optionalPatches: OptionalPatchSpec[] = $derived(target?.optional_patches ?? []);
  const cliOptions: CliOptionSpec[] = $derived(target?.cli_options ?? []);

  const isAndroidDownloadOnly = $derived(
    host.is_android &&
      target?.android_notes?.mode !== "native" &&
      (target?.android_notes?.mode === "download_and_droiddeck" ||
        target?.android_notes?.mode === "download_only" ||
        target?.target_kind === "pc_dir")
  );

  const showAndroidPcGuide = $derived(
    host.is_android && target?.target_kind === "pc_dir"
  );

  const savedSwitchQuickDirs = $derived.by(() => {
    if (target?.target_kind !== "switch_layeredfs") return [];
    const list =
      target.platform_badge === "switch2" && separateSwitch2 && switch2Dirs.length > 0
        ? switch2Dirs
        : switch1Dirs;
    return list.filter((p) => p.trim().length > 0);
  });

  function shortFolderLabel(path: string): string {
    const clean = path.trim();
    if (clean.startsWith("content://")) {
      try {
        const decoded = decodeURIComponent(clean);
        const afterTree = decoded.includes("/tree/") ? decoded.split("/tree/")[1] : decoded;
        return afterTree.length > 36 ? `…${afterTree.slice(-34)}` : afterTree;
      } catch {
        return clean.slice(0, 36);
      }
    }
    const parts = clean.replace(/\\/g, "/").split("/").filter(Boolean);
    if (parts.length <= 2) return clean;
    return parts.slice(-2).join("/");
  }

  $effect(() => {
    if (game.targets.length > 0 && !game.targets.some((x) => x.id === selectedTargetId)) {
      selectedTargetId = game.targets[0].id;
    }
  });

  $effect(() => {
    const opts = cliOptions;
    const init: Record<string, boolean> = {};
    for (const o of opts) {
      init[o.id] = o.default_enabled;
    }
    cliOptionStates = init;
  });

  function collectExtraCliArgs(): string[] {
    const out: string[] = [];
    for (const o of cliOptions) {
      const enabled = cliOptionStates[o.id] ?? o.default_enabled;
      const list = enabled ? o.args_when_enabled : o.args_when_disabled;
      if (list && list.length > 0) {
        out.push(...list);
      }
    }
    return out;
  }

  $effect(() => {
    const curTarget = target;
    const inst = existingInstall;
    optionalStatuses = {};
    if (inst) {
      if (inst.install_path) targetDir = inst.install_path;
      if (inst.source_disc_path) sourceDiscPath = inst.source_disc_path;
      if (inst.title_id) selectedTitleId = inst.title_id;
      if (curTarget?.target_kind === "switch_layeredfs" && inst.install_path) {
        inspectSwitch(inst.install_path);
      }
      if (curTarget?.optional_patches?.length && inst.install_path) {
        refreshOptionalStatuses(inst.install_path);
      }
      return;
    }
    if (curTarget?.target_kind === "switch_layeredfs") {
      const preferred =
        curTarget.platform_badge === "switch2" && separateSwitch2 && defaultSwitch2Dir
          ? defaultSwitch2Dir
          : defaultSwitch1Dir;
      targetDir = preferred;
      if (preferred) {
        inspectSwitch(preferred);
      } else {
        switchInspection = null;
      }
    } else if (curTarget?.target_kind === "pc_dir") {
      targetDir = "";
    }
  });

  let unlistenProgress: (() => void) | null = null;
  let unlistenStage: (() => void) | null = null;
  let unlistenLog: (() => void) | null = null;

  onDestroy(() => {
    unlistenProgress?.();
    unlistenStage?.();
    unlistenLog?.();
  });

  async function inspectSwitch(path: string) {
    if (!target?.switch_meta || !path.trim()) return;
    switchInspectError = null;
    try {
      if (isContentUri(path) && isAndroidSafAvailable()) {
        const expected = target.switch_meta.title_ids.map((x) => x.id);
        const res = await safInspectSwitchTree(path, expected);
        if (!res.ok) {
          throw new Error(res.error ?? "SAF inspection failed");
        }
        safSwitchBaseSubpath = res.base_subpath ?? "";
        const matchedIds = new Set((res.matched_title_ids ?? []).map((x) => x.toUpperCase()));
        const matchedObjs = target.switch_meta.title_ids.filter((x) =>
          matchedIds.has(x.id.toUpperCase())
        );
        switchInspection = {
          normalized_root: path,
          layout: res.layout ?? "direct_mod_root",
          matched_title_ids: matchedObjs,
          all_found_title_ids: res.all_found_title_ids ?? [],
        };
        if (matchedObjs.length === 1) {
          selectedTitleId = matchedObjs[0].id;
        } else if (!selectedTitleId) {
          const def =
            target.switch_meta.title_ids.find((x) => x.default) ?? target.switch_meta.title_ids[0];
          if (def) selectedTitleId = def.id;
        }
        return;
      }

      const info = await invoke<SwitchInspection>("inspect_switch_target", {
        selectedPath: path,
        switchMeta: target.switch_meta,
      });
      switchInspection = info;
      if (info.matched_title_ids.length === 1) {
        selectedTitleId = info.matched_title_ids[0].id;
      } else if (!selectedTitleId) {
        const def =
          target.switch_meta.title_ids.find((x) => x.default) ?? target.switch_meta.title_ids[0];
        if (def) selectedTitleId = def.id;
      }
    } catch (err) {
      switchInspection = null;
      switchInspectError = String(err);
    }
  }

  async function refreshOptionalStatuses(dir: string) {
    if (!target || optionalPatches.length === 0 || !dir.trim()) {
      optionalStatuses = {};
      return;
    }
    try {
      let workDir = dir;
      if (isContentUri(dir) && isAndroidSafAvailable()) {
        workDir = await invoke<string>("get_saf_patch_workdir", {
          gameId: game.id,
          targetId: target.id,
        });
        const uniqueFiles = new Set<string>();
        for (const spec of optionalPatches) {
          uniqueFiles.add(spec.target_file);
          if (spec.backup_suffix) {
            uniqueFiles.add(`${spec.target_file}${spec.backup_suffix}`);
          }
        }
        for (const rel of uniqueFiles) {
          await safPullFileToCache(dir, rel, `${workDir}/${rel}`);
        }
      }

      const list = await invoke<OptionalPatchStatus[]>("inspect_optional_patches", {
        targetDir: workDir,
        specs: optionalPatches,
      });
      const map: Record<string, OptionalPatchStatus> = {};
      for (const st of list) {
        map[st.id] = st;
      }
      optionalStatuses = map;
    } catch (err) {
      errorMessage = String(err);
    }
  }

  async function handleOptionalAction(spec: OptionalPatchSpec, mode: "apply" | "restore") {
    if (!target || !targetDir.trim()) return;
    optionalBusyId = spec.id;
    errorMessage = null;
    try {
      const useSaf = isContentUri(targetDir) && isAndroidSafAvailable();
      let workDir = targetDir;

      if (useSaf) {
        workDir = await invoke<string>("get_saf_patch_workdir", {
          gameId: game.id,
          targetId: target.id,
        });
        const pullExe = await safPullFileToCache(
          targetDir,
          spec.target_file,
          `${workDir}/${spec.target_file}`
        );
        if (!pullExe.ok || !pullExe.exists) {
          throw new Error(`${spec.target_file} not found in selected folder.`);
        }
        if (spec.backup_suffix) {
          const bName = `${spec.target_file}${spec.backup_suffix}`;
          await safPullFileToCache(targetDir, bName, `${workDir}/${bName}`);
        }
      }

      const updated =
        mode === "apply"
          ? await invoke<OptionalPatchStatus>("apply_optional_patch_cmd", {
              game,
              target,
              patchId: spec.id,
              targetDir: workDir,
            })
          : await invoke<OptionalPatchStatus>("restore_optional_patch_cmd", {
              targetDir: workDir,
              spec,
            });

      if (useSaf) {
        const pushExe = await safPushFileFromCache(
          targetDir,
          spec.target_file,
          `${workDir}/${spec.target_file}`
        );
        if (!pushExe.ok) {
          throw new Error(pushExe.error ?? "Failed to write patched EXE via SAF");
        }
        if (spec.backup_suffix) {
          const bName = `${spec.target_file}${spec.backup_suffix}`;
          if (updated.backup_present) {
            await safPushFileFromCache(targetDir, bName, `${workDir}/${bName}`);
          } else if (mode === "restore") {
            await safDeleteRelPath(targetDir, bName);
          }
        }
      }

      await refreshOptionalStatuses(targetDir);
      statusMessage = `${resolveLocalized(spec.label, locale)}: OK`;
    } catch (err) {
      errorMessage = String(err);
    } finally {
      optionalBusyId = null;
    }
  }

  async function pickDirectory(forOutput = false) {
    let picked: string | null = null;
    if (isAndroidSafAvailable()) {
      const res = await safPickDirectory();
      if (res.ok && res.uri) {
        picked = res.uri;
      } else if (!res.cancelled && res.error) {
        errorMessage = res.error;
      }
    } else {
      const p = await open({ directory: true, multiple: false });
      if (typeof p === "string") picked = p;
    }
    if (!picked) return;

    if (forOutput) {
      outputDiscDir = picked;
    } else {
      targetDir = picked;
      if (target?.target_kind === "switch_layeredfs") {
        await inspectSwitch(picked);
      }
      if (optionalPatches.length > 0) {
        await refreshOptionalStatuses(picked);
      }
    }
  }

  async function inspectLocalDiscPath(filePath: string) {
    discInspecting = true;
    discHashes = null;
    discVerifyOk = null;
    try {
      const hashes = await invoke<DiscHashes>("inspect_disc_image", { path: filePath });
      discHashes = hashes;
      const dumps = target?.disc_meta?.valid_dumps ?? [];
      discVerifyOk =
        dumps.length === 0 ||
        dumps.some(
          (d) =>
            (!d.sha256 || d.sha256.toLowerCase() === hashes.sha256.toLowerCase()) &&
            (!d.md5 || d.md5.toLowerCase() === hashes.md5.toLowerCase()) &&
            (!d.crc32 || d.crc32.toLowerCase() === hashes.crc32.toLowerCase())
        );
    } catch (err) {
      errorMessage = String(err);
    } finally {
      discInspecting = false;
    }
  }

  async function pickDiscFile() {
    errorMessage = null;
    if (isAndroidSafAvailable()) {
      const res = await safPickFile();
      if (!res.ok || !res.uri) {
        if (!res.cancelled && res.error) errorMessage = res.error;
        return;
      }
      sourceDiscPath = res.uri;
      sourceDiscDisplayName = res.name ?? res.label ?? "";
      discHashes = null;
      discVerifyOk = null;
      if (!isContentUri(res.uri)) {
        await inspectLocalDiscPath(res.uri);
      }
      return;
    }

    const exts = (target?.disc_meta?.accepted_extensions ?? [".iso", ".cso", ".bin", ".cue"]).map((e) =>
      e.replace(/^\./, "")
    );
    const picked = await open({
      multiple: false,
      filters: [{ name: "Disc / ROM", extensions: exts }],
    });
    if (typeof picked !== "string") return;
    sourceDiscPath = picked;
    sourceDiscDisplayName = picked.split(/[\\/]/).pop() ?? picked;
    await inspectLocalDiscPath(picked);
  }

  async function installDiscViaAndroidContentUri() {
    if (!target) return;
    if (!sourceDiscPath.trim()) {
      throw new Error(t(locale, "discPickFilePrompt"));
    }

    const workDir = await invoke<string>("get_saf_patch_workdir", {
      gameId: game.id,
      targetId: `${target.id}_disc`,
    });
    const defaultFallbackOut = "/storage/emulated/0/Download/Unburger-Patched";
    const outDir =
      outputDiscDir.trim() && isContentUri(outputDiscDir)
        ? `${workDir}/out`
        : outputDiscDir.trim() || defaultFallbackOut;
    const fileName = sourceDiscDisplayName.trim() || "rom.bin";

    try {
      statusMessage = "Reading ROM / disc image...";
      logs = [...logs, `Pulling ${fileName} to local cache...`];
      const primaryLocal = `${workDir}/${fileName}`;
      const pullPrimary = await safPullDocumentToCache(sourceDiscPath, primaryLocal);
      if (!pullPrimary.ok || !pullPrimary.exists) {
        throw new Error(pullPrimary.error ?? `Cannot read ${fileName}`);
      }

      statusMessage = t(locale, "installing");
      const res = await invoke<InstallResult>("install_or_update_mod", {
        input: {
          game,
          target,
          target_dir: outDir,
          source_disc_path: primaryLocal,
          output_disc_dir: outDir,
          explicit_title_id: null,
        },
      });
      logs = [...logs, ...res.logs];

      if (outputDiscDir.trim() && isContentUri(outputDiscDir)) {
        const outFiles = await invoke<string[]>("list_local_files", { dirPath: outDir });
        for (const fname of outFiles) {
          logs = [...logs, `Saving ${fname} to output folder...`];
          const push = await safPushFileFromCache(outputDiscDir, fname, `${outDir}/${fname}`);
          if (!push.ok) {
            throw new Error(push.error ?? `Failed writing ${fname}`);
          }
        }
        logs = [...logs, `Saved ${outFiles.length} patched file(s) to selected folder.`];
      } else {
        logs = [...logs, `Saved patched file(s) to ${outDir}`];
      }
    } finally {
      await invoke("cleanup_local_dir", { dirPath: workDir }).catch(() => {});
    }
  }

  async function installViaAndroidSaf() {
    if (!target) return;
    if (!targetDir.trim() || !isContentUri(targetDir)) {
      throw new Error("Wybierz najpierw katalog docelowy przyciskiem „Wybierz folder”.");
    }

    logs = [...logs, "Downloading & verifying SHA-256..."];
    const prep = await invoke<{
      payload: {
        payload_dir: string;
        require_files: string[];
        dest_subdir?: string | null;
        mod_folder_name?: string | null;
        previous_rel_paths: string[];
        new_rel_paths: string[];
      };
      asset_name: string;
      asset_sha256: string;
    }>("prepare_android_saf_install", {
      game,
      target,
      treeUri: targetDir,
    });

    if (prep.payload.require_files.length > 0) {
      statusMessage = "Checking game files...";
      const check = await safCheckExpectedFiles(targetDir, prep.payload.require_files);
      if (!check.ok) {
        throw new Error(check.error ?? "Failed checking required game files");
      }
      if (!check.all_present) {
        throw new Error(
          `Brak wymaganych plików gry w wybranym folderze: ${(check.missing ?? []).join(", ")}`
        );
      }
      logs = [...logs, "Required game files verified."];
    }

    let baseSubPath = "";
    let chosenTid: string | null = null;
    let installKind = "pc_dir_saf";

    if (target.target_kind === "switch_layeredfs") {
      if (!switchInspection) {
        await inspectSwitch(targetDir);
      }
      const defTid =
        target.switch_meta?.title_ids.find((x) => x.default)?.id ??
        target.switch_meta?.title_ids[0]?.id ??
        "";
      chosenTid = (selectedTitleId || defTid).toUpperCase();
      const modFolder = prep.payload.mod_folder_name ?? target.switch_meta?.mod_folder_name ?? game.id;
      const prefix = safSwitchBaseSubpath ? `${safSwitchBaseSubpath}/` : "";
      baseSubPath =
        switchInspection?.layout === "atmosphere_sd"
          ? `${prefix}${chosenTid}`
          : `${prefix}${chosenTid}/${modFolder}`;
      installKind = "switch_saf";
    } else if (prep.payload.dest_subdir) {
      baseSubPath = prep.payload.dest_subdir.replace(/^\/+|\/+$/g, "");
    }

    statusMessage = `${t(locale, "copyingFilesLabel")}...`;
    progressPct = 0;
    progressIndeterminate = false;
    logs = [...logs, `Copying files to ${baseSubPath || "selected folder"}...`];

    const syncRes = await safSyncStagingToTree(
      targetDir,
      prep.payload.payload_dir,
      baseSubPath,
      prep.payload.previous_rel_paths,
      (p) => {
        if (p.total > 0) {
          progressIndeterminate = false;
          progressPct = Math.min(100, Math.round((p.current / p.total) * 100));
          const shortName = p.detail.split("/").pop() || p.detail;
          statusMessage = `${t(locale, "copyingFilesLabel")} (${p.current}/${p.total}): ${shortName}`;
        }
      }
    );
    if (!syncRes.ok) {
      throw new Error(syncRes.error ?? "SAF copy failed");
    }

    const written = syncRes.rel_paths ?? [];
    logs = [...logs, `Written ${written.length} files via Android SAF.`];

    await invoke("record_android_saf_install", {
      input: {
        game_id: game.id,
        target_id: target.id,
        tree_uri: targetDir,
        install_kind: installKind,
        tag: game.latest_release.tag,
        version: game.latest_release.version,
        asset_name: prep.asset_name,
        asset_sha256: prep.asset_sha256,
        title_id: chosenTid,
        mod_folder_name: prep.payload.mod_folder_name ?? null,
        installed_rel_paths: written,
      },
    });
  }

  async function startInstall() {
    if (!target) return;
    busy = true;
    errorMessage = null;
    statusMessage = t(locale, "downloading");
    progressPct = 0;
    progressIndeterminate = false;
    logs = [];
    void scrollToProgress();

    unlistenProgress?.();
    unlistenStage?.();
    unlistenLog?.();
    unlistenProgress = await listen<{
      game_id: string;
      target_id: string;
      downloaded_bytes: number;
      total_bytes?: number;
    }>("mod://download-progress", (ev) => {
      if (ev.payload.game_id !== game.id || ev.payload.target_id !== target.id) return;
      if (ev.payload.total_bytes && ev.payload.total_bytes > 0) {
        progressIndeterminate = false;
        progressPct = Math.min(100, Math.round((ev.payload.downloaded_bytes / ev.payload.total_bytes) * 100));
      }
    });
    unlistenStage = await listen<{
      game_id: string;
      target_id: string;
      stage: string;
      current: number;
      total: number;
      detail: string;
    }>("mod://stage-progress", (ev) => {
      if (ev.payload.game_id !== game.id || ev.payload.target_id !== target.id) return;
      const shortName = ev.payload.detail.split("/").pop() || ev.payload.detail;
      if (ev.payload.total > 0) {
        progressIndeterminate = false;
        progressPct = Math.min(100, Math.round((ev.payload.current / ev.payload.total) * 100));
        statusMessage = `${t(locale, "extractingLabel")} (${ev.payload.current}/${ev.payload.total}): ${shortName}`;
      } else {
        progressIndeterminate = true;
        statusMessage = `${t(locale, "extractingLabel")} (${ev.payload.current}): ${shortName}`;
      }
    });
    unlistenLog = await listen<{ game_id: string; target_id: string; line: string }>(
      "mod://install-log",
      (ev) => {
        if (ev.payload.game_id !== game.id || ev.payload.target_id !== target.id) return;
        const m = ev.payload.line.match(/^\[progress:extract:(\d+)\/(\d+)\]\s*(.*)$/);
        if (m) {
          const cur = Number(m[1]);
          const total = Number(m[2]);
          const shortName = (m[3] || "").split("/").pop() || m[3] || "";
          if (total > 0) {
            progressIndeterminate = false;
            progressPct = Math.min(100, Math.round((cur / total) * 100));
            statusMessage = `${t(locale, "extractingLabel")} (${cur}/${total}): ${shortName}`;
          } else {
            progressIndeterminate = true;
            statusMessage = `${t(locale, "extractingLabel")} (${cur}): ${shortName}`;
          }
          return;
        }
        statusMessage = t(locale, "installing");
        progressIndeterminate = true;
        logs = [...logs, ev.payload.line];
      }
    );

    safSetKeepScreenOn(true);
    try {
      if (isPatchTarget && !sourceDiscPath.trim()) {
        throw new Error(t(locale, "discPickFilePrompt"));
      }
      if (isAndroidSafAvailable() && isPatchTarget && isContentUri(sourceDiscPath)) {
        await installDiscViaAndroidContentUri();
      } else if (isAndroidSafAvailable() && !isPatchTarget && isContentUri(targetDir)) {
        await installViaAndroidSaf();
      } else {
        const res = await invoke<InstallResult>("install_or_update_mod", {
          input: {
            game,
            target,
            target_dir: targetDir || outputDiscDir || ".",
            source_disc_path: sourceDiscPath || null,
            output_disc_dir: outputDiscDir && !isContentUri(outputDiscDir) ? outputDiscDir : null,
            explicit_title_id: selectedTitleId || null,
            bundled_bin_dir: isAndroidSafAvailable() ? safGetNativeLibDir() || null : null,
            extra_cli_args: collectExtraCliArgs(),
          },
        });
        logs = res.logs;
      }
      progressPct = 100;
      progressIndeterminate = false;
      statusMessage = t(locale, "installDone");
      await onStateChanged();
      if (optionalPatches.length > 0 && targetDir) {
        await refreshOptionalStatuses(targetDir);
      }
    } catch (err) {
      errorMessage = String(err);
      statusMessage = null;
    } finally {
      safSetKeepScreenOn(false);
      busy = false;
      progressIndeterminate = false;
      unlistenProgress?.();
      unlistenStage?.();
      unlistenLog?.();
      unlistenProgress = null;
      unlistenStage = null;
      unlistenLog = null;
    }
  }

  async function handleUninstall() {
    if (!existingInstall) return;
    busy = true;
    errorMessage = null;
    try {
      if (
        isAndroidSafAvailable() &&
        isContentUri(existingInstall.install_path) &&
        existingInstall.install_kind === "switch_saf" &&
        existingInstall.title_id &&
        existingInstall.mod_folder_name
      ) {
        const prefix = safSwitchBaseSubpath ? `${safSwitchBaseSubpath}/` : "";
        await safDeleteRelPath(
          existingInstall.install_path,
          `${prefix}${existingInstall.title_id}/${existingInstall.mod_folder_name}`
        );
      }
      await invoke("uninstall_mod", { installationId: existingInstall.id });
      await onStateChanged();
    } catch (err) {
      errorMessage = String(err);
    } finally {
      busy = false;
    }
  }

  async function handleIgnoreUpdate() {
    if (!existingInstall) return;
    try {
      await invoke("ignore_update", {
        installationId: existingInstall.id,
        tag: game.latest_release.tag,
      });
      await onStateChanged();
    } catch (err) {
      errorMessage = String(err);
    }
  }

  async function handleTrackExternal() {
    if (!target) return;
    errorMessage = null;
    try {
      await invoke("track_external_version", {
        input: {
          game_id: game.id,
          target_id: target.id,
          tag: game.latest_release.tag,
          version: game.latest_release.version,
          sha256: activeAsset?.sha256 ?? null,
        },
      });
      await onStateChanged();
    } catch (err) {
      errorMessage = String(err);
    }
  }

  async function handleDownloadVerifiedOnly() {
    if (!target) return;
    const picked = await open({ directory: true, multiple: false });
    if (typeof picked !== "string") return;

    busy = true;
    errorMessage = null;
    statusMessage = t(locale, "downloading");
    progressPct = 0;
    progressIndeterminate = false;
    void scrollToProgress();

    unlistenProgress?.();
    unlistenProgress = await listen<{
      game_id: string;
      target_id: string;
      downloaded_bytes: number;
      total_bytes?: number;
    }>("mod://download-progress", (ev) => {
      if (ev.payload.game_id !== game.id || ev.payload.target_id !== target.id) return;
      if (ev.payload.total_bytes && ev.payload.total_bytes > 0) {
        progressPct = Math.min(100, Math.round((ev.payload.downloaded_bytes / ev.payload.total_bytes) * 100));
      }
    });

    try {
      const savedPath = await invoke<string>("download_verified_only", {
        game,
        target,
        destDir: picked,
      });
      progressPct = 100;
      statusMessage = `${t(locale, "downloadSavedTo")}: ${savedPath}`;
    } catch (err) {
      errorMessage = String(err);
      statusMessage = null;
    } finally {
      busy = false;
      unlistenProgress?.();
      unlistenProgress = null;
    }
  }

  async function handleDetectSteam() {
    if (!target?.pc_meta) return;
    errorMessage = null;
    try {
      const found = await invoke<string | null>("detect_pc_game", {
        steamAppIds: target.pc_meta.steam_app_ids,
        markerFiles: target.pc_meta.marker_files,
      });
      if (found) {
        targetDir = found;
        if (optionalPatches.length > 0) {
          await refreshOptionalStatuses(found);
        }
      } else {
        errorMessage = t(locale, "steamNotFound");
      }
    } catch (err) {
      errorMessage = String(err);
    }
  }

  function optionalStateLabel(st?: OptionalPatchStatus): string {
    if (!st) return "-";
    switch (st.state) {
      case "clean":
        return st.edition ? `${t(locale, "optStateClean")} (${st.edition})` : t(locale, "optStateClean");
      case "applied":
        return st.edition ? `${t(locale, "optStateApplied")} (${st.edition})` : t(locale, "optStateApplied");
      case "legacy":
        return t(locale, "optStateLegacy");
      case "missing_target":
        return t(locale, "optStateMissing");
      default:
        return t(locale, "optStateUnknown");
    }
  }
</script>

<section class="neo-box neo-cartridge-enter p-4 sm:p-5 flex flex-col gap-4 overflow-hidden">
  <div class="flex flex-col gap-3">
    <div class="neo-stagger-1 flex flex-col gap-1.5 min-w-0">
      <div class="flex items-center gap-2 flex-wrap">
        <h2 class="text-lg font-black uppercase tracking-tight break-words">{game.title}</h2>
        <span class="px-2 py-0.5 text-xs font-mono font-bold bg-[var(--accent-yellow)] text-[#111] border-2 border-[#111] shrink-0">
          {game.latest_release.tag}
        </span>
      </div>
      {#if resolveLocalized(game.description, locale)}
        <p class="text-xs text-[var(--muted)] break-words">{resolveLocalized(game.description, locale)}</p>
      {/if}
      {#if changelogHtml}
        <div class="mt-1 border-2 border-[var(--frame)] bg-[var(--surface-alt)] p-3 flex flex-col gap-2 min-w-0">
          <div class="text-[11px] font-black uppercase text-[var(--ink)]">{t(locale, "changelog")}</div>
          <div
            class="relative {isLongChangelog ? 'neo-notes-collapse' : ''}"
            style={isLongChangelog
              ? `max-height: ${showFullNotes ? `${notesExpandedPx}px` : "7rem"}`
              : undefined}
          >
            <div bind:this={notesInnerEl} class="neo-md">{@html changelogHtml}</div>
            {#if isLongChangelog}
              <div
                class="neo-notes-fade pointer-events-none absolute inset-x-0 bottom-0 h-10"
                style="background: linear-gradient(to bottom, transparent, var(--surface-alt)); opacity: {showFullNotes ? 0 : 1};"
              ></div>
            {/if}
          </div>
          {#if isLongChangelog}
            <div>
              <button
                type="button"
                onclick={toggleFullNotes}
                class="neo-btn px-2.5 py-1 text-[11px] bg-[var(--surface)] text-[var(--ink)] inline-flex items-center gap-1.5"
              >
                <span>{showFullNotes ? t(locale, "showLess") : t(locale, "showMore")}</span>
                <span
                  class="neo-chevron text-[10px] leading-none"
                  style="transform: rotate({showFullNotes ? '180deg' : '0deg'})"
                  aria-hidden="true"
                >▾</span>
              </button>
            </div>
          {/if}
        </div>
      {/if}
    </div>

    <div class="neo-stagger-2 grid grid-cols-1 sm:flex sm:items-center gap-2 sm:flex-wrap">
      {#if !isAndroidDownloadOnly && !isPatchTarget}
        <button
          type="button"
          onclick={startInstall}
          disabled={busy || !activeAsset}
          class="neo-btn neo-btn-dark-border w-full sm:w-auto px-4 py-2.5 sm:py-2 text-xs bg-[var(--accent-mint)] text-[#111318] disabled:opacity-50"
        >
          {updateItem?.kind === "update_available" ? t(locale, "updateNow") : t(locale, "install")}
        </button>
      {/if}
      <button
        type="button"
        onclick={handleDownloadVerifiedOnly}
        disabled={busy || !activeAsset}
        class="neo-btn w-full sm:w-auto px-3 py-2.5 sm:py-2 text-xs bg-[var(--surface-alt)] text-[var(--ink)] disabled:opacity-50"
      >
        {t(locale, "downloadVerifiedOnly")}
      </button>
      {#if !existingInstall}
        <button
          type="button"
          onclick={handleTrackExternal}
          disabled={busy}
          class="neo-btn w-full sm:w-auto px-3 py-2.5 sm:py-2 text-xs bg-[var(--surface-alt)] text-[var(--ink)]"
        >
          {t(locale, "trackExternal")}
        </button>
      {/if}
      {#if updateItem?.kind === "update_available" && existingInstall}
        <button
          type="button"
          onclick={handleIgnoreUpdate}
          disabled={busy}
          class="neo-btn w-full sm:w-auto px-3 py-2.5 sm:py-2 text-xs bg-[var(--surface-alt)] text-[var(--ink)]"
        >
          {t(locale, "ignoreVersion")}
        </button>
      {/if}
      {#if existingInstall}
        <button
          type="button"
          onclick={handleUninstall}
          disabled={busy}
          class="neo-btn neo-btn-dark-border w-full sm:w-auto px-3 py-2.5 sm:py-2 text-xs bg-[var(--accent-coral)] text-[#111318]"
        >
          {t(locale, "uninstall")}
        </button>
      {/if}
    </div>
  </div>

  {#if game.targets.length > 1}
    <div class="flex flex-col gap-1.5">
      <span class="text-[11px] font-black uppercase text-[var(--muted)]">{t(locale, "targetLabel")}</span>
      <div class="flex gap-2 flex-wrap">
        {#each game.targets as item}
          <button
            type="button"
            onclick={() => {
              selectedTargetId = item.id;
              switchInspection = null;
              discHashes = null;
              optionalStatuses = {};
            }}
            class="neo-btn px-3 py-1.5 text-xs {item.id === target?.id
              ? 'neo-btn-dark-border bg-[var(--accent-yellow)] text-[#111318]'
              : 'bg-[var(--surface-alt)] text-[var(--ink)]'}"
          >
            {resolveLocalized(item.label, locale)}
          </button>
        {/each}
      </div>
    </div>
  {/if}

  {#if activeAsset}
    <div class="neo-stagger-3 border-2 border-[var(--frame)] bg-[var(--surface-alt)] px-3 py-2 text-xs font-mono flex flex-col sm:flex-row sm:flex-wrap sm:justify-between gap-1.5 min-w-0">
      <span class="break-all min-w-0">{activeAsset.name}</span>
      <span class="text-[var(--muted)] shrink-0 break-all">{t(locale, "sha256Label")}: {activeAsset.sha256.slice(0, 16)}…</span>
    </div>
  {/if}

  {#if isAndroidDownloadOnly}
    <div class="border-2 border-[#111318] bg-[var(--accent-yellow)] text-[#111318] p-3 text-xs font-bold">
      <div class="font-black uppercase mb-1">{t(locale, "droidDeckTitle")}</div>
      <p>{t(locale, "droidDeckBody")}</p>
    </div>
  {/if}

  {#if target?.target_kind === "switch_layeredfs"}
    <div class="flex flex-col gap-2.5 border-2 border-[var(--frame)] p-3 bg-[var(--surface-alt)]">
      {#if host.is_android}
        <div class="text-xs bg-[var(--bg)] border-2 border-[var(--accent-sky)] px-2.5 py-2 text-[var(--ink)]">
          {t(locale, "androidSwitchHint")}
        </div>
      {/if}
      {#if target.switch_meta && target.switch_meta.supported_game_versions.length > 0}
        <div class="text-xs font-mono bg-[var(--bg)] border-2 border-[var(--accent-yellow)] px-2.5 py-1.5 text-[var(--accent-yellow)]">
          {t(locale, "switchVersionsLabel")}: {target.switch_meta.supported_game_versions.join(", ")}
        </div>
      {/if}
      <label for="switch-emu-dir" class="text-xs font-black uppercase">{t(locale, "switchEmuLabel")}</label>
      <div class="flex gap-2">
        <input
          id="switch-emu-dir"
          type="text"
          bind:value={targetDir}
          onchange={() => inspectSwitch(targetDir)}
          class="flex-1 min-w-0 bg-[var(--bg)] border-2 border-[var(--frame)] px-2.5 py-1.5 text-xs font-mono text-[var(--ink)]"
        />
        <button
          type="button"
          onclick={() => pickDirectory(false)}
          class="neo-btn neo-btn-dark-border px-3 py-1.5 text-xs bg-[var(--accent-sky)] text-[#111318]"
        >
          {t(locale, "browseDir")}
        </button>
      </div>

      {#if savedSwitchQuickDirs.length > 0}
        <div class="flex items-center gap-2 flex-wrap">
          <span class="text-[11px] font-bold uppercase text-[var(--muted)]">{t(locale, "savedEmulators")}:</span>
          {#each savedSwitchQuickDirs as savedPath}
            <button
              type="button"
              onclick={() => {
                targetDir = savedPath;
                inspectSwitch(savedPath);
              }}
              title={savedPath}
              class="neo-btn px-2 py-1 text-[11px] max-w-[240px] truncate {targetDir === savedPath
                ? 'neo-btn-dark-border bg-[var(--accent-mint)] text-[#111318]'
                : 'bg-[var(--surface)] text-[var(--ink)]'}"
            >
              {shortFolderLabel(savedPath)}
            </button>
          {/each}
        </div>
      {/if}

      {#if detectedSwitchEmus.length > 0}
        <div class="flex items-center gap-2 flex-wrap">
          <span class="text-[11px] font-bold uppercase text-[var(--muted)]">{t(locale, "detectedEmulators")}:</span>
          {#each detectedSwitchEmus as loc}
            <button
              type="button"
              onclick={() => {
                targetDir = loc.path;
                inspectSwitch(loc.path);
              }}
              class="neo-btn px-2 py-1 text-[11px] bg-[var(--surface)] text-[var(--ink)]"
            >
              {loc.label}
            </button>
          {/each}
        </div>
      {/if}

      {#if switchInspection}
        <div class="text-xs font-mono flex flex-col gap-1 bg-[var(--bg)] border-2 border-[var(--frame)] p-2.5">
          <div>{t(locale, "switchLayoutDetected")}: <strong>{switchInspection.layout}</strong></div>
          {#if target.switch_meta}
            <div>{t(locale, "switchModFolder")}: <strong>{target.switch_meta.mod_folder_name}</strong></div>
          {/if}
          {#if switchInspection.matched_title_ids.length > 0}
            <div class="text-[var(--accent-mint)]">
              {t(locale, "switchTitleAuto")}: {switchInspection.matched_title_ids.map((x) => `${x.id} (${x.region})`).join(", ")}
            </div>
          {/if}
        </div>
      {:else if switchInspectError}
        <div class="text-xs text-[var(--accent-coral)] font-mono">{switchInspectError}</div>
      {/if}

      {#if target.switch_meta && target.switch_meta.title_ids.length > 1}
        <div class="flex items-center gap-2 flex-wrap">
          <label for="switch-title-select" class="text-xs font-bold uppercase">{t(locale, "switchTitleSelect")}:</label>
          <select
            id="switch-title-select"
            bind:value={selectedTitleId}
            class="bg-[var(--bg)] border-2 border-[var(--frame)] px-2 py-1 text-xs font-mono text-[var(--ink)]"
          >
            {#each target.switch_meta.title_ids as tid}
              <option value={tid.id}>{tid.id} ({tid.region})</option>
            {/each}
          </select>
        </div>
      {/if}
    </div>
  {:else if target?.target_kind === "disc_image" || target?.target_kind === "rom_file"}
    <div class="flex flex-col gap-2.5 border-2 border-[var(--frame)] p-3 bg-[var(--surface-alt)]">
      <label for="disc-source-path" class="text-xs font-black uppercase">{t(locale, "discSourceLabel")}</label>
      <div class="flex gap-2">
        <input
          id="disc-source-path"
          type="text"
          bind:value={sourceDiscPath}
          placeholder={sourceDiscDisplayName || "..."}
          class="flex-1 min-w-0 bg-[var(--bg)] border-2 border-[var(--frame)] px-2.5 py-1.5 text-xs font-mono text-[var(--ink)]"
        />
        <button
          type="button"
          onclick={pickDiscFile}
          class="neo-btn neo-btn-dark-border shrink-0 px-3 py-1.5 text-xs bg-[var(--accent-sky)] text-[#111318]"
        >
          {t(locale, "browseFile")}
        </button>
      </div>

      <label for="disc-output-dir" class="text-xs font-black uppercase">{t(locale, "discOutputLabel")}</label>
      <div class="flex gap-2">
        <input
          id="disc-output-dir"
          type="text"
          bind:value={outputDiscDir}
          class="flex-1 min-w-0 bg-[var(--bg)] border-2 border-[var(--frame)] px-2.5 py-1.5 text-xs font-mono text-[var(--ink)]"
        />
        <button
          type="button"
          onclick={() => pickDirectory(true)}
          class="neo-btn shrink-0 px-3 py-1.5 text-xs bg-[var(--surface)] text-[var(--ink)]"
        >
          {t(locale, "browseDir")}
        </button>
      </div>

      <p class="text-[11px] text-[var(--muted)]">{t(locale, "discSafeNote")}</p>

      {#if !isAndroidDownloadOnly}
        <button
          type="button"
          onclick={startInstall}
          disabled={busy || !activeAsset || !sourceDiscPath.trim()}
          class="neo-btn neo-btn-dark-border w-full sm:w-auto sm:self-start px-5 py-2.5 text-xs bg-[var(--accent-mint)] text-[#111318] disabled:opacity-50"
        >
          {updateItem?.kind === "update_available" ? t(locale, "patchUpdateBtn") : t(locale, "patchBtn")}
        </button>
      {/if}

      {#if discInspecting}
        <div class="text-xs font-mono text-[var(--accent-yellow)]">SHA-256...</div>
      {:else if discHashes}
        <div class="text-xs font-mono bg-[var(--bg)] border-2 border-[var(--frame)] p-2.5 flex flex-col gap-1">
          <div class={discVerifyOk ? "text-[var(--accent-mint)] font-bold" : "text-[var(--accent-coral)] font-bold"}>
            {discVerifyOk ? t(locale, "discHashOk") : t(locale, "discHashMismatch")}
          </div>
          {#if discHashes.detected_disc_id}
            <div>Disc ID: {discHashes.detected_disc_id}</div>
          {/if}
          <div class="break-all">SHA-256: {discHashes.sha256}</div>
        </div>
      {/if}
    </div>
  {:else if target?.target_kind === "pc_dir"}
    <div class="flex flex-col gap-2.5 border-2 border-[var(--frame)] p-3 bg-[var(--surface-alt)]">
      {#if showAndroidPcGuide && !isAndroidDownloadOnly}
        <div class="text-xs bg-[var(--bg)] border-2 border-[var(--accent-lilac)] px-2.5 py-2 text-[var(--ink)] flex flex-col gap-2 items-start">
          <span>{t(locale, "androidPcSafHint")}</span>
          <button
            type="button"
            onclick={() => (showDroidDeckGuide = true)}
            class="neo-btn neo-btn-dark-border px-2.5 py-1 text-[11px] bg-[var(--accent-yellow)] text-[#111318]"
          >
            {t(locale, "droidDeckGuideBtn")}
          </button>
        </div>
      {/if}
      <label for="pc-game-dir" class="text-xs font-black uppercase">{t(locale, "pcDirLabel")}</label>
      <div class="flex gap-2 flex-wrap">
        <input
          id="pc-game-dir"
          type="text"
          bind:value={targetDir}
          onchange={() => optionalPatches.length > 0 && refreshOptionalStatuses(targetDir)}
          class="flex-1 min-w-48 bg-[var(--bg)] border-2 border-[var(--frame)] px-2.5 py-1.5 text-xs font-mono text-[var(--ink)]"
        />
        {#if !host.is_android && target.pc_meta && target.pc_meta.steam_app_ids.length > 0}
          <button
            type="button"
            onclick={handleDetectSteam}
            class="neo-btn px-3 py-1.5 text-xs bg-[var(--surface)] text-[var(--ink)]"
          >
            {t(locale, "detectSteam")}
          </button>
        {/if}
        <button
          type="button"
          onclick={() => pickDirectory(false)}
          class="neo-btn neo-btn-dark-border px-3 py-1.5 text-xs bg-[var(--accent-lilac)] text-[#111318]"
        >
          {t(locale, "browseDir")}
        </button>
      </div>
    </div>
  {/if}

  {#if cliOptions.length > 0 && !isAndroidDownloadOnly}
    <div class="border-2 border-[var(--frame)] bg-[var(--surface-alt)] p-3 flex flex-col gap-2">
      <span class="text-xs font-black uppercase text-[var(--accent-yellow)]">
        {t(locale, "patcherOptionsTitle")}
      </span>
      {#each cliOptions as opt}
        <label class="flex items-start gap-2.5 text-xs cursor-pointer">
          <input
            type="checkbox"
            checked={cliOptionStates[opt.id] ?? opt.default_enabled}
            onchange={(ev) => {
              cliOptionStates = {
                ...cliOptionStates,
                [opt.id]: (ev.currentTarget as HTMLInputElement).checked,
              };
            }}
            class="mt-0.5 w-4 h-4 accent-[var(--accent-yellow)]"
          />
          <span class="flex flex-col gap-0.5">
            <strong class="font-bold text-[var(--ink)]">{resolveLocalized(opt.label, locale)}</strong>
            {#if opt.description && resolveLocalized(opt.description, locale)}
              <span class="text-[11px] text-[var(--muted)]">{resolveLocalized(opt.description, locale)}</span>
            {/if}
          </span>
        </label>
      {/each}
    </div>
  {/if}

  {#if optionalPatches.length > 0}
    <div class="border-2 border-[var(--frame)] bg-[var(--surface-alt)] p-3 flex flex-col gap-2.5">
      <div class="flex items-center justify-between gap-2 flex-wrap">
        <span class="text-xs font-black uppercase text-[var(--accent-yellow)]">
          {t(locale, "optionalPatchesTitle")}
        </span>
        {#if targetDir.trim()}
          <button
            type="button"
            onclick={() => refreshOptionalStatuses(targetDir)}
            disabled={busy || optionalBusyId !== null}
            class="neo-btn px-2.5 py-1 text-[11px] bg-[var(--surface)] text-[var(--ink)]"
          >
            {t(locale, "optRefresh")}
          </button>
        {/if}
      </div>

      {#each optionalPatches as spec}
        <div class="border-2 border-[var(--frame)] bg-[var(--bg)] p-2.5 flex flex-col gap-1.5">
          <div class="flex items-center justify-between gap-2 flex-wrap">
            <div class="flex flex-col gap-0.5">
              <span class="text-xs font-black">{resolveLocalized(spec.label, locale)}</span>
              {#if spec.description && resolveLocalized(spec.description, locale)}
                <span class="text-[11px] text-[var(--muted)]">
                  {resolveLocalized(spec.description, locale)}
                </span>
              {/if}
            </div>
            <div class="flex items-center gap-2 flex-wrap">
              <span
                class="px-2 py-0.5 text-[11px] font-mono font-bold border-2 border-[var(--frame)] {optionalStatuses[spec.id]?.state === 'applied'
                  ? 'bg-[var(--accent-mint)] text-[#111318]'
                  : optionalStatuses[spec.id]?.state === 'unknown'
                    ? 'bg-[var(--accent-coral)] text-[#111318]'
                    : 'bg-[var(--surface)] text-[var(--ink)]'}"
              >
                {optionalStateLabel(optionalStatuses[spec.id])}
              </span>
              {#if optionalStatuses[spec.id] && (optionalStatuses[spec.id].state === "clean" || optionalStatuses[spec.id].state === "legacy")}
                <button
                  type="button"
                  onclick={() => handleOptionalAction(spec, "apply")}
                  disabled={busy || optionalBusyId !== null}
                  class="neo-btn neo-btn-dark-border px-2.5 py-1 text-[11px] bg-[var(--accent-yellow)] text-[#111318] disabled:opacity-50"
                >
                  {t(locale, "optApply")}
                </button>
              {/if}
              {#if optionalStatuses[spec.id] && (optionalStatuses[spec.id].state === "applied" || optionalStatuses[spec.id].backup_present)}
                <button
                  type="button"
                  onclick={() => handleOptionalAction(spec, "restore")}
                  disabled={busy || optionalBusyId !== null}
                  class="neo-btn px-2.5 py-1 text-[11px] bg-[var(--surface-alt)] text-[var(--ink)] disabled:opacity-50"
                >
                  {t(locale, "optRestore")}
                </button>
              {/if}
            </div>
          </div>
        </div>
      {/each}
    </div>
  {/if}

  {#if statusMessage || errorMessage}
    <div
      bind:this={progressEl}
      transition:fly={{ y: 8, duration: 190, easing: cubicOut }}
      class="border-2 p-3 text-xs font-bold {errorMessage
        ? 'border-[#111318] bg-[var(--accent-coral)] text-[#111318]'
        : 'border-[var(--frame)] bg-[var(--surface-alt)] text-[var(--ink)]'}"
    >
      <div class="flex items-center justify-between gap-2">
        <div class="flex items-center gap-2 min-w-0">
          {#if busy && !errorMessage}
            <span class="neo-spinner shrink-0 text-[var(--accent-yellow)]" aria-hidden="true"></span>
          {/if}
          <span class="break-all">{errorMessage ?? statusMessage}</span>
        </div>
        {#if progressPct !== null && !errorMessage}
          <span class="shrink-0 font-mono font-black text-[11px] px-1.5 py-0.5 border border-[var(--frame)] bg-[var(--bg)] text-[var(--ink)]">
            {progressIndeterminate ? "..." : `${progressPct}%`}
          </span>
        {/if}
      </div>
      {#if (progressPct !== null || busy) && !errorMessage}
        <div class="mt-2 neo-progress-track">
          {#if progressIndeterminate || (busy && progressPct === null)}
            <div class="neo-progress-sweep">
              <div class="neo-progress-stripes"></div>
            </div>
          {:else if progressPct !== null}
            <div
              class="neo-progress-fill {progressPct >= 100 && !busy ? 'bg-[var(--accent-mint)]' : 'bg-[var(--accent-yellow)]'}"
              style="transform: scaleX({Math.max(0, Math.min(1, progressPct / 100))})"
            >
              {#if busy || progressPct < 100}
                <div class="neo-progress-stripes"></div>
              {/if}
            </div>
          {/if}
        </div>
      {/if}
    </div>
  {/if}

  {#if logs.length > 0}
    <div class="border-2 border-[var(--frame)] bg-[#0b0c10] p-3 font-mono text-[11px] text-[#c7d0e2] max-h-44 overflow-auto">
      <div class="uppercase font-bold text-[var(--muted)] mb-1">{t(locale, "logsTitle")}</div>
      {#each logs as line}
        <div>{line}</div>
      {/each}
    </div>
  {/if}
</section>

{#if showDroidDeckGuide}
  <div
    role="presentation"
    transition:fade={{ duration: 150 }}
    onclick={(ev) => {
      if (ev.target === ev.currentTarget) showDroidDeckGuide = false;
    }}
    class="fixed inset-0 z-50 bg-black/75 flex items-center justify-center p-2 sm:p-4"
  >
    <div
      role="dialog"
      aria-modal="true"
      transition:fly={{ y: 18, duration: 190, easing: cubicOut }}
      class="neo-box w-full max-w-lg max-h-[85vh] flex flex-col overflow-hidden"
    >
      <div class="border-b-2 border-[var(--frame)] px-4 py-3 bg-[var(--surface)] font-black uppercase text-sm">
        {t(locale, "droidDeckGuideTitle")}
      </div>
      <div class="p-4 flex flex-col gap-2.5 overflow-y-auto text-xs text-[var(--ink)]">
        <p class="font-bold text-[var(--muted)]">{t(locale, "droidDeckGuideIntro")}</p>
        <div class="bg-[var(--bg)] border-2 border-[var(--frame)] p-3 flex flex-col gap-2 font-bold leading-relaxed">
          <div>{t(locale, "droidDeckGuideStep1")}</div>
          <div>{t(locale, "droidDeckGuideStep2")}</div>
          <div>{t(locale, "droidDeckGuideStep3")}</div>
          <div>{t(locale, "droidDeckGuideStep4")}</div>
          <div>{t(locale, "droidDeckGuideStep5")}</div>
        </div>
      </div>
      <div class="border-t-2 border-[var(--frame)] px-4 py-3 bg-[var(--surface)] flex justify-end">
        <button
          type="button"
          onclick={() => (showDroidDeckGuide = false)}
          class="neo-btn neo-btn-dark-border px-4 py-1.5 text-xs bg-[var(--accent-yellow)] text-[#111318]"
        >
          {t(locale, "close")}
        </button>
      </div>
    </div>
  </div>
{/if}
