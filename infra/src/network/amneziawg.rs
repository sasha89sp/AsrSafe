//! Изолированный userspace-модуль AmneziaWG (без драйверов ядра и прав администратора).
//!
//! Реализует жизненный цикл UDP-сокета (`tokio::net::UdpSocket`), генерацию junk-пакетов
//! (`Jc`, `Jmin`, `Jmax`), обфускацию заголовков/паддинга (`S1`, `S2`, `H1–H4`) и
//! проверку доступности endpoint с таймаутом.

use std::net::SocketAddr;
use std::sync::Arc;
use std::time::Duration;

use rand::RngCore;
use serde::{Deserialize, Serialize};
use thiserror::Error;
use tokio::net::UdpSocket;
use tokio::sync::RwLock;

use asrsafe_core::AmneziaWgConfig;

use super::awg_noise::{
    build_initiation, AwgCryptoError, TransportKeys, WG_RESP_MSG_LEN,
};

const MAX_JUNK_PACKETS_PER_BURST: usize = 64;
const MAX_PADDING_BYTES: usize = 512;

#[derive(Debug, Error)]
pub enum AwgTunnelError {
    #[error("Ошибка UDP-сокета AmneziaWG: {0}")]
    Io(#[from] std::io::Error),
    #[error("Некорректный адрес endpoint ({endpoint}): {reason}")]
    InvalidEndpoint { endpoint: String, reason: String },
    #[error("Туннель AmneziaWG не подключён")]
    NotConnected,
    #[error("Таймаут ожидания ответа от endpoint AmneziaWG")]
    Timeout,
    #[error("Ошибка криптографии AmneziaWG: {0}")]
    Crypto(#[from] AwgCryptoError),
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, Default)]
pub enum AwgTunnelState {
    #[default]
    Disconnected,
    Connecting,
    Connected,
    Error(String),
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, Default)]
pub struct AwgStats {
    pub junk_packets_sent: u64,
    pub frames_sent: u64,
    pub bytes_sent: u64,
    pub bytes_received: u64,
    pub last_endpoint: Option<String>,
}

/// Генерирует `Jc` случайных junk-пакетов длиной от `Jmin` до `Jmax` байт.
pub fn generate_junk_packets(cfg: &AmneziaWgConfig) -> Vec<Vec<u8>> {
    let mut rng = rand::thread_rng();
    let count = (cfg.jc as usize).min(MAX_JUNK_PACKETS_PER_BURST);
    let min_len = cfg.jmin as usize;
    let max_len = (cfg.jmax as usize).max(min_len);
    let span = max_len.saturating_sub(min_len);

    let mut packets = Vec::with_capacity(count);
    for _ in 0..count {
        let extra = if span == 0 {
            0
        } else {
            (rng.next_u32() as usize) % (span + 1)
        };
        let mut buf = vec![0u8; min_len + extra];
        rng.fill_bytes(&mut buf);
        packets.push(buf);
    }
    packets
}

/// Формирует обфусцированный кадр: случайный паддинг (`padding_len`) + `H`-заголовок (LE) + payload.
pub fn encode_awg_frame(header_tag: u32, padding_len: usize, payload: &[u8]) -> Vec<u8> {
    let pad = padding_len.min(MAX_PADDING_BYTES);
    let mut frame = vec![0u8; pad + 4 + payload.len()];
    if pad > 0 {
        rand::thread_rng().fill_bytes(&mut frame[..pad]);
    }
    frame[pad..pad + 4].copy_from_slice(&header_tag.to_le_bytes());
    frame[pad + 4..].copy_from_slice(payload);
    frame
}

pub fn encode_initiation_frame(cfg: &AmneziaWgConfig, payload: &[u8]) -> Vec<u8> {
    encode_awg_frame(cfg.h1, cfg.s1 as usize, payload)
}

pub fn encode_response_frame(cfg: &AmneziaWgConfig, payload: &[u8]) -> Vec<u8> {
    encode_awg_frame(cfg.h2, cfg.s2 as usize, payload)
}

pub fn encode_transport_frame(cfg: &AmneziaWgConfig, payload: &[u8]) -> Vec<u8> {
    encode_awg_frame(cfg.h4, 0, payload)
}

