use std::fs::{self, File};
use std::io;
use std::path::{Component, Path, PathBuf};

use crate::error::{CoreError, Result};

pub fn extract_archive(
    archive_path: &Path,
    dest_dir: &Path,
    strip_components: usize,
) -> Result<Vec<PathBuf>> {
    extract_archive_with_progress(archive_path, dest_dir, strip_components, |_, _, _| {})
}

pub fn extract_archive_with_progress<F>(
    archive_path: &Path,
    dest_dir: &Path,
    strip_components: usize,
    mut on_progress: F,
) -> Result<Vec<PathBuf>>
where
    F: FnMut(usize, usize, &str),
{
    fs::create_dir_all(dest_dir)?;
    let lower = archive_path
        .file_name()
        .and_then(|s| s.to_str())
        .unwrap_or("")
        .to_ascii_lowercase();

    if lower.ends_with(".zip") {
        extract_zip(archive_path, dest_dir, strip_components, &mut on_progress)
    } else if lower.ends_with(".tar.zst") || lower.ends_with(".tzst") {
        extract_tar_zst(archive_path, dest_dir, strip_components, &mut on_progress)
    } else if lower.ends_with(".7z") {
        extract_7z(archive_path, dest_dir, strip_components, &mut on_progress)
    } else {
        Err(CoreError::UnsupportedArchive(lower))
    }
}

pub fn sanitize_entry_path(raw: &Path, strip_components: usize) -> Result<Option<PathBuf>> {
    let mut clean = PathBuf::new();
    for comp in raw.components() {
        match comp {
            Component::Normal(part) => clean.push(part),
            Component::CurDir => {}
            Component::ParentDir | Component::RootDir | Component::Prefix(_) => {
                return Err(CoreError::ArchiveTraversal(raw.display().to_string()));
            }
        }
    }

    let parts: Vec<_> = clean.components().collect();
    if parts.len() <= strip_components {
        return Ok(None);
    }

    let mut stripped = PathBuf::new();
    for part in &parts[strip_components..] {
        stripped.push(part.as_os_str());
    }
    Ok(Some(stripped))
}

fn extract_zip<F>(
    archive_path: &Path,
    dest_dir: &Path,
    strip_components: usize,
    on_progress: &mut F,
) -> Result<Vec<PathBuf>>
where
    F: FnMut(usize, usize, &str),
{
    let file = File::open(archive_path)?;
    let mut archive =
        zip::ZipArchive::new(file).map_err(|e| CoreError::Archive(e.to_string()))?;
    let total = archive.len();
    let mut extracted = Vec::new();

    for i in 0..total {
        let mut entry = archive
            .by_index(i)
            .map_err(|e| CoreError::Archive(e.to_string()))?;
        let raw_name = Path::new(entry.name());
        let Some(rel_path) = sanitize_entry_path(raw_name, strip_components)? else {
            continue;
        };

        let out_path = dest_dir.join(&rel_path);
        if entry.is_dir() {
            fs::create_dir_all(&out_path)?;
            continue;
        }
        if entry.is_symlink() {
            return Err(CoreError::ArchiveTraversal(entry.name().to_string()));
        }

        if let Some(parent) = out_path.parent() {
            fs::create_dir_all(parent)?;
        }
        let mut out_file = File::create(&out_path)?;
        io::copy(&mut entry, &mut out_file)?;

        #[cfg(unix)]
        if let Some(mode) = entry.unix_mode() {
            use std::os::unix::fs::PermissionsExt;
            let sanitized_mode = mode & 0o777;
            if sanitized_mode != 0 {
                fs::set_permissions(&out_path, fs::Permissions::from_mode(sanitized_mode))?;
            }
        }

        let name_str = rel_path.to_string_lossy().to_string();
        extracted.push(rel_path);
        on_progress(i + 1, total, &name_str);
    }

    Ok(extracted)
}

fn extract_tar_zst<F>(
    archive_path: &Path,
    dest_dir: &Path,
    strip_components: usize,
    on_progress: &mut F,
) -> Result<Vec<PathBuf>>
where
    F: FnMut(usize, usize, &str),
{
    let file = File::open(archive_path)?;
    let decoder = zstd::stream::read::Decoder::new(file)
        .map_err(|e| CoreError::Archive(e.to_string()))?;
    let mut tar = tar::Archive::new(decoder);
    let mut extracted = Vec::new();

    for entry_res in tar.entries()? {
        let mut entry = entry_res?;
        let entry_type = entry.header().entry_type();
        let raw_path = entry.path()?.into_owned();

        if entry_type.is_symlink() || entry_type.is_hard_link() {
            return Err(CoreError::ArchiveTraversal(raw_path.display().to_string()));
        }

        let Some(rel_path) = sanitize_entry_path(&raw_path, strip_components)? else {
            continue;
        };
        let out_path = dest_dir.join(&rel_path);

        if entry_type.is_dir() {
            fs::create_dir_all(&out_path)?;
            continue;
        }
        if !entry_type.is_file() {
            continue;
        }

        if let Some(parent) = out_path.parent() {
            fs::create_dir_all(parent)?;
        }
        let mut out_file = File::create(&out_path)?;
        io::copy(&mut entry, &mut out_file)?;

        #[cfg(unix)]
        if let Ok(mode) = entry.header().mode() {
            use std::os::unix::fs::PermissionsExt;
            let sanitized_mode = mode & 0o777;
            if sanitized_mode != 0 {
                fs::set_permissions(&out_path, fs::Permissions::from_mode(sanitized_mode))?;
            }
        }

        let name_str = rel_path.to_string_lossy().to_string();
        extracted.push(rel_path);
        on_progress(extracted.len(), 0, &name_str);
    }

    Ok(extracted)
}

