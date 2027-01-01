use std::collections::HashMap;
use std::future::Future;
use std::net::SocketAddr;
use std::path::PathBuf;
use std::pin::Pin;
use std::sync::Arc;

use sha2::{Digest, Sha256};
use tokio::fs::File;
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::{TcpListener, TcpStream};
use tokio::sync::watch;

use crate::error::{CoreError, Result};

use super::protocol::{
    PairRequest, PairResponse, ServerInfoResponse, SyncInventory, SyncItem, SyncKind,
    SyncTransferResult,
};

const MAX_HEADER_BYTES: usize = 32 * 1024;
const MAX_PAIR_BODY_BYTES: usize = 16 * 1024;

pub type BoxFuture<'a, T> = Pin<Box<dyn Future<Output = T> + Send + 'a>>;

pub struct PreparedOutgoingZip {
    pub zip_path: PathBuf,
    pub sha256: String,
    pub item: SyncItem,
}

pub struct IncomingZipRequest {
    pub kind: SyncKind,
    pub item_id: String,
    pub game_name: String,
    pub last_modified: String,
    pub last_modified_ms: i64,
    pub force: bool,
    pub zip_path: PathBuf,
    pub zip_sha256: String,
}

pub trait SyncServerBackend: Send + Sync + 'static {
    fn server_info(&self) -> ServerInfoResponse;
    fn staging_dir(&self) -> PathBuf;
    fn verify_pin(&self, pin: &str) -> bool;
    fn is_valid_token(&self, token: &str) -> bool;
    fn accept_pair(&self, req: PairRequest, remote_ip: String) -> Result<PairResponse>;
    fn get_inventory(&self) -> BoxFuture<'_, Result<SyncInventory>>;
    fn prepare_outgoing_zip(
        &self,
        kind: SyncKind,
        item_id: String,
    ) -> BoxFuture<'_, Result<PreparedOutgoingZip>>;
    fn receive_incoming_zip(
        &self,
        req: IncomingZipRequest,
    ) -> BoxFuture<'_, Result<SyncTransferResult>>;
}

pub fn constant_time_eq(a: &str, b: &str) -> bool {
    let ab = a.as_bytes();
    let bb = b.as_bytes();
    if ab.len() != bb.len() {
        return false;
    }
    let mut diff = 0u8;
    for (x, y) in ab.iter().zip(bb.iter()) {
        diff |= x ^ y;
    }
    diff == 0
}

pub fn percent_decode(input: &str) -> String {
    let bytes = input.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i] == b'%'
            && i + 2 < bytes.len()
            && let (Some(hi), Some(lo)) = (hex_val(bytes[i + 1]), hex_val(bytes[i + 2]))
        {
            out.push((hi << 4) | lo);
            i += 3;
            continue;
        }
        out.push(bytes[i]);
        i += 1;
    }
    String::from_utf8_lossy(&out).to_string()
}

pub fn percent_encode(input: &str) -> String {
    let mut out = String::with_capacity(input.len());
    for b in input.bytes() {
        if b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_' | b'.' | b'~') {
            out.push(b as char);
        } else {
            out.push_str(&format!("%{b:02X}"));
        }
    }
    out
}

fn hex_val(b: u8) -> Option<u8> {
    match b {
        b'0'..=b'9' => Some(b - b'0'),
        b'a'..=b'f' => Some(b - b'a' + 10),
        b'A'..=b'F' => Some(b - b'A' + 10),
        _ => None,
    }
}

fn parse_query(query: &str) -> HashMap<String, String> {
    let mut map = HashMap::new();
    for pair in query.split('&') {
        if pair.is_empty() {
            continue;
        }
        let mut it = pair.splitn(2, '=');
        let k = percent_decode(it.next().unwrap_or(""));
        let v = percent_decode(it.next().unwrap_or(""));
        if !k.is_empty() {
            map.insert(k, v);
        }
    }
    map
}