#[derive(Clone)]
pub struct AwgTunnelManager {
    config: AmneziaWgConfig,
    socket: Arc<RwLock<Option<Arc<UdpSocket>>>>,
    session: Arc<RwLock<Option<TransportKeys>>>,
    state: Arc<RwLock<AwgTunnelState>>,
    stats: Arc<RwLock<AwgStats>>,
}

impl AwgTunnelManager {
    pub fn new(config: AmneziaWgConfig) -> Self {
        Self {
            config,
            socket: Arc::new(RwLock::new(None)),
            session: Arc::new(RwLock::new(None)),
            state: Arc::new(RwLock::new(AwgTunnelState::Disconnected)),
            stats: Arc::new(RwLock::new(AwgStats::default())),
        }
    }

    pub async fn state(&self) -> AwgTunnelState {
        self.state.read().await.clone()
    }

    pub async fn stats(&self) -> AwgStats {
        self.stats.read().await.clone()
    }

    /// Открывает изолированный UDP-сокет, подключает его к `endpoint` и отправляет junk-пачку.
    pub async fn connect(&self) -> Result<SocketAddr, AwgTunnelError> {
        *self.state.write().await = AwgTunnelState::Connecting;
        let endpoint = self.config.endpoint.clone();
        let addr = tokio::net::lookup_host(&endpoint)
            .await
            .map_err(|e| AwgTunnelError::InvalidEndpoint {
                endpoint: endpoint.clone(),
                reason: e.to_string(),
            })?
            .next()
            .ok_or_else(|| AwgTunnelError::InvalidEndpoint {
                endpoint: endpoint.clone(),
                reason: "DNS не вернул IP-адрес".to_string(),
            })?;

        let bind_addr = if addr.is_ipv4() {
            "0.0.0.0:0"
        } else {
            "[::]:0"
        };
        let sock = match UdpSocket::bind(bind_addr).await {
            Ok(s) => s,
            Err(err) => {
                *self.state.write().await = AwgTunnelState::Error(err.to_string());
                return Err(err.into());
            }
        };
        if let Err(err) = sock.connect(addr).await {
            *self.state.write().await = AwgTunnelState::Error(err.to_string());
            return Err(err.into());
        }

        let sock = Arc::new(sock);
        *self.socket.write().await = Some(Arc::clone(&sock));
        *self.state.write().await = AwgTunnelState::Connected;
        self.stats.write().await.last_endpoint = Some(addr.to_string());

        self.send_junk_burst().await?;
        Ok(addr)
    }

    pub async fn send_junk_burst(&self) -> Result<usize, AwgTunnelError> {
        let sock = self
            .socket
            .read()
            .await
            .clone()
            .ok_or(AwgTunnelError::NotConnected)?;
        let packets = generate_junk_packets(&self.config);
        let mut total_bytes = 0u64;
        for pkt in &packets {
            let sent = sock.send(pkt).await?;
            total_bytes += sent as u64;
        }
        let mut st = self.stats.write().await;
        st.junk_packets_sent += packets.len() as u64;
        st.bytes_sent += total_bytes;
        Ok(packets.len())
    }

    /// Отправляет обфусцированный кадр с заголовком `H1` и паддингом `S1`.
    pub async fn send_obfuscated_initiation(&self, payload: &[u8]) -> Result<usize, AwgTunnelError> {
        let sock = self
            .socket
            .read()
            .await
            .clone()
            .ok_or(AwgTunnelError::NotConnected)?;
        let frame = encode_initiation_frame(&self.config, payload);
        let sent = sock.send(&frame).await?;
        let mut st = self.stats.write().await;
        st.frames_sent += 1;
        st.bytes_sent += sent as u64;
        Ok(sent)
    }

    /// Ждёт входящий UDP-пакет с заданным таймаутом (используется для probe/health check).
    pub async fn recv_with_timeout(&self, timeout: Duration) -> Result<Vec<u8>, AwgTunnelError> {
        let sock = self
            .socket
            .read()
            .await
            .clone()
            .ok_or(AwgTunnelError::NotConnected)?;
        let mut buf = vec![0u8; self.config.mtu.max(1280) as usize + MAX_PADDING_BYTES];
        let n = tokio::time::timeout(timeout, sock.recv(&mut buf))
            .await
            .map_err(|_| AwgTunnelError::Timeout)??;
        buf.truncate(n);
        self.stats.write().await.bytes_received += n as u64;
        Ok(buf)
    }

