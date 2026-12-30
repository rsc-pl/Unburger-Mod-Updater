use std::path::PathBuf;
use std::process::ExitCode;

use mod_core::catalog::{validate_catalog, CatalogIndex, CatalogService};
use mod_core::disc::compute_disc_hashes;
use mod_core::download::DownloadManager;
use mod_core::installer::uninstall_installation;
use mod_core::state::StateStore;
use mod_core::switch::detect_switch_layout;
use mod_core::update::check_updates;

#[tokio::main]
async fn main() -> ExitCode {
    let args: Vec<String> = std::env::args().skip(1).collect();
    if args.is_empty() {
        print_usage();
        return ExitCode::from(2);
    }

    match run(&args).await {
        Ok(()) => ExitCode::SUCCESS,
        Err(err) => {
            eprintln!("error: {err}");
            ExitCode::FAILURE
        }
    }
}

async fn run(args: &[String]) -> Result<(), Box<dyn std::error::Error>> {
    match args[0].as_str() {
        "catalog" => {
            let url = args.get(1).ok_or("missing catalog URL")?;
            let db_path = args
                .get(2)
                .map(PathBuf::from)
                .unwrap_or_else(|| PathBuf::from(".local/cli-state.db"));
            let store = StateStore::open(&db_path)?;
            let service = CatalogService::new()?;
            let result = service.fetch_or_cached(url, &store).await?;
            println!(
                "games={} from_cache={} offline={} etag={}",
                result.index.games.len(),
                result.from_cache,
                result.offline,
                result.etag.as_deref().unwrap_or("-")
            );
            Ok(())
        }
        "validate-catalog" => {
            let file = args.get(1).ok_or("missing path to index.json")?;
            let raw = std::fs::read_to_string(file)?;
            let index: CatalogIndex = serde_json::from_str(&raw)?;
            validate_catalog(&index)?;
            println!(
                "valid catalog: schema_version={} games={}",
                index.schema_version,
                index.games.len()
            );
            Ok(())
        }
        "updates" => {
            let db_path = args
                .get(1)
                .map(PathBuf::from)
                .unwrap_or_else(|| PathBuf::from(".local/cli-state.db"));
            let store = StateStore::open(&db_path)?;
            let cached = store
                .load_catalog_cache()?
                .ok_or("no cached catalog in state.db; run `catalog <url>` first")?;
            let index = serde_json::from_str(&cached.raw_json)?;
            let installations = store.list_installations()?;
            let summary = check_updates(
                &index,
                &installations,
                current_host_key(),
                env!("CARGO_PKG_VERSION"),
            );
            println!("{}", serde_json::to_string_pretty(&summary)?);
            Ok(())
        }
        "download" => {
            let url = args.get(1).ok_or("missing download URL")?;
            let sha256 = args.get(2).ok_or("missing expected SHA-256")?;
            let out_dir = args
                .get(3)
                .map(PathBuf::from)
                .unwrap_or_else(|| PathBuf::from(".local/cli-staging"));
            let name = args
                .get(4)
                .map(String::as_str)
                .unwrap_or("downloaded.bin");
            let manager = DownloadManager::new()?;
            let path = manager
                .download_verified(url, sha256, &out_dir, name, |_| {})
                .await?;
            println!("verified: {}", path.display());
            Ok(())
        }
        "inspect-disc" => {
            let file = args.get(1).ok_or("missing disc image path")?;
            let hashes = compute_disc_hashes(PathBuf::from(file).as_path())?;
            println!("{}", serde_json::to_string_pretty(&hashes)?);
            Ok(())
        }
        "inspect-switch" => {
            let dir = args.get(1).ok_or("missing Switch emulator or SD path")?;
            match detect_switch_layout(PathBuf::from(dir).as_path()) {
                Some((root, layout)) => {
                    println!("layout={layout:?} root={}", root.display());
                    Ok(())
                }
                None => Err("directory does not match any known Switch layout".into()),
            }
        }
        "uninstall" => {
            let id: i64 = args.get(1).ok_or("missing installation id")?.parse()?;
            let db_path = args
                .get(2)
                .map(PathBuf::from)
                .unwrap_or_else(|| PathBuf::from(".local/cli-state.db"));
            let backups_dir = args
                .get(3)
                .map(PathBuf::from)
                .unwrap_or_else(|| PathBuf::from(".local/cli-backups"));
            let store = StateStore::open(&db_path)?;
            uninstall_installation(id, &store, &backups_dir)?;
            println!("uninstalled installation {id}");
            Ok(())
        }
        _ => {
            print_usage();
            Err(format!("unknown subcommand: {}", args[0]).into())
        }
    }
}

fn current_host_key() -> &'static str {
    #[cfg(all(target_os = "windows", target_arch = "x86_64"))]
    {
        "windows-x64"
    }
    #[cfg(all(target_os = "linux", target_arch = "x86_64"))]
    {
        "linux-x64"
    }
    #[cfg(all(target_os = "android", target_arch = "aarch64"))]
    {
        "android-arm64"
    }
    #[cfg(not(any(
        all(target_os = "windows", target_arch = "x86_64"),
        all(target_os = "linux", target_arch = "x86_64"),
        all(target_os = "android", target_arch = "aarch64")
    )))]
    {
        "any"
    }
}

fn print_usage() {
    eprintln!("Usage:");
    eprintln!("  mod-cli catalog <index-url> [state.db]");
    eprintln!("  mod-cli validate-catalog <index.json>");
    eprintln!("  mod-cli updates [state.db]");
    eprintln!("  mod-cli download <url> <sha256> [out-dir] [filename]");
    eprintln!("  mod-cli inspect-disc <disc-image>");
    eprintln!("  mod-cli inspect-switch <emulator-or-sd-dir>");
    eprintln!("  mod-cli uninstall <installation-id> [state.db] [backups-dir]");
}
