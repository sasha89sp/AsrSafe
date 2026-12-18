//! Сетевой слой AsrSafe: HTTP/SOCKS5 прокси и изолированный userspace-менеджер AmneziaWG.

pub mod amneziawg;
pub mod awg_noise;
pub mod proxy;

pub use amneziawg::{
    encode_awg_frame, encode_initiation_frame, encode_transport_frame, generate_junk_packets,
    AwgStats, AwgTunnelError, AwgTunnelManager, AwgTunnelState,
};
pub use awg_noise::{accept_initiation, build_initiation, AwgCryptoError, TransportKeys};
pub use proxy::{build_http_client, ProxyConfig, ProxyError, ProxyKind};