    /// Выполняет полное криптографическое рукопожатие `Noise_IKpsk2` с учётом `S1`/`S2` и `H1`/`H2`.
    pub async fn perform_handshake(&self, timeout: Duration) -> Result<(), AwgTunnelError> {
        let sender_index = rand::random::<u32>().max(1);
        let (wg_init, init_state) = build_initiation(&self.config, sender_index)?;
        let frame = encode_awg_frame(self.config.h1, self.config.s1 as usize, &[]);
        // Для AWG padding S1 идёт прямо перед wg_init (внутри которого уже стоит H1).
        let mut padded_init = Vec::with_capacity(self.config.s1 as usize + wg_init.len());
        let s1 = (self.config.s1 as usize).min(MAX_PADDING_BYTES);
        padded_init.extend_from_slice(&frame[..s1]);
        padded_init.extend_from_slice(&wg_init);

        let sock = self
            .socket
            .read()
            .await
            .clone()
            .ok_or(AwgTunnelError::NotConnected)?;
        let sent = sock.send(&padded_init).await?;
        {
            let mut st = self.stats.write().await;
            st.frames_sent += 1;
            st.bytes_sent += sent as u64;
        }

        let resp_raw = self.recv_with_timeout(timeout).await?;
        let s2 = (self.config.s2 as usize).min(MAX_PADDING_BYTES);
        if resp_raw.len() < s2 + WG_RESP_MSG_LEN {
            return Err(AwgCryptoError::InvalidPacketLen {
                expected: s2 + WG_RESP_MSG_LEN,
                actual: resp_raw.len(),
            }
            .into());
        }
        let wg_resp = &resp_raw[s2..s2 + WG_RESP_MSG_LEN];
        let keys = init_state.consume_response(self.config.h2, wg_resp)?;
        *self.session.write().await = Some(keys);
        *self.state.write().await = AwgTunnelState::Connected;
        Ok(())
    }

    /// Шифрует и отправляет транспортный пакет по активной `Noise_IKpsk2`-сессии.
    pub async fn send_encrypted_transport(&self, plaintext: &[u8]) -> Result<usize, AwgTunnelError> {
        let packet = {
            let mut guard = self.session.write().await;
            let keys = guard.as_mut().ok_or(AwgTunnelError::NotConnected)?;
            keys.seal_transport(self.config.h4, plaintext)
        };
        let sock = self
            .socket
            .read()
            .await
            .clone()
            .ok_or(AwgTunnelError::NotConnected)?;
        let sent = sock.send(&packet).await?;
        let mut st = self.stats.write().await;
        st.frames_sent += 1;
        st.bytes_sent += sent as u64;
        Ok(sent)
    }

    /// Принимает и расшифровывает транспортный пакет `ChaCha20-Poly1305`.
    pub async fn recv_encrypted_transport(
        &self,
        timeout: Duration,
    ) -> Result<Vec<u8>, AwgTunnelError> {
        let raw = self.recv_with_timeout(timeout).await?;
        let mut guard = self.session.write().await;
        let keys = guard.as_mut().ok_or(AwgTunnelError::NotConnected)?;
        Ok(keys.open_transport(self.config.h4, &raw)?)
    }