struct ParsedRequestHead {
    method: String,
    path: String,
    query: HashMap<String, String>,
    headers: HashMap<String, String>,
    body_prefix: Vec<u8>,
}

async fn read_request_head(stream: &mut TcpStream) -> std::io::Result<Option<ParsedRequestHead>> {
    let mut buf = Vec::with_capacity(4096);
    let mut tmp = [0u8; 4096];
    let header_end = loop {
        if let Some(pos) = buf.windows(4).position(|w| w == b"\r\n\r\n") {
            break pos;
        }
        if buf.len() >= MAX_HEADER_BYTES {
            return Err(std::io::Error::new(
                std::io::ErrorKind::InvalidData,
                "HTTP header too large",
            ));
        }
        let n = stream.read(&mut tmp).await?;
        if n == 0 {
            return Ok(None);
        }
        buf.extend_from_slice(&tmp[..n]);
    };

    let head_str = String::from_utf8_lossy(&buf[..header_end]).to_string();
    let body_prefix = buf[header_end + 4..].to_vec();
    let mut lines = head_str.split("\r\n");
    let req_line = lines.next().unwrap_or("");
    let mut parts = req_line.split_whitespace();
    let method = parts.next().unwrap_or("").to_ascii_uppercase();
    let raw_target = parts.next().unwrap_or("/");
    let (path, query_str) = match raw_target.split_once('?') {
        Some((p, q)) => (p.to_string(), q),
        None => (raw_target.to_string(), ""),
    };
    let query = parse_query(query_str);

    let mut headers = HashMap::new();
    for line in lines {
        if let Some((k, v)) = line.split_once(':') {
            headers.insert(k.trim().to_ascii_lowercase(), v.trim().to_string());
        }
    }

    Ok(Some(ParsedRequestHead {
        method,
        path,
        query,
        headers,
        body_prefix,
    }))
}

async fn send_json_response(
    stream: &mut TcpStream,
    status: u16,
    reason: &str,
    body_bytes: &[u8],
) -> std::io::Result<()> {
    let head = format!(
        "HTTP/1.1 {status} {reason}\r\nContent-Type: application/json; charset=utf-8\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
        body_bytes.len()
    );
    stream.write_all(head.as_bytes()).await?;
    stream.write_all(body_bytes).await?;
    stream.flush().await
}

async fn send_error_json(
    stream: &mut TcpStream,
    status: u16,
    reason: &str,
    message: &str,
) -> std::io::Result<()> {
    let body = serde_json::json!({ "ok": false, "error": message }).to_string();
    send_json_response(stream, status, reason, body.as_bytes()).await
}

async fn read_fixed_body_to_vec(
    stream: &mut TcpStream,
    prefix: &[u8],
    content_length: usize,
) -> std::io::Result<Vec<u8>> {
    let mut out = Vec::with_capacity(content_length);
    let take_prefix = prefix.len().min(content_length);
    out.extend_from_slice(&prefix[..take_prefix]);
    let mut remaining = content_length - take_prefix;
    let mut buf = [0u8; 8192];
    while remaining > 0 {
        let to_read = remaining.min(buf.len());
        let n = stream.read(&mut buf[..to_read]).await?;
        if n == 0 {
            return Err(std::io::Error::new(
                std::io::ErrorKind::UnexpectedEof,
                "unexpected EOF reading request body",
            ));
        }
        out.extend_from_slice(&buf[..n]);
        remaining -= n;
    }
    Ok(out)
}