fn extract_7z<F>(
    archive_path: &Path,
    dest_dir: &Path,
    strip_components: usize,
    on_progress: &mut F,
) -> Result<Vec<PathBuf>>
where
    F: FnMut(usize, usize, &str),
{
    let mut extracted = Vec::new();
    let result = sevenz_rust2::decompress_file_with_extract_fn(
        archive_path,
        dest_dir,
        |entry, reader, _dest| {
            let raw_path = Path::new(entry.name());
            let rel_opt = sanitize_entry_path(raw_path, strip_components)
                .map_err(|e| sevenz_rust2::Error::Other(e.to_string().into()))?;
            let Some(rel_path) = rel_opt else {
                return Ok(true);
            };
            let out_path = dest_dir.join(&rel_path);
            if entry.is_directory() {
                fs::create_dir_all(&out_path)?;
                return Ok(true);
            }
            if let Some(parent) = out_path.parent() {
                fs::create_dir_all(parent)?;
            }
            let mut out_file = File::create(&out_path)?;
            io::copy(reader, &mut out_file)?;
            let name_str = rel_path.to_string_lossy().to_string();
            extracted.push(rel_path);
            on_progress(extracted.len(), 0, &name_str);
            Ok(true)
        },
    );

    match result {
        Ok(()) => Ok(extracted),
        Err(err) => {
            let msg = err.to_string();
            if msg.contains("unsafe archive entry path rejected") {
                Err(CoreError::ArchiveTraversal(msg))
            } else {
                Err(CoreError::Archive(msg))
            }
        }
    }
}

pub fn ensure_executable(path: &Path) -> Result<()> {
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let meta = fs::metadata(path)?;
        let mode = meta.permissions().mode();
        fs::set_permissions(path, fs::Permissions::from_mode(mode | 0o755))?;
    }
    #[cfg(not(unix))]
    {
        let _ = path;
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use std::io::Write;
    use tempfile::tempdir;
    use zip::write::SimpleFileOptions;

    use super::*;

    #[test]
    fn extracts_zip_with_strip_components() {
        let dir = tempdir().unwrap();
        let zip_path = dir.path().join("mod.zip");
        {
            let file = File::create(&zip_path).unwrap();
            let mut zw = zip::ZipWriter::new(file);
            zw.start_file("wrapper/romfs/text.bin", SimpleFileOptions::default())
                .unwrap();
            zw.write_all(b"hello").unwrap();
            zw.finish().unwrap();
        }

        let out = dir.path().join("out");
        let files = extract_archive(&zip_path, &out, 1).unwrap();
        assert_eq!(files, vec![PathBuf::from("romfs/text.bin")]);
        assert_eq!(fs::read(out.join("romfs/text.bin")).unwrap(), b"hello");
    }

    #[test]
    fn rejects_zip_slip_traversal() {
        let dir = tempdir().unwrap();
        let zip_path = dir.path().join("evil.zip");
        {
            let file = File::create(&zip_path).unwrap();
            let mut zw = zip::ZipWriter::new(file);
            zw.start_file("../../escape.txt", SimpleFileOptions::default())
                .unwrap();
            zw.write_all(b"nope").unwrap();
            zw.finish().unwrap();
        }

        let out = dir.path().join("out");
        let res = extract_archive(&zip_path, &out, 0);
        assert!(matches!(res, Err(CoreError::ArchiveTraversal(_))));
        assert!(!dir.path().join("escape.txt").exists());
    }

    #[test]
    fn extracts_tar_zst_cleanly() {
        let dir = tempdir().unwrap();
        let archive_path = dir.path().join("mod.tar.zst");
        {
            let file = File::create(&archive_path).unwrap();
            let enc = zstd::stream::write::Encoder::new(file, 1).unwrap().auto_finish();
            let mut builder = tar::Builder::new(enc);
            let data = b"payload";
            let mut header = tar::Header::new_gnu();
            header.set_size(data.len() as u64);
            header.set_mode(0o644);
            header.set_cksum();
            builder.append_data(&mut header, "data/file.txt", &data[..]).unwrap();
            builder.finish().unwrap();
        }

        let out = dir.path().join("out");
        let files = extract_archive(&archive_path, &out, 0).unwrap();
        assert_eq!(files, vec![PathBuf::from("data/file.txt")]);
        assert_eq!(fs::read(out.join("data/file.txt")).unwrap(), b"payload");
    }
}
