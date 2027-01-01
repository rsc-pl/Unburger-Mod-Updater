use std::collections::HashMap;
use std::net::{IpAddr, Ipv4Addr, SocketAddr, UdpSocket as StdUdpSocket};
use std::sync::{Arc, RwLock};
use std::time::Duration;

use chrono::Utc;
use serde::{Deserialize, Serialize};
use tokio::net::UdpSocket;
use tokio::sync::watch;

use super::protocol::{DeviceIdentity, DiscoveredPeer, SYNC_DISCOVERY_PORT};

const DISCOVERY_MAGIC: &str = "unburger-sync-v1";
const PEER_TTL_MS: i64 = 25_000;

#[derive(Debug, Clone, Serialize, Deserialize)]
struct DiscoveryBeacon {
    magic: String,
    device_id: String,
    name: String,
    os: String,
    port: u16,
}

/// Detect likely local LAN IPv4 addresses without sending external traffic.
pub fn detect_local_lan_ips() -> Vec<String> {
    let mut ips: Vec<String> = Vec::new();
    let probes = ["192.168.1.1:80", "10.0.0.1:80", "172.16.0.1:80", "1.1.1.1:80"];
    for target in probes {
        if let Ok(sock) = StdUdpSocket::bind("0.0.0.0:0")
            && sock.connect(target).is_ok()
            && let Ok(local) = sock.local_addr()
            && let IpAddr::V4(v4) = local.ip()
            && !v4.is_loopback()
            && !v4.is_unspecified()
        {
            let s = v4.to_string();
            if !ips.contains(&s) {
                ips.push(s);
            }
        }
    }
    ips
}

/// Build broadcast targets covering both global broadcast and local /24 subnet broadcast.
fn broadcast_targets(port: u16) -> Vec<SocketAddr> {
    let mut targets = vec![SocketAddr::new(IpAddr::V4(Ipv4Addr::BROADCAST), port)];
    for ip_str in detect_local_lan_ips() {
        if let Ok(v4) = ip_str.parse::<Ipv4Addr>() {
            let [a, b, c, _] = v4.octets();
            let subnet_bcast = Ipv4Addr::new(a, b, c, 255);
            let addr = SocketAddr::new(IpAddr::V4(subnet_bcast), port);
            if !targets.contains(&addr) {
                targets.push(addr);
            }
        }
    }
    targets
}

/// Prune expired peers and return a sorted snapshot of active LAN peers.
pub fn snapshot_discovered_peers(
    peers: &Arc<RwLock<HashMap<String, DiscoveredPeer>>>,
    paired_ids: &[String],
) -> Vec<DiscoveredPeer> {
    let now = Utc::now().timestamp_millis();
    let mut out = Vec::new();
    if let Ok(mut guard) = peers.write() {
        guard.retain(|_, p| now.saturating_sub(p.last_seen_ms) <= PEER_TTL_MS);
        for peer in guard.values_mut() {
            peer.paired = paired_ids.iter().any(|id| id == &peer.device_id);
            out.push(peer.clone());
        }
    }
    out.sort_by(|a, b| a.name.to_lowercase().cmp(&b.name.to_lowercase()));
    out
}

/// Spawn background UDP LAN discovery tasks (periodic beacon + passive listener).
pub fn spawn_lan_discovery(
    identity: Arc<RwLock<DeviceIdentity>>,
    server_port: u16,
    peers: Arc<RwLock<HashMap<String, DiscoveredPeer>>>,
    mut shutdown_rx: watch::Receiver<bool>,
    on_peer_change: Option<Arc<dyn Fn() + Send + Sync>>,
) {
    let id_for_bcast = identity.clone();
    let mut shutdown_bcast = shutdown_rx.clone();

    tokio::spawn(async move {
        let Ok(socket) = UdpSocket::bind("0.0.0.0:0").await else {
            return;
        };
        let _ = socket.set_broadcast(true);

        loop {
            let beacon = {
                let Ok(id) = id_for_bcast.read() else {
                    break;
                };
                DiscoveryBeacon {
                    magic: DISCOVERY_MAGIC.to_string(),
                    device_id: id.device_id.clone(),
                    name: id.name.clone(),
                    os: id.os.clone(),
                    port: server_port,
                }
            };
            if let Ok(payload) = serde_json::to_vec(&beacon) {
                for addr in broadcast_targets(SYNC_DISCOVERY_PORT) {
                    let _ = socket.send_to(&payload, addr).await;
                }
            }

            tokio::select! {
                _ = tokio::time::sleep(Duration::from_secs(3)) => {}
                res = shutdown_bcast.changed() => {
                    if res.is_err() || *shutdown_bcast.borrow() {
                        break;
                    }
                }
            }
        }
    });

    tokio::spawn(async move {
        let Ok(socket) = UdpSocket::bind(("0.0.0.0", SYNC_DISCOVERY_PORT)).await else {
            return;
        };
        let mut buf = [0u8; 2048];

        loop {
            tokio::select! {
                recv = socket.recv_from(&mut buf) => {
                    let Ok((len, src_addr)) = recv else {
                        continue;
                    };
                    let Ok(beacon) = serde_json::from_slice::<DiscoveryBeacon>(&buf[..len]) else {
                        continue;
                    };
                    if beacon.magic != DISCOVERY_MAGIC || beacon.device_id.trim().is_empty() || beacon.port == 0 {
                        continue;
                    }
                    let own_id = identity
                        .read()
                        .map(|i| i.device_id.clone())
                        .unwrap_or_default();
                    if beacon.device_id == own_id {
                        continue;
                    }
                    let now = Utc::now().timestamp_millis();
                    let host = src_addr.ip().to_string();
                    let mut changed = false;
                    if let Ok(mut map) = peers.write() {
                        match map.get(&beacon.device_id) {
                            Some(prev)
                                if prev.host == host
                                    && prev.port == beacon.port
                                    && prev.name == beacon.name
                                    && prev.os == beacon.os => {}
                            _ => {
                                changed = true;
                            }
                        }
                        map.insert(
                            beacon.device_id.clone(),
                            DiscoveredPeer {
                                device_id: beacon.device_id,
                                name: beacon.name,
                                os: beacon.os,
                                host,
                                port: beacon.port,
                                last_seen_ms: now,
                                paired: false,
                            },
                        );
                    }
                    if changed
                        && let Some(cb) = on_peer_change.as_ref()
                    {
                        cb();
                    }
                }
                res = shutdown_rx.changed() => {
                    if res.is_err() || *shutdown_rx.borrow() {
                        break;
                    }
                }
            }
        }
    });
}
