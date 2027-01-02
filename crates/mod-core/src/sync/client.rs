use std::path::Path;
use std::time::{Duration, Instant};

use chrono::Utc;
use reqwest::header::AUTHORIZATION;
use sha2::{Digest, Sha256};
use tokio::fs::File;
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::TcpStream;

use crate::error::{CoreError, Result};

use super::protocol::{
    DeviceIdentity, PairRequest, PairResponse, PairedPeer, ServerInfoResponse, SyncInventory,
    SyncKind, SyncTransferResult,
};
use super::server::{percent_decode, percent_encode};

#[derive(Debug, Clone)]
pub struct PulledZipInfo {
    pub sha256: String,
    pub last_modified: String,
    pub last_modified_ms: i64,
    pub game_name: String,
    pub size_bytes: u64,
}

fn lan_client() -> Result<reqwest::Client> {
    reqwest::Client::builder()
        .no_proxy()
        .connect_timeout(Duration::from_secs(6))
        .build()
        .map_err(CoreError::Network)
}

fn peer_base_url(host: &str, port: u16) -> String {
    let clean_host = host.trim().trim_start_matches("http://").trim_end_matches('/');
    if clean_host.contains(':') && !clean_host.starts_with('[') {
        format!("http://[{clean_host}]:{port}")
    } else {
        format!("http://{clean_host}:{port}")
    }
}

pub async fn fetch_peer_info(host: &str, port: u16) -> Result<ServerInfoResponse> {
    let client = lan_client()?;
    let url = format!("{}/api/info", peer_base_url(host, port));
    let resp = client
        .get(&url)
        .timeout(Duration::from_secs(8))
        .send()
        .await
        .map_err(|e| CoreError::Sync(format!("Cannot reach {host}:{port}: {e}")))?;
    if !resp.status().is_success() {
        return Err(CoreError::Sync(format!(
            "Peer returned HTTP {} for /api/info",
            resp.status()
        )));
    }
    resp.json::<ServerInfoResponse>()
        .await
        .map_err(CoreError::Network)
}

pub async fn pair_with_peer(
    host: &str,
    port: u16,
    pin: &str,
    local_identity: &DeviceIdentity,
    local_port: u16,
) -> Result<PairedPeer> {
    let client = lan_client()?;
    let url = format!("{}/api/pair", peer_base_url(host, port));
    let req_body = PairRequest {
        pin: pin.trim().to_string(),
        device_id: local_identity.device_id.clone(),
        name: local_identity.name.clone(),
        os: local_identity.os.clone(),
        port: local_port,
    };
    let resp = client
        .post(&url)
        .timeout(Duration::from_secs(10))
        .json(&req_body)
        .send()
        .await
        .map_err(|e| CoreError::Sync(format!("Cannot reach {host}:{port}: {e}")))?;

    if !resp.status().is_success() {
        let status = resp.status();
        let body = resp.text().await.unwrap_or_default();
        return Err(CoreError::Sync(format!(
            "Pairing rejected ({status}): {body}"
        )));
    }

    let parsed: PairResponse = resp.json().await.map_err(CoreError::Network)?;

    Ok(PairedPeer {
        device_id: parsed.device_id,
        name: parsed.name,
        os: parsed.os,
        host: host.trim().to_string(),
        port,
        token: parsed.token,
        paired_at: Utc::now().to_rfc3339(),
    })
}

pub async fn fetch_peer_inventory(peer: &PairedPeer) -> Result<SyncInventory> {
    let client = lan_client()?;
    let url = format!("{}/api/inventory", peer_base_url(&peer.host, peer.port));
    let resp = client
        .get(&url)
        .timeout(Duration::from_secs(90))
        .header(AUTHORIZATION, format!("Bearer {}", peer.token))
        .send()
        .await
        .map_err(|e| CoreError::Sync(format!("Cannot reach {}: {e}", peer.name)))?;

    if !resp.status().is_success() {
        let status = resp.status();
        let body = resp.text().await.unwrap_or_default();
        return Err(CoreError::Sync(format!(
            "Failed to read inventory from {} ({status}): {body}",
            peer.name
        )));
    }

    resp.json::<SyncInventory>()
        .await
        .map_err(CoreError::Network)
}

#[allow(clippy::too_many_arguments)]
pub async fn push_zip_to_peer(
    peer: &PairedPeer,
    kind: SyncKind,
    item_id: &str,
    game_name: &str,
    last_modified: &str,
    last_modified_ms: i64,
    zip_path: &Path,
    zip_sha256: &str,
    force: bool,
) -> Result<SyncTransferResult> {
    push_zip_to_peer_with_progress(
        peer,
        kind,
        item_id,
        game_name,
        last_modified,
        last_modified_ms,
        zip_path,
        zip_sha256,
        force,
        |_, _| {},
    )
    .await
}