async fn stream_body_to_file_with_sha256(
    stream: &mut TcpStream,
    prefix: &[u8],
    content_length: u64,
    dest_path: &PathBuf,
) -> std::io::Result<String> {
    if let Some(parent) = dest_path.parent() {
        tokio::fs::create_dir_all(parent).await?;
    }
    let mut file = File::create(dest_path).await?;
    let mut hasher = Sha256::new();

    let take_prefix = (prefix.len() as u64).min(content_length) as usize;
    if take_prefix > 0 {
        file.write_all(&prefix[..take_prefix]).await?;
        hasher.update(&prefix[..take_prefix]);
    }
    let mut remaining = content_length.saturating_sub(take_prefix as u64);
    let mut buf = vec![0u8; 65536];
    while remaining > 0 {
        let to_read = (remaining as usize).min(buf.len());
        let n = stream.read(&mut buf[..to_read]).await?;
        if n == 0 {
            return Err(std::io::Error::new(
                std::io::ErrorKind::UnexpectedEof,
                "unexpected EOF while receiving archive stream",
            ));
        }
        file.write_all(&buf[..n]).await?;
        hasher.update(&buf[..n]);
        remaining -= n as u64;
    }
    file.flush().await?;
    Ok(hex::encode(hasher.finalize()))
}

fn check_bearer_auth(req: &ParsedRequestHead, backend: &dyn SyncServerBackend) -> bool {
    let Some(raw) = req.headers.get("authorization") else {
        return false;
    };
    let Some(token) = raw
        .strip_prefix("Bearer ")
        .or_else(|| raw.strip_prefix("bearer "))
    else {
        return false;
    };
    let trimmed = token.trim();
    !trimmed.is_empty() && backend.is_valid_token(trimmed)
}

