//! Лёгкое обнаружение AsrSafe в локальной Wi-Fi сети по UDP-маяку
//! и строгий парсер ручного ввода адреса `IP:PORT`.

use std::io;
use std::net::{SocketAddr, UdpSocket};
use std::time::{Duration, Instant};

use serde::{Deserialize, Serialize};

pub const LAN_DISCOVERY_PORT: u16 = 45821;
pub const LAN_BEACON_MAGIC: &str = "ASRSAFE_LAN_V1";
const MAX_BEACON_BYTES: usize = 1024;

/// Маяк обнаружения приёмника AsrSafe в локальной сети.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct LanBeacon {
    pub magic: String,
    pub device_id: String,
    pub model: String,
    pub os_name: String,
    pub tcp_port: u16,
}

impl LanBeacon {
    pub fn new(
        device_id: impl Into<String>,
        model: impl Into<String>,
        os_name: impl Into<String>,
        tcp_port: u16,
    ) -> Self {
        Self {
            magic: LAN_BEACON_MAGIC.to_string(),
            device_id: device_id.into(),
            model: model.into(),
            os_name: os_name.into(),
            tcp_port,
        }
    }

    pub fn is_valid(&self) -> bool {
        self.magic == LAN_BEACON_MAGIC
            && self.tcp_port > 0
            && !self.device_id.trim().is_empty()
            && self.device_id.len() <= 128
            && self.model.len() <= 128
    }
}

/// Обнаруженный узел с реальным IP-адресом отправителя.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DiscoveredPeer {
    pub ip: String,
    pub tcp_port: u16,
    pub device_id: String,
    pub model: String,
    pub os_name: String,
}

impl DiscoveredPeer {
    pub fn endpoint(&self) -> String {
        format!("{}:{}", self.ip, self.tcp_port)
    }
}

/// Проверяет и разбирает ручной ввод адреса `IP:PORT` (IPv4 или `[IPv6]:PORT`).
pub fn parse_manual_endpoint(raw: &str) -> Result<SocketAddr, String> {
    let trimmed = raw.trim();
    trimmed
        .parse::<SocketAddr>()
        .map_err(|_| format!("Некорректный адрес LAN: {trimmed} (ожидается например 192.168.1.10:45822)"))
}

/// Отправляет одиночный UDP-маяк (broadcast или на указанный адрес в тестах).
pub fn send_beacon(beacon: &LanBeacon, target: SocketAddr) -> io::Result<()> {
    let socket = UdpSocket::bind("0.0.0.0:0")?;
    let _ = socket.set_broadcast(true);
    let payload = serde_json::to_vec(beacon)
        .map_err(|e| io::Error::new(io::ErrorKind::InvalidData, e))?;
    if payload.len() > MAX_BEACON_BYTES {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            "Размер UDP-маяка превышает лимит",
        ));
    }
    socket.send_to(&payload, target)?;
    Ok(())
}

/// Слушает UDP-маяки обнаружения в течение `timeout`.
pub fn listen_beacons(bind_addr: SocketAddr, timeout: Duration) -> io::Result<Vec<DiscoveredPeer>> {
    let socket = UdpSocket::bind(bind_addr)?;
    socket.set_read_timeout(Some(Duration::from_millis(120)))?;
    let deadline = Instant::now() + timeout;
    let mut buf = [0u8; MAX_BEACON_BYTES];
    let mut peers = Vec::new();
    let mut seen = std::collections::HashSet::new();

    while Instant::now() < deadline {
        match socket.recv_from(&mut buf) {
            Ok((len, src)) => {
                if let Ok(beacon) = serde_json::from_slice::<LanBeacon>(&buf[..len]) {
                    if beacon.is_valid() {
                        let key = (src.ip().to_string(), beacon.tcp_port);
                        if seen.insert(key.clone()) {
                            peers.push(DiscoveredPeer {
                                ip: key.0,
                                tcp_port: key.1,
                                device_id: beacon.device_id,
                                model: beacon.model,
                                os_name: beacon.os_name,
                            });
                        }
                    }
                }
            }
            Err(err)
                if err.kind() == io::ErrorKind::WouldBlock
                    || err.kind() == io::ErrorKind::TimedOut =>
            {
                continue;
            }
            Err(err) => return Err(err),
        }
    }
    Ok(peers)
}