/// Stream a ZIP archive to a paired peer over HTTP/1.1 with live byte-level upload progress.
#[allow(clippy::too_many_arguments)]
pub async fn push_zip_to_peer_with_progress(
    peer: &PairedPeer,
    kind: SyncKind,
    item_id: &str,
    game_name: &str,
    last_modified: &str,
    last_modified_ms: i64,
    zip_path: &Path,
    zip_sha256: &str,
    force: bool,
    mut on_progress: impl FnMut(u64, u64),
) -> Result<SyncTransferResult> {
    let file_len = tokio::fs::metadata(zip_path).await?.len();
    let mut file = File::open(zip_path).await?;

    let clean_host = peer
        .host
        .trim()
        .trim_start_matches("http://")
        .trim_end_matches('/');
    let host_header = if clean_host.contains(':') && !clean_host.starts_with('[') {
        format!("[{clean_host}]:{}", peer.port)
    } else {
        format!("{clean_host}:{}", peer.port)
    };
    let connect_addr = host_header.clone();
    let mut stream = tokio::time::timeout(Duration::from_secs(8), TcpStream::connect(&connect_addr))
        .await
        .map_err(|_| {
            CoreError::Sync(format!(
                "Connection to {} ({connect_addr}) timed out",
                peer.name
            ))
        })?
        .map_err(|e| {
            CoreError::Sync(format!(
                "Cannot connect to {} ({connect_addr}): {e}",
                peer.name
            ))
        })?;

    let target_path = format!(
        "/api/item?kind={}&id={}&force={}",
        kind.as_str(),
        percent_encode(item_id),
        if force { "true" } else { "false" }
    );
    let head = format!(
        "POST {target_path} HTTP/1.1\r\nHost: {host_header}\r\nAuthorization: Bearer {}\r\nContent-Type: application/zip\r\nContent-Length: {file_len}\r\nX-Unburger-Sha256: {zip_sha256}\r\nX-Unburger-Last-Modified-Ms: {last_modified_ms}\r\nX-Unburger-Last-Modified: {last_modified}\r\nX-Unburger-Game-Name: {}\r\nConnection: close\r\n\r\n",
        peer.token,
        percent_encode(game_name)
    );
    stream
        .write_all(head.as_bytes())
        .await
        .map_err(|e| CoreError::Sync(format!("Upload to {} failed: {e}", peer.name)))?;

    on_progress(0, file_len);
    let mut sent: u64 = 0;
    let mut last_emit = Instant::now();
    let mut buf = vec![0u8; 65536];
    loop {
        let n = file.read(&mut buf).await?;
        if n == 0 {
            break;
        }
        stream
            .write_all(&buf[..n])
            .await
            .map_err(|e| CoreError::Sync(format!("Upload to {} failed: {e}", peer.name)))?;
        sent = sent.saturating_add(n as u64);
        if sent == file_len || last_emit.elapsed() >= Duration::from_millis(90) {
            last_emit = Instant::now();
            on_progress(sent, file_len);
        }
    }
    stream
        .flush()
        .await
        .map_err(|e| CoreError::Sync(format!("Upload to {} failed: {e}", peer.name)))?;
    on_progress(file_len, file_len);

    // Read full HTTP/1.1 response (server sends Connection: close).
    let mut resp_bytes = Vec::with_capacity(4096);
    tokio::time::timeout(Duration::from_secs(360), stream.read_to_end(&mut resp_bytes))
        .await
        .map_err(|_| {
            CoreError::Sync(format!(
                "Timed out waiting for {} to finish applying files",
                peer.name
            ))
        })?
        .map_err(|e| CoreError::Sync(format!("Failed reading response from {}: {e}", peer.name)))?;

    let Some(split_pos) = resp_bytes.windows(4).position(|w| w == b"\r\n\r\n") else {
        return Err(CoreError::Sync(format!(
            "Invalid HTTP response from {}",
            peer.name
        )));
    };
    let head_str = String::from_utf8_lossy(&resp_bytes[..split_pos]);
    let status_line = head_str.lines().next().unwrap_or("");
    let status_code: u16 = status_line
        .split_whitespace()
        .nth(1)
        .and_then(|s| s.parse().ok())
        .unwrap_or(500);
    let body_slice = &resp_bytes[split_pos + 4..];

    if (200..300).contains(&status_code) || status_code == 409 {
        return serde_json::from_slice::<SyncTransferResult>(body_slice).map_err(|e| {
            CoreError::Sync(format!(
                "Invalid JSON response from {} ({status_code}): {e}",
                peer.name
            ))
        });
    }
    let body_text = String::from_utf8_lossy(body_slice);
    Err(CoreError::Sync(format!(
        "Upload rejected by {} ({status_code}): {body_text}",
        peer.name
    )))
}