async fn handle_connection(
    mut stream: TcpStream,
    peer_addr: SocketAddr,
    backend: Arc<dyn SyncServerBackend>,
) {
    let req = match read_request_head(&mut stream).await {
        Ok(Some(r)) => r,
        Ok(None) => return,
        Err(e) => {
            let _ = send_error_json(&mut stream, 400, "Bad Request", &e.to_string()).await;
            return;
        }
    };

    match (req.method.as_str(), req.path.as_str()) {
        ("GET", "/api/info") => {
            let info = backend.server_info();
            if let Ok(bytes) = serde_json::to_vec(&info) {
                let _ = send_json_response(&mut stream, 200, "OK", &bytes).await;
            }
        }
        ("POST", "/api/pair") => {
            let cl = req
                .headers
                .get("content-length")
                .and_then(|s| s.parse::<usize>().ok())
                .unwrap_or(0);
            if cl == 0 || cl > MAX_PAIR_BODY_BYTES {
                let _ = send_error_json(&mut stream, 400, "Bad Request", "invalid pair request body").await;
                return;
            }
            let body = match read_fixed_body_to_vec(&mut stream, &req.body_prefix, cl).await {
                Ok(b) => b,
                Err(e) => {
                    let _ = send_error_json(&mut stream, 400, "Bad Request", &e.to_string()).await;
                    return;
                }
            };
            let pair_req: PairRequest = match serde_json::from_slice(&body) {
                Ok(p) => p,
                Err(e) => {
                    let _ = send_error_json(&mut stream, 400, "Bad Request", &e.to_string()).await;
                    return;
                }
            };
            if !backend.verify_pin(pair_req.pin.trim()) {
                let _ = send_error_json(&mut stream, 403, "Forbidden", "Invalid pairing PIN").await;
                return;
            }
            match backend.accept_pair(pair_req, peer_addr.ip().to_string()) {
                Ok(resp) => {
                    if let Ok(bytes) = serde_json::to_vec(&resp) {
                        let _ = send_json_response(&mut stream, 200, "OK", &bytes).await;
                    }
                }
                Err(e) => {
                    let _ = send_error_json(&mut stream, 500, "Internal Server Error", &e.to_string()).await;
                }
            }
        }
        ("GET", "/api/inventory") => {
            if !check_bearer_auth(&req, backend.as_ref()) {
                let _ = send_error_json(&mut stream, 401, "Unauthorized", "Authentication required").await;
                return;
            }
            match backend.get_inventory().await {
                Ok(inv) => {
                    if let Ok(bytes) = serde_json::to_vec(&inv) {
                        let _ = send_json_response(&mut stream, 200, "OK", &bytes).await;
                    }
                }
                Err(e) => {
                    let _ = send_error_json(&mut stream, 500, "Internal Server Error", &e.to_string()).await;
                }
            }
        }
        ("GET", "/api/item") => {
            if !check_bearer_auth(&req, backend.as_ref()) {
                let _ = send_error_json(&mut stream, 401, "Unauthorized", "Authentication required").await;
                return;
            }
            let Some(kind) = req.query.get("kind").and_then(|k| SyncKind::parse(k)) else {
                let _ = send_error_json(&mut stream, 400, "Bad Request", "Missing or invalid 'kind'").await;
                return;
            };
            let Some(item_id) = req.query.get("id").filter(|s| !s.trim().is_empty()).cloned() else {
                let _ = send_error_json(&mut stream, 400, "Bad Request", "Missing 'id'").await;
                return;
            };
            match backend.prepare_outgoing_zip(kind, item_id).await {
                Ok(prepared) => {
                    let meta_len = tokio::fs::metadata(&prepared.zip_path)
                        .await
                        .map(|m| m.len())
                        .unwrap_or(0);
                    let headers = format!(
                        "HTTP/1.1 200 OK\r\nContent-Type: application/zip\r\nContent-Length: {meta_len}\r\nX-Unburger-Sha256: {}\r\nX-Unburger-Last-Modified-Ms: {}\r\nX-Unburger-Last-Modified: {}\r\nX-Unburger-Game-Name: {}\r\nConnection: close\r\n\r\n",
                        prepared.sha256,
                        prepared.item.last_modified_ms,
                        prepared.item.last_modified,
                        percent_encode(&prepared.item.game_name),
                    );
                    if stream.write_all(headers.as_bytes()).await.is_ok()
                        && let Ok(mut file) = File::open(&prepared.zip_path).await
                    {
                        let mut buf = vec![0u8; 65536];
                        while let Ok(n) = file.read(&mut buf).await {
                            if n == 0 {
                                break;
                            }
                            if stream.write_all(&buf[..n]).await.is_err() {
                                break;
                            }
                        }
                        let _ = stream.flush().await;
                    }
                    let _ = tokio::fs::remove_file(&prepared.zip_path).await;
                }
                Err(CoreError::NotFound(msg)) => {
                    let _ = send_error_json(&mut stream, 404, "Not Found", &msg).await;
                }
                Err(e) => {
                    let _ = send_error_json(&mut stream, 500, "Internal Server Error", &e.to_string()).await;
                }
            }
        }
        ("POST", "/api/item") => {
            if !check_bearer_auth(&req, backend.as_ref()) {
                let _ = send_error_json(&mut stream, 401, "Unauthorized", "Authentication required").await;
                return;
            }
            let Some(kind) = req.query.get("kind").and_then(|k| SyncKind::parse(k)) else {
                let _ = send_error_json(&mut stream, 400, "Bad Request", "Missing or invalid 'kind'").await;
                return;
            };
            let Some(item_id) = req.query.get("id").filter(|s| !s.trim().is_empty()).cloned() else {
                let _ = send_error_json(&mut stream, 400, "Bad Request", "Missing 'id'").await;
                return;
            };
            let force = req
                .query
                .get("force")
                .map(|s| s == "1" || s.eq_ignore_ascii_case("true"))
                .unwrap_or(false);
            let Some(content_length) = req
                .headers
                .get("content-length")
                .and_then(|s| s.parse::<u64>().ok())
            else {
                let _ = send_error_json(&mut stream, 411, "Length Required", "Missing Content-Length").await;
                return;
            };
            let expected_sha = req
                .headers
                .get("x-unburger-sha256")
                .map(|s| s.trim().to_ascii_lowercase())
                .unwrap_or_default();
            if expected_sha.len() != 64 {
                let _ = send_error_json(
                    &mut stream,
                    400,
                    "Bad Request",
                    "Missing or invalid X-Unburger-Sha256 header",
                )
                .await;
                return;
            }
            let last_modified_ms = req
                .headers
                .get("x-unburger-last-modified-ms")
                .and_then(|s| s.parse::<i64>().ok())
                .unwrap_or(0);
            let last_modified = req
                .headers
                .get("x-unburger-last-modified")
                .cloned()
                .unwrap_or_default();
            let game_name = req
                .headers
                .get("x-unburger-game-name")
                .map(|s| percent_decode(s))
                .filter(|s| !s.trim().is_empty())
                .unwrap_or_else(|| item_id.clone());

            let nonce = chrono::Utc::now().timestamp_nanos_opt().unwrap_or(0);
            let tmp_zip = backend
                .staging_dir()
                .join(format!("sync_in_{nonce}.zip"));
            let actual_sha = match stream_body_to_file_with_sha256(
                &mut stream,
                &req.body_prefix,
                content_length,
                &tmp_zip,
            )
            .await
            {
                Ok(sha) => sha,
                Err(e) => {
                    let _ = tokio::fs::remove_file(&tmp_zip).await;
                    let _ = send_error_json(&mut stream, 400, "Bad Request", &e.to_string()).await;
                    return;
                }
            };

            if !actual_sha.eq_ignore_ascii_case(&expected_sha) {
                let _ = tokio::fs::remove_file(&tmp_zip).await;
                let _ = send_error_json(
                    &mut stream,
                    400,
                    "Bad Request",
                    "SHA-256 verification failed on uploaded archive",
                )
                .await;
                return;
            }

            let incoming = IncomingZipRequest {
                kind,
                item_id,
                game_name,
                last_modified,
                last_modified_ms,
                force,
                zip_path: tmp_zip.clone(),
                zip_sha256: actual_sha,
            };
            match backend.receive_incoming_zip(incoming).await {
                Ok(result) => {
                    let _ = tokio::fs::remove_file(&tmp_zip).await;
                    let (status, reason) = if result.conflict.is_some() {
                        (409, "Conflict")
                    } else {
                        (200, "OK")
                    };
                    if let Ok(bytes) = serde_json::to_vec(&result) {
                        let _ = send_json_response(&mut stream, status, reason, &bytes).await;
                    }
                }
                Err(e) => {
                    let _ = tokio::fs::remove_file(&tmp_zip).await;
                    let _ = send_error_json(&mut stream, 500, "Internal Server Error", &e.to_string()).await;
                }
            }
        }
        _ => {
            let _ = send_error_json(&mut stream, 404, "Not Found", "Unknown sync endpoint").await;
        }
    }
}

/// Bind and spawn the LAN HTTP/1.1 sync server on `bind_port` (fixed port unless 0 for tests).
pub async fn start_sync_server(
    bind_port: u16,
    backend: Arc<dyn SyncServerBackend>,
    mut shutdown_rx: watch::Receiver<bool>,
) -> Result<u16> {
    let listener = TcpListener::bind(("0.0.0.0", bind_port))
        .await
        .map_err(|e| CoreError::Sync(format!("Cannot bind LAN sync port {bind_port}: {e}")))?;
    let actual_port = listener.local_addr()?.port();

    tokio::spawn(async move {
        loop {
            tokio::select! {
                accepted = listener.accept() => {
                    let Ok((stream, addr)) = accepted else {
                        continue;
                    };
                    let b = backend.clone();
                    tokio::spawn(async move {
                        handle_connection(stream, addr, b).await;
                    });
                }
                res = shutdown_rx.changed() => {
                    if res.is_err() || *shutdown_rx.borrow() {
                        break;
                    }
                }
            }
        }
    });

    Ok(actual_port)
}
