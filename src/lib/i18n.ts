import type { LocalizedText } from "./types";

export type Locale = "pl" | "en";

const MESSAGES = {
  pl: {
    appTitle: "Unburger Mod Updater",
    all: "Wszystkie",
    updates: "Aktualizacje",
    installed: "Zainstalowane",
    settings: "Ustawienia",
    refresh: "Odśwież",
    searchPlaceholder: "Szukaj gry...",
    catalogNotConfigured: "Nie skonfigurowano jeszcze adresu katalogu (index.json).",
    configureNow: "Ustaw adres katalogu",
    syncOffline: "TRYB OFFLINE (CACHE)",
    syncCached: "ETAG OK",
    syncFresh: "ZSYNCHRONIZOWANO",
    noGamesMatch: "Brak modów pasujących do wybranego filtra.",
    showUpdates: "Pokaż aktualizacje",
    showAll: "Pokaż wszystkie",
    upToDate: "Aktualna",
    tracked: "Śledzona",
    notInstalled: "Nie zainstalowano",
    updateAvailable: "Nowa wersja",
    install: "Zainstaluj",
    updateNow: "Aktualizuj teraz",
    uninstall: "Odinstaluj",
    ignoreVersion: "Pomiń tę wersję",
    trackExternal: "Oznacz jako zainstalowane",
    downloadVerifiedOnly: "Pobierz paczkę (SHA-256)",
    downloadSavedTo: "Zweryfikowana paczka zapisana w",
    changelog: "Zmiany w wersji",
    targetLabel: "Platforma docelowa",
    sha256Label: "SHA-256 paczki",
    switchEmuLabel: "Katalog emulatora Switcha lub karty SD",
    switchVersionsLabel: "Wymagana wersja gry",
    browseDir: "Wybierz folder",
    browseFile: "Wybierz plik",
    detectedEmulators: "Wykryte emulatory",
    detectSteam: "Wykryj Steam",
    steamNotFound: "Nie znaleziono tej gry w wykrytych bibliotekach Steam.",
    switchLayoutDetected: "Wykryty układ",
    switchTitleAuto: "Dopasowane TitleID",
    switchTitleSelect: "Wybierz TitleID / region",
    switchModFolder: "Izolowany folder moda",
    discSourceLabel: "Oryginalny obraz gry (ISO / CSO / BIN+CUE)",
    discSafFolderLabel: "Folder z obrazem płyty (ROMs — pamięć lub karta SD)",
    discSafSelectFile: "Wybierz plik obrazu w tym folderze",
    discSafEmpty: "Brak pasujących plików obrazu w wybranym folderze.",
    discOutputLabel: "Folder zapisu spatchowanego obrazu (opcjonalnie)",
    discSafeNote: "Oryginalny plik nigdy nie jest modyfikowany.",
    discHashOk: "Obraz źródłowy zweryfikowany",
    discHashMismatch: "Obraz nie pasuje do wymaganej sumy kontrolnej",
    pcDirLabel: "Katalog gry PC",
    androidSwitchHint:
      "Na Androidzie kliknij „Wybierz folder” → menu ☰ w lewym górnym rogu → wybierz Eden / Citron / Sudachi → folder load → „Użyj tego folderu” (jednorazowo).",
    androidPcSafHint:
      "Na Androidzie wskaż folder gry (GameNative pamięć zewnętrzna / SD lub DroidDeck karta SD / folder Games). Apka sprawdzi wymagane pliki przed podmianą i obsłuży opcjonalne łatki EXE.",
    optionalPatchesTitle: "Opcjonalne łatki EXE (jednorazowe)",
    patcherOptionsTitle: "Opcje patchera",
    optStateClean: "Czysty oryginał",
    optStateApplied: "Zainstalowano",
    optStateLegacy: "Starsza wersja — można zaktualizować",
    optStateUnknown: "Nieznana / zmodyfikowana wersja EXE",
    optStateMissing: "Nie znaleziono pliku EXE w folderze",
    optApply: "Zastosuj",
    optRestore: "Przywróć oryginał",
    optRefresh: "Sprawdź status",
    droidDeckTitle: "Android + DroidDeck / GameNative",
    droidDeckBody:
      "Ten mod wymaga instalatora PC (Windows/Linux). Pobierz zweryfikowaną paczkę tutaj i uruchom wersję Linux tego programu lub patcher w środowisku Linux Desktop wewnątrz DroidDeck (albo przenieś paczkę na PC).",
    downloading: "Pobieranie i weryfikacja SHA-256...",
    installing: "Instalowanie...",
    installDone: "Instalacja zakończona pomyślnie.",
    logsTitle: "Log operacji",
    rollbackTitle: "Wykryto przerwaną instalację",
    rollbackAction: "Przywróć kopię zapasową",
    settingsTitle: "Ustawienia",
    androidPermissionsBtn: "Uprawnienia Androida (pamięć i powiadomienia)",
    permWizardTitle: "Uprawnienia na Androidzie",
    permWizardIntro:
      "Zanim zaczniesz, przyznaj potrzebne uprawnienia — poniżej dokładnie wyjaśniamy, do czego służą.",
    permNotifTitle: "Powiadomienia o aktualizacjach modów",
    permNotifReason:
      "Pozwala sprawdzać w tle (co 12 godzin, bez drenu baterii), czy wyszła nowa wersja zainstalowanego przez Ciebie moda, i wyświetlić powiadomienie systemowe.",
    permNotifBtn: "Włącz powiadomienia",
    permStorageTitle: "Pełny dostęp do pamięci urządzenia",
    permStorageReason:
      "Pozwala zapisywać mody, kopie zapasowe oraz spatchowane obrazy ROM/ISO bezpośrednio w pamięci telefonu i na karcie SD (bez powolnego kopiowania przez cache). Dla emulatorów Switch (Eden / Citron / Sudachi) możesz dodatkowo wskazać ich folder poniżej lub w Ustawieniach.",
    permStorageBtn: "Przyznaj pełny dostęp do pamięci",
    permSwitchFolderBtn: "Opcjonalnie: wskaż folder emulatora Switch (SAF)",
    permLegacyBtn: "Przyznaj uprawnienie pamięci",
    permGranted: "PRZYZNANO",
    permPending: "DO PRZYZNANIA",
    permSkipForNow: "Pomiń na razie",
    permDone: "Gotowe",
    emulatorsSection: "Katalogi emulatorów Switch",
    switch1DirLabel: "Katalog emulatora Switch 1 (lub folder load/mods)",
    separateSwitch2Label: "Użyj osobnego katalogu emulatora dla Switch 2",
    switch2DirLabel: "Katalog emulatora Switch 2 (lub folder load/mods)",
    advancedLabel: "Zaawansowane",
    resetDefault: "Przywróć domyślny",
    catalogUrlLabel: "Własny adres katalogu (opcjonalne nadpisanie)",
    languageLabel: "Język interfejsu",
    themeLabel: "Motyw",
    themeDark: "Ciemny",
    themeLight: "Jasny (papier)",
    notificationsLabel: "Powiadomienia systemowe przy starcie",
    wineLabel: "Komenda Wine / Proton (opcjonalnie, Linux)",
    save: "Zapisz",
    close: "Zamknij",
    appUpdateBanner: "Dostępna nowa wersja aplikacji",
    updateNotificationTitle: "Unburger Mod Updater",
  },
  en: {
    appTitle: "Unburger Mod Updater",
    all: "All",
    updates: "Updates",
    installed: "Installed",
    settings: "Settings",
    refresh: "Refresh",
    searchPlaceholder: "Search games...",
    catalogNotConfigured: "Catalog index URL (index.json) is not configured yet.",
    configureNow: "Configure catalog URL",
    syncOffline: "OFFLINE (CACHE)",
    syncCached: "ETAG OK",
    syncFresh: "SYNCED",
    noGamesMatch: "No mods match the current filter.",
    showUpdates: "Show updates",
    showAll: "Show all",
    upToDate: "Up to date",
    tracked: "Tracked",
    notInstalled: "Not installed",
    updateAvailable: "Update available",
    install: "Install",
    updateNow: "Update now",
    uninstall: "Uninstall",
    ignoreVersion: "Skip this version",
    trackExternal: "Mark as installed",
    downloadVerifiedOnly: "Download package (SHA-256)",
    downloadSavedTo: "Verified package saved to",
    changelog: "Release notes",
    targetLabel: "Target platform",
    sha256Label: "Package SHA-256",
    switchEmuLabel: "Switch emulator directory or Atmosphere SD root",
    switchVersionsLabel: "Supported game versions",
    browseDir: "Choose folder",
    browseFile: "Choose file",
    detectedEmulators: "Detected emulators",
    detectSteam: "Detect Steam",
    steamNotFound: "Game not found in detected Steam libraries.",
    switchLayoutDetected: "Detected layout",
    switchTitleAuto: "Matched TitleID",
    switchTitleSelect: "Select TitleID / region",
    switchModFolder: "Isolated mod folder",
    discSourceLabel: "Original disc image (ISO / CSO / BIN+CUE)",
    discSafFolderLabel: "Disc image folder (ROMs — internal storage or SD card)",
    discSafSelectFile: "Select disc image file in this folder",
    discSafEmpty: "No matching disc files found in the selected folder.",
    discOutputLabel: "Output folder for patched image (optional)",
    discSafeNote: "The original disc image is never modified.",
    discHashOk: "Source disc verified",
    discHashMismatch: "Selected disc does not match expected checksums",
    pcDirLabel: "PC game directory",
    androidSwitchHint:
      "On Android, tap 'Choose folder' → ☰ top-left menu → select Eden / Citron / Sudachi → load folder → 'Use this folder' (one-time setup).",
    androidPcSafHint:
      "On Android, pick the game folder (GameNative external storage / SD or DroidDeck SD card / Games folder). Required files are verified before copying, and optional EXE patches work directly here too.",
    optionalPatchesTitle: "Optional EXE patches (one-time)",
    patcherOptionsTitle: "Patcher options",
    optStateClean: "Clean original",
    optStateApplied: "Applied",
    optStateLegacy: "Legacy patch — ready to upgrade",
    optStateUnknown: "Unknown / modified EXE",
    optStateMissing: "EXE file not found in folder",
    optApply: "Apply",
    optRestore: "Restore original",
    optRefresh: "Check status",
    droidDeckTitle: "Android + DroidDeck / GameNative",
    droidDeckBody:
      "This mod requires a PC installer (Windows/Linux). Download the verified package here and run the Linux build or patcher inside DroidDeck's Linux desktop environment (or transfer it to a PC).",
    downloading: "Downloading and verifying SHA-256...",
    installing: "Installing...",
    installDone: "Installation completed.",
    logsTitle: "Operation log",
    rollbackTitle: "Interrupted installation detected",
    rollbackAction: "Restore backup",
    settingsTitle: "Settings",
    androidPermissionsBtn: "Android permissions (storage & notifications)",
    permWizardTitle: "Android Permissions Setup",
    permWizardIntro:
      "Before you begin, grant the permissions you want to use — here is why each one is needed.",
    permNotifTitle: "Mod update notifications",
    permNotifReason:
      "Lets the app check in the background (every 12 hours, battery-friendly) when a newer version of one of your installed mods is released and notify you.",
    permNotifBtn: "Allow notifications",
    permStorageTitle: "Full device storage access",
    permStorageReason:
      "Lets the app save mods, backups, and patched ROM/ISO images directly in internal storage and SD cards at native speed. For Switch emulators (Eden / Citron / Sudachi), you can optionally link their folder below or later in Settings.",
    permStorageBtn: "Grant full storage access",
    permSwitchFolderBtn: "Optional: link Switch emulator folder (SAF)",
    permLegacyBtn: "Grant storage permission",
    permGranted: "GRANTED",
    permPending: "NOT YET GRANTED",
    permSkipForNow: "Skip for now",
    permDone: "Done",
    emulatorsSection: "Switch emulator directories",
    switch1DirLabel: "Switch 1 emulator directory (or custom load/mods folder)",
    separateSwitch2Label: "Use a separate emulator directory for Switch 2",
    switch2DirLabel: "Switch 2 emulator directory (or custom load/mods folder)",
    advancedLabel: "Advanced",
    resetDefault: "Reset default",
    catalogUrlLabel: "Custom catalog URL (optional override)",
    languageLabel: "Interface language",
    themeLabel: "Theme",
    themeDark: "Dark",
    themeLight: "Light (paper)",
    notificationsLabel: "System update notifications on startup",
    wineLabel: "Wine / Proton command (optional, Linux)",
    save: "Save",
    close: "Close",
    appUpdateBanner: "A new version of the app is available",
    updateNotificationTitle: "Unburger Mod Updater",
  },
} as const;

export type MessageKey = keyof typeof MESSAGES.pl;

export function detectInitialLocale(): Locale {
  if (typeof navigator !== "undefined" && navigator.language.toLowerCase().startsWith("pl")) {
    return "pl";
  }
  return "en";
}

export function t(locale: Locale, key: MessageKey): string {
  return MESSAGES[locale][key];
}

export function formatUpdatesBanner(locale: Locale, count: number): string {
  if (locale === "pl") {
    const mod10 = count % 10;
    const mod100 = count % 100;
    let noun = "aktualizacji";
    if (count === 1) {
      noun = "aktualizacja";
    } else if (mod10 >= 2 && mod10 <= 4 && (mod100 < 12 || mod100 > 14)) {
      noun = "aktualizacje";
    }
    return `Dostępne: ${count} ${noun} modów`;
  }
  return count === 1 ? "1 mod update available" : `${count} mod updates available`;
}

export function resolveLocalized(map: LocalizedText | undefined, locale: Locale): string {
  if (!map) return "";
  if (map[locale]) return map[locale];
  if (map.en) return map.en;
  if (map.pl) return map.pl;
  const first = Object.values(map)[0];
  return first ?? "";
}
