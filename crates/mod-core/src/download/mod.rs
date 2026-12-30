use std::path::{Path, PathBuf};
use std::time::Duration;

use reqwest::header::RANGE;
use reqwest::StatusCode;
use sha2::{Digest, Sha256};
use tokio::fs::{self, OpenOptions};
use tokio::io::{AsyncReadExt, AsyncWriteExt};

use crate::error::{CoreError, Result};

#[derive(Debug, Clone, Copy)]
pub struct DownloadProgress {
    pub downloaded_bytes: u64,
    pub total_bytes: Option<u64>,
}

pub struct DownloadManager {
    client: reqwest::Client,
}

impl DownloadManager {
    pub fn new() -> Result<Self> {
        let client = reqwest::Client::builder()
            .user_agent(concat!(
                "UnburgerModUpdater/",
                env!("CARGO_PKG_VERSION")
            ))
            .connect_timeout(Duration::from_secs(15))
            .build()?;
        Ok(Self { client })
    }

    pub async fn download_verified<F>(
        &self,
        url: &str,
        expected_sha256: &str,
        staging_dir: &Path,
        asset_name: &str,
        mut on_progress: F,
    ) -> Result<PathBuf>
    where
        F: FnMut(DownloadProgress),
    {
        fs::create_dir_all(staging_dir).await?;
        let final_path = staging_dir.join(asset_name);
        let part_path = staging_dir.join(format!("{asset_name}.part"));

        if final_path.exists() {
            let existing_hash = compute_file_sha256(&final_path).await?;
            if existing_hash.eq_ignore_ascii_case(expected_sha256) {
                let len = fs::metadata(&final_path).await?.len();
                on_progress(DownloadProgress {
                    downloaded_bytes: len,
                    total_bytes: Some(len),
                });
                return Ok(final_path);
            }
            let _ = fs::remove_file(&final_path).await;
        }

        let existing_len = match fs::metadata(&part_path).await {
            Ok(meta) => meta.len(),
            Err(_) => 0,
        };

        let mut req = self.client.get(url);
        if existing_len > 0 {
            req = req.header(RANGE, format!("bytes={existing_len}-"));
        }

        let mut resp = req.send().await?;
        let status = resp.status();

        let (mut file, mut downloaded, total_bytes) = if status == StatusCode::PARTIAL_CONTENT {
            let remaining = resp.content_length();
            let file = OpenOptions::new().append(true).open(&part_path).await?;
            (file, existing_len, remaining.map(|r| r + existing_len))
        } else if status.is_success() {
            let total = resp.content_length();
            let file = OpenOptions::new()
                .create(true)
                .write(true)
                .truncate(true)
                .open(&part_path)
                .await?;
            (file, 0u64, total)
        } else if status == StatusCode::RANGE_NOT_SATISFIABLE && existing_len > 0 {
            let _ = fs::remove_file(&part_path).await;
            let mut retry_resp = self.client.get(url).send().await?;
            if !retry_resp.status().is_success() {
                return Err(CoreError::HttpStatus {
                    status: retry_resp.status().as_u16(),
                    url: url.to_string(),
                });
            }
            let total = retry_resp.content_length();
            let mut file = OpenOptions::new()
                .create(true)
                .write(true)
                .truncate(true)
                .open(&part_path)
                .await?;
            let mut got = 0u64;
            while let Some(chunk) = retry_resp.chunk().await? {
                file.write_all(&chunk).await?;
                got += chunk.len() as u64;
                on_progress(DownloadProgress {
                    downloaded_bytes: got,
                    total_bytes: total,
                });
            }
            file.flush().await?;
            drop(file);
            return finalize_verified(&part_path, &final_path, asset_name, expected_sha256).await;
        } else {
            return Err(CoreError::HttpStatus {
                status: status.as_u16(),
                url: url.to_string(),
            });
        };

        while let Some(chunk) = resp.chunk().await? {
            file.write_all(&chunk).await?;
            downloaded += chunk.len() as u64;
            on_progress(DownloadProgress {
                downloaded_bytes: downloaded,
                total_bytes,
            });
        }
        file.flush().await?;
        drop(file);

        finalize_verified(&part_path, &final_path, asset_name, expected_sha256).await
    }
}

async fn finalize_verified(
    part_path: &Path,
    final_path: &Path,
    asset_name: &str,
    expected_sha256: &str,
) -> Result<PathBuf> {
    let actual_hash = compute_file_sha256(part_path).await?;
    if !actual_hash.eq_ignore_ascii_case(expected_sha256) {
        let _ = fs::remove_file(part_path).await;
        return Err(CoreError::ChecksumMismatch {
            asset: asset_name.to_string(),
            expected: expected_sha256.to_ascii_lowercase(),
            actual: actual_hash,
        });
    }
    fs::rename(part_path, final_path).await?;
    Ok(final_path.to_path_buf())
}

pub async fn compute_file_sha256(path: &Path) -> Result<String> {
    let mut file = fs::File::open(path).await?;
    let mut hasher = Sha256::new();
    let mut buf = vec![0u8; 64 * 1024];
    loop {
        let n = file.read(&mut buf).await?;
        if n == 0 {
            break;
        }
        hasher.update(&buf[..n]);
    }
    Ok(hex::encode(hasher.finalize()))
}

#[cfg(test)]
mod tests {
    use tempfile::tempdir;
    use wiremock::matchers::{header, method, path};
    use wiremock::{Mock, MockServer, ResponseTemplate};

    use super::*;

    #[tokio::test]
    async fn downloads_resumes_and_verifies_sha256() {
        let server = MockServer::start().await;
        let payload = b"unburger-mod-payload-bytes-1234567890";
        let expected_sha = hex::encode(Sha256::digest(payload));

        let dir = tempdir().unwrap();
        let part = dir.path().join("mod.zip.part");
        fs::write(&part, &payload[..10]).await.unwrap();

        Mock::given(method("GET"))
            .and(path("/mod.zip"))
            .and(header("Range", "bytes=10-"))
            .respond_with(
                ResponseTemplate::new(206)
                    .set_body_bytes(payload[10..].to_vec()),
            )
            .mount(&server)
            .await;

        let mgr = DownloadManager::new().unwrap();
        let mut last_bytes = 0u64;
        let out = mgr
            .download_verified(
                &format!("{}/mod.zip", server.uri()),
                &expected_sha,
                dir.path(),
                "mod.zip",
                |p| last_bytes = p.downloaded_bytes,
            )
            .await
            .unwrap();

        assert_eq!(last_bytes, payload.len() as u64);
        assert_eq!(fs::read(&out).await.unwrap(), payload);
        assert!(!part.exists());
    }

    #[tokio::test]
    async fn rejects_and_removes_corrupted_download() {
        let server = MockServer::start().await;
        Mock::given(method("GET"))
            .and(path("/bad.zip"))
            .respond_with(ResponseTemplate::new(200).set_body_bytes(b"corrupt".to_vec()))
            .mount(&server)
            .await;

        let dir = tempdir().unwrap();
        let mgr = DownloadManager::new().unwrap();
        let res = mgr
            .download_verified(
                &format!("{}/bad.zip", server.uri()),
                &"0".repeat(64),
                dir.path(),
                "bad.zip",
                |_| {},
            )
            .await;

        assert!(matches!(res, Err(CoreError::ChecksumMismatch { .. })));
        assert!(!dir.path().join("bad.zip").exists());
        assert!(!dir.path().join("bad.zip.part").exists());
    }
}