    pub async fn disconnect(&self) {
        *self.session.write().await = None;
        *self.socket.write().await = None;
        *self.state.write().await = AwgTunnelState::Disconnected;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sample_cfg(endpoint: String) -> AmneziaWgConfig {
        AmneziaWgConfig {
            private_key: "priv".to_string(),
            address: "10.8.0.2/32".to_string(),
            mtu: 1280,
            jc: 4,
            jmin: 20,
            jmax: 50,
            s1: 12,
            s2: 24,
            h1: 101,
            h2: 202,
            h3: 303,
            h4: 404,
            peer_public_key: "pub".to_string(),
            preshared_key: None,
            endpoint,
            allowed_ips: "0.0.0.0/0".to_string(),
        }
    }

    #[test]
    fn generates_junk_and_frames_with_expected_bounds() {
        let cfg = sample_cfg("127.0.0.1:44321".to_string());
        let junk = generate_junk_packets(&cfg);
        assert_eq!(junk.len(), 4);
        for p in &junk {
            assert!((20..=50).contains(&p.len()));
        }

        let init = encode_initiation_frame(&cfg, b"hello");
        assert_eq!(init.len(), 12 + 4 + 5);
        assert_eq!(&init[12..16], &101u32.to_le_bytes());
        assert_eq!(&init[16..], b"hello");

        let resp = encode_response_frame(&cfg, b"ok");
        assert_eq!(resp.len(), 24 + 4 + 2);
        assert_eq!(&resp[24..28], &202u32.to_le_bytes());

        let data = encode_transport_frame(&cfg, b"xyz");
        assert_eq!(&data[0..4], &404u32.to_le_bytes());
    }

    #[tokio::test]
    async fn connects_and_sends_junk_plus_initiation_over_loopback() {
        let server = UdpSocket::bind("127.0.0.1:0").await.expect("bind");
        let server_addr = server.local_addr().expect("addr");
        let mgr = AwgTunnelManager::new(sample_cfg(server_addr.to_string()));

        mgr.connect().await.expect("connect");
        assert_eq!(mgr.state().await, AwgTunnelState::Connected);

        let mut buf = [0u8; 256];
        for _ in 0..4 {
            let (n, _) = tokio::time::timeout(Duration::from_secs(2), server.recv_from(&mut buf))
                .await
                .expect("timeout")
                .expect("recv");
            assert!((20..=50).contains(&n));
        }

        mgr.send_obfuscated_initiation(b"probe").await.expect("send");
        let (n, _) = tokio::time::timeout(Duration::from_secs(2), server.recv_from(&mut buf))
            .await
            .expect("timeout")
            .expect("recv");
        assert_eq!(n, 12 + 4 + 5);
        assert_eq!(&buf[12..16], &101u32.to_le_bytes());

        let st = mgr.stats().await;
        assert_eq!(st.junk_packets_sent, 4);
        assert_eq!(st.frames_sent, 1);

        mgr.disconnect().await;
        assert_eq!(mgr.state().await, AwgTunnelState::Disconnected);
    }

    #[tokio::test]
    async fn performs_full_noise_ikpsk2_handshake_and_encrypted_transport() {
        use base64::Engine as _;
        use x25519_dalek::{PublicKey, StaticSecret};

        let b64 = |b: &[u8]| base64::engine::general_purpose::STANDARD.encode(b);
        let init_priv = StaticSecret::from([11u8; 32]);
        let init_pub = PublicKey::from(&init_priv);
        let resp_priv = StaticSecret::from([22u8; 32]);
        let resp_pub = PublicKey::from(&resp_priv);
        let psk = b64(&[33u8; 32]);

        let server = UdpSocket::bind("127.0.0.1:0").await.expect("bind");
        let server_addr = server.local_addr().expect("addr");
        let mut cfg = sample_cfg(server_addr.to_string());
        cfg.private_key = b64(init_priv.as_bytes());
        cfg.peer_public_key = b64(resp_pub.as_bytes());
        cfg.preshared_key = Some(psk.clone());
        cfg.jc = 0;

        let init_pub_b64 = b64(init_pub.as_bytes());
        let resp_priv_b64 = b64(resp_priv.as_bytes());
        let srv_task = tokio::spawn(async move {
            let mut buf = [0u8; 2048];
            let (n, peer) = server.recv_from(&mut buf).await.expect("recv init");
            let wg_init = &buf[12..n];
            let (resp, mut r_keys) = super::super::awg_noise::accept_initiation(
                &resp_priv_b64,
                &init_pub_b64,
                Some(&psk),
                101,
                202,
                777,
                wg_init,
            )
            .expect("accept init");
            let mut padded = vec![0u8; 24];
            padded.extend_from_slice(&resp);
            server.send_to(&padded, peer).await.expect("send resp");

            let (n2, _) = server.recv_from(&mut buf).await.expect("recv data");
            let pt = r_keys.open_transport(404, &buf[..n2]).expect("open data");
            assert_eq!(pt, b"asrsafe-secret-payload");
            let reply = r_keys.seal_transport(404, b"ack-ok");
            server.send_to(&reply, peer).await.expect("send reply");
        });

        let mgr = AwgTunnelManager::new(cfg);
        mgr.connect().await.expect("connect");
        mgr.perform_handshake(Duration::from_secs(3))
            .await
            .expect("handshake");
        mgr.send_encrypted_transport(b"asrsafe-secret-payload")
            .await
            .expect("send encrypted");
        let reply = mgr
            .recv_encrypted_transport(Duration::from_secs(3))
            .await
            .expect("recv encrypted");
        assert_eq!(reply, b"ack-ok");
        srv_task.await.expect("srv task");
    }
}