pub async fn pull_zip_from_peer(
    peer: &PairedPeer,
    kind: SyncKind,
    item_id: &str,
    dest_zip: &Path,
) -> Result<PulledZipInfo> {
    pull_zip_from_peer_with_progress(peer, kind, item_id, dest_zip, |_, _| {}).await
}

pub async fn pull_zip_from_peer_with_progress(
    peer: &PairedPeer,
    kind: SyncKind,
    item_id: &str,
    dest_zip: &Path,
    mut on_progress: impl FnMut(u64, u64),
) -> Result<PulledZipInfo> {
    let client = lan_client()?;
    let url = format!(
        "{}/api/item?kind={}&id={}",
        peer_base_url(&peer.host, peer.port),
        kind.as_str(),
        percent_encode(item_id),
    );

    let mut resp = client
        .get(&url)
        .header(AUTHORIZATION, format!("Bearer {}", peer.token))
        .send()
        .await
        .map_err(|e| CoreError::Sync(format!("Download from {} failed: {e}", peer.name)))?;

    if !resp.status().is_success() {
        let status = resp.status();
        let body = resp.text().await.unwrap_or_default();
        return Err(CoreError::Sync(format!(
            "Download failed from {} ({status}): {body}",
            peer.name
        )));
    }

    let expected_len = resp.content_length().unwrap_or(0);
    let expected_sha = resp
        .headers()
        .get("x-unburger-sha256")
        .and_then(|v| v.to_str().ok())
        .map(|s| s.trim().to_ascii_lowercase())
        .unwrap_or_default();
    if expected_sha.len() != 64 {
        return Err(CoreError::Sync(
            "Remote peer omitted X-Unburger-Sha256 header".to_string(),
        ));
    }
    let last_modified_ms = resp
        .headers()
        .get("x-unburger-last-modified-ms")
        .and_then(|v| v.to_str().ok())
        .and_then(|s| s.parse::<i64>().ok())
        .unwrap_or(0);
    let last_modified = resp
        .headers()
        .get("x-unburger-last-modified")
        .and_then(|v| v.to_str().ok())
        .unwrap_or("")
        .to_string();
    let game_name = resp
        .headers()
        .get("x-unburger-game-name")
        .and_then(|v| v.to_str().ok())
        .map(percent_decode)
        .filter(|s| !s.trim().is_empty())
        .unwrap_or_else(|| item_id.to_string());

    if let Some(parent) = dest_zip.parent() {
        tokio::fs::create_dir_all(parent).await?;
    }
    let mut out = File::create(dest_zip).await?;
    let mut hasher = Sha256::new();
    let mut total_bytes: u64 = 0;
    let mut last_emit = Instant::now();
    on_progress(0, expected_len);

    loop {
        let next = resp.chunk().await;
        match next {
            Ok(Some(chunk)) => {
                if let Err(e) = out.write_all(&chunk).await {
                    drop(out);
                    let _ = tokio::fs::remove_file(dest_zip).await;
                    return Err(e.into());
                }
                hasher.update(&chunk);
                total_bytes = total_bytes.saturating_add(chunk.len() as u64);
                if last_emit.elapsed() >= Duration::from_millis(90) {
                    last_emit = Instant::now();
                    on_progress(total_bytes, expected_len.max(total_bytes));
                }
            }
            Ok(None) => break,
            Err(e) => {
                drop(out);
                let _ = tokio::fs::remove_file(dest_zip).await;
                return Err(CoreError::Sync(format!(
                    "Stream error from {}: {e}",
                    peer.name
                )));
            }
        }
    }
    if let Err(e) = out.flush().await {
        drop(out);
        let _ = tokio::fs::remove_file(dest_zip).await;
        return Err(e.into());
    }
    on_progress(total_bytes, expected_len.max(total_bytes));

    let actual_sha = hex::encode(hasher.finalize());
    if !actual_sha.eq_ignore_ascii_case(&expected_sha) {
        let _ = tokio::fs::remove_file(dest_zip).await;
        return Err(CoreError::ChecksumMismatch {
            asset: item_id.to_string(),
            expected: expected_sha,
            actual: actual_sha,
        });
    }

    Ok(PulledZipInfo {
        sha256: actual_sha,
        last_modified,
        last_modified_ms,
        game_name,
        size_bytes: total_bytes,
    })
}
