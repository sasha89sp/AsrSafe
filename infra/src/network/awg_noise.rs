//! Настоящая криптографическая реализация рукопожатия AmneziaWG / WireGuard
//! `Noise_IKpsk2_25519_ChaChaPoly_BLAKE2s` и шифрования транспортных пакетов.
//!
//! Использует аудируемые примитивы RustCrypto:
//! - `x25519-dalek` (Curve25519 ECDH)
//! - `chacha20poly1305` (AEAD ChaCha20-Poly1305)
//! - `blake2` (BLAKE2s-256 / keyed BLAKE2s-128 MAC1)
//!
//! Соответствует спецификации WireGuard v1:
//! - `CONSTRUCTION = "Noise_IKpsk2_25519_ChaChaPoly_BLAKE2s"`
//! - `IDENTIFIER   = "WireGuard v1 zx2c4 Jason@zx2c4.com"`
//! - Обфускация заголовков `H1–H4` и префикс-паддинг `S1`/`S2` применяются поверх
//!   аутентифицированных кадров на уровне `amneziawg.rs`.

use std::time::{SystemTime, UNIX_EPOCH};

use base64::Engine as _;
use blake2::digest::consts::U16;
use blake2::digest::{FixedOutput, KeyInit as MacKeyInit, Update};
use blake2::{Blake2s256, Blake2sMac, Digest};
use chacha20poly1305::aead::{Aead, Payload};
use chacha20poly1305::{ChaCha20Poly1305, KeyInit as AeadKeyInit, Nonce};
use rand::rngs::OsRng;
use thiserror::Error;
use x25519_dalek::{PublicKey, StaticSecret};
use zeroize::{Zeroize, ZeroizeOnDrop};

use asrsafe_core::AmneziaWgConfig;

const CONSTRUCTION: &[u8] = b"Noise_IKpsk2_25519_ChaChaPoly_BLAKE2s";
const IDENTIFIER: &[u8] = b"WireGuard v1 zx2c4 Jason@zx2c4.com";
const LABEL_MAC1: &[u8] = b"mac1----";

pub const WG_INIT_MSG_LEN: usize = 148;
pub const WG_RESP_MSG_LEN: usize = 92;
pub const WG_TRANSPORT_HEADER_LEN: usize = 16;
pub const AEAD_TAG_LEN: usize = 16;

#[derive(Debug, Error)]
pub enum AwgCryptoError {
    #[error("Некорректный base64-ключ ({field}): {reason}")]
    InvalidKey { field: &'static str, reason: String },
    #[error("Некорректная длина пакета: ожидалось {expected}, получено {actual}")]
    InvalidPacketLen { expected: usize, actual: usize },
    #[error("Ошибка проверки MAC1 в кадре рукопожатия")]
    BadMac1,
    #[error("Ошибка AEAD-аутентификации ChaCha20-Poly1305")]
    AeadFailure,
    #[error("Обнаружен повтор (replay) или устаревший счётчик транспортного пакета")]
    ReplayDetected,
}

fn decode_key_32(b64: &str, field: &'static str) -> Result<[u8; 32], AwgCryptoError> {
    let raw = base64::engine::general_purpose::STANDARD
        .decode(b64.trim())
        .map_err(|e| AwgCryptoError::InvalidKey {
            field,
            reason: e.to_string(),
        })?;
    let arr: [u8; 32] = raw.try_into().map_err(|_| AwgCryptoError::InvalidKey {
        field,
        reason: "ключ должен быть ровно 32 байта".to_string(),
    })?;
    Ok(arr)
}

fn blake2s_hash(inputs: &[&[u8]]) -> [u8; 32] {
    let mut h = Blake2s256::new();
    for chunk in inputs {
        Digest::update(&mut h, chunk);
    }
    let out = h.finalize();
    let mut res = [0u8; 32];
    res.copy_from_slice(&out);
    res
}

fn blake2s_mac16(key: &[u8; 32], data: &[u8]) -> [u8; 16] {
    let mut mac = Blake2sMac::<U16>::new_from_slice(key).expect("32-byte key is valid");
    Update::update(&mut mac, data);
    let out = mac.finalize_fixed();
    let mut res = [0u8; 16];
    res.copy_from_slice(&out);
    res
}

fn hmac_blake2s(key: &[u8], data: &[u8]) -> [u8; 32] {
    let mut ipad = [0x36u8; 64];
    let mut opad = [0x5cu8; 64];
    let key_hash;
    let key_bytes: &[u8] = if key.len() > 64 {
        key_hash = blake2s_hash(&[key]);
        &key_hash
    } else {
        key
    };
    for (i, &b) in key_bytes.iter().enumerate() {
        ipad[i] ^= b;
        opad[i] ^= b;
    }
    let inner = blake2s_hash(&[&ipad, data]);
    blake2s_hash(&[&opad, &inner])
}

fn kdf1(key: &[u8; 32], input: &[u8]) -> [u8; 32] {
    let prk = hmac_blake2s(key, input);
    hmac_blake2s(&prk, &[0x01])
}

fn kdf2(key: &[u8; 32], input: &[u8]) -> ([u8; 32], [u8; 32]) {
    let prk = hmac_blake2s(key, input);
    let t1 = hmac_blake2s(&prk, &[0x01]);
    let mut in2 = [0u8; 33];
    in2[..32].copy_from_slice(&t1);
    in2[32] = 0x02;
    let t2 = hmac_blake2s(&prk, &in2);
    (t1, t2)
}

fn kdf3(key: &[u8; 32], input: &[u8]) -> ([u8; 32], [u8; 32], [u8; 32]) {
    let prk = hmac_blake2s(key, input);
    let t1 = hmac_blake2s(&prk, &[0x01]);
    let mut in2 = [0u8; 33];
    in2[..32].copy_from_slice(&t1);
    in2[32] = 0x02;
    let t2 = hmac_blake2s(&prk, &in2);
    let mut in3 = [0u8; 33];
    in3[..32].copy_from_slice(&t2);
    in3[32] = 0x03;
    let t3 = hmac_blake2s(&prk, &in3);
    (t1, t2, t3)
}

fn wg_nonce(counter: u64) -> Nonce {
    let mut n = [0u8; 12];
    n[4..12].copy_from_slice(&counter.to_le_bytes());
    *Nonce::from_slice(&n)
}

fn aead_seal(key: &[u8; 32], counter: u64, aad: &[u8], plaintext: &[u8]) -> Vec<u8> {
    let cipher = ChaCha20Poly1305::new_from_slice(key).expect("32-byte key");
    cipher
        .encrypt(
            &wg_nonce(counter),
            Payload {
                msg: plaintext,
                aad,
            },
        )
        .expect("ChaCha20-Poly1305 encryption cannot fail for valid sizes")
}

fn aead_open(
    key: &[u8; 32],
    counter: u64,
    aad: &[u8],
    ciphertext: &[u8],
) -> Result<Vec<u8>, AwgCryptoError> {
    let cipher = ChaCha20Poly1305::new_from_slice(key).expect("32-byte key");
    cipher
        .decrypt(
            &wg_nonce(counter),
            Payload {
                msg: ciphertext,
                aad,
            },
        )
        .map_err(|_| AwgCryptoError::AeadFailure)
}

fn tai64n_now() -> [u8; 12] {
    let dur = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default();
    let secs = dur.as_secs().wrapping_add(0x4000_0000_0000_0000);
    let nanos = dur.subsec_nanos();
    let mut out = [0u8; 12];
    out[..8].copy_from_slice(&secs.to_be_bytes());
    out[8..12].copy_from_slice(&nanos.to_be_bytes());
    out
}

fn initial_state(peer_pub: &[u8; 32]) -> ([u8; 32], [u8; 32]) {
    let c = blake2s_hash(&[CONSTRUCTION]);
    let h0 = blake2s_hash(&[&c, IDENTIFIER]);
    let h = blake2s_hash(&[&h0, peer_pub]);
    (c, h)
}

fn mac1_key_for_peer(peer_pub: &[u8; 32]) -> [u8; 32] {
    blake2s_hash(&[LABEL_MAC1, peer_pub])
}

/// Симметричные ключи активной зашифрованной сессии AmneziaWG (`ChaCha20-Poly1305`).
#[derive(Zeroize, ZeroizeOnDrop)]
pub struct TransportKeys {
    pub sender_index: u32,
    pub receiver_index: u32,
    send_key: [u8; 32],
    recv_key: [u8; 32],
    send_counter: u64,
    recv_max_counter: Option<u64>,
}

impl TransportKeys {
    /// Шифрует полезную нагрузку: `header_tag(4) || receiver_index(4) || counter(8) || ciphertext+tag`.
    pub fn seal_transport(&mut self, header_tag: u32, plaintext: &[u8]) -> Vec<u8> {
        let counter = self.send_counter;
        self.send_counter = self.send_counter.wrapping_add(1);
        let ct = aead_seal(&self.send_key, counter, &[], plaintext);
        let mut pkt = Vec::with_capacity(WG_TRANSPORT_HEADER_LEN + ct.len());
        pkt.extend_from_slice(&header_tag.to_le_bytes());
        pkt.extend_from_slice(&self.receiver_index.to_le_bytes());
        pkt.extend_from_slice(&counter.to_le_bytes());
        pkt.extend_from_slice(&ct);
        pkt
    }

    /// Проверяет заголовок `H4`, защиту от replay и расшифровывает `ChaCha20-Poly1305`.
    pub fn open_transport(
        &mut self,
        expected_tag: u32,
        packet: &[u8],
    ) -> Result<Vec<u8>, AwgCryptoError> {
        if packet.len() < WG_TRANSPORT_HEADER_LEN + AEAD_TAG_LEN {
            return Err(AwgCryptoError::InvalidPacketLen {
                expected: WG_TRANSPORT_HEADER_LEN + AEAD_TAG_LEN,
                actual: packet.len(),
            });
        }
        let tag = u32::from_le_bytes([packet[0], packet[1], packet[2], packet[3]]);
        let recv_idx = u32::from_le_bytes([packet[4], packet[5], packet[6], packet[7]]);
        if tag != expected_tag || recv_idx != self.sender_index {
            return Err(AwgCryptoError::AeadFailure);
        }
        let counter = u64::from_le_bytes(packet[8..16].try_into().expect("8 bytes"));
        if let Some(max_c) = self.recv_max_counter {
            if counter <= max_c {
                return Err(AwgCryptoError::ReplayDetected);
            }
        }
        let pt = aead_open(&self.recv_key, counter, &[], &packet[16..])?;
        self.recv_max_counter = Some(counter);
        Ok(pt)
    }
}

/// Состояние инициатора между отправкой `MessageInitiation` и приёмом `MessageResponse`.
#[derive(Zeroize, ZeroizeOnDrop)]
pub struct NoiseInitiatorState {
    sender_index: u32,
    chaining_key: [u8; 32],
    hash: [u8; 32],
    #[zeroize(skip)]
    ephemeral_secret: StaticSecret,
    static_secret_bytes: [u8; 32],
    static_public_bytes: [u8; 32],
    psk: [u8; 32],
}

/// Формирует криптографический пакет `MessageInitiation` (148 байт с `header_tag = cfg.h1`).
pub fn build_initiation(
    cfg: &AmneziaWgConfig,
    sender_index: u32,
) -> Result<(Vec<u8>, NoiseInitiatorState), AwgCryptoError> {
    let static_bytes = decode_key_32(&cfg.private_key, "PrivateKey")?;
    let peer_bytes = decode_key_32(&cfg.peer_public_key, "Peer.PublicKey")?;
    let psk = match &cfg.preshared_key {
        Some(p) => decode_key_32(p, "Peer.PresharedKey")?,
        None => [0u8; 32],
    };

    let s_priv = StaticSecret::from(static_bytes);
    let s_pub = PublicKey::from(&s_priv);
    let r_pub = PublicKey::from(peer_bytes);
    let e_priv = StaticSecret::random_from_rng(OsRng);
    let e_pub = PublicKey::from(&e_priv);

    let (mut c, mut h) = initial_state(&peer_bytes);
    h = blake2s_hash(&[&h, e_pub.as_bytes()]);
    c = kdf1(&c, e_pub.as_bytes());

    // es = DH(e_i, s_r)
    let es = e_priv.diffie_hellman(&r_pub);
    let (new_c, k1) = kdf2(&c, es.as_bytes());
    c = new_c;
    let enc_static = aead_seal(&k1, 0, &h, s_pub.as_bytes());
    h = blake2s_hash(&[&h, &enc_static]);

    // ss = DH(s_i, s_r)
    let ss = s_priv.diffie_hellman(&r_pub);
    let (new_c, k2) = kdf2(&c, ss.as_bytes());
    c = new_c;
    let timestamp = tai64n_now();
    let enc_ts = aead_seal(&k2, 0, &h, &timestamp);
    h = blake2s_hash(&[&h, &enc_ts]);

    let mut msg = Vec::with_capacity(WG_INIT_MSG_LEN);
    msg.extend_from_slice(&cfg.h1.to_le_bytes());
    msg.extend_from_slice(&sender_index.to_le_bytes());
    msg.extend_from_slice(e_pub.as_bytes());
    msg.extend_from_slice(&enc_static);
    msg.extend_from_slice(&enc_ts);

    let mac1 = blake2s_mac16(&mac1_key_for_peer(&peer_bytes), &msg);
    msg.extend_from_slice(&mac1);
    msg.extend_from_slice(&[0u8; 16]); // mac2 (zero без cookie)

    debug_assert_eq!(msg.len(), WG_INIT_MSG_LEN);
    let state = NoiseInitiatorState {
        sender_index,
        chaining_key: c,
        hash: h,
        ephemeral_secret: e_priv,
        static_secret_bytes: static_bytes,
        static_public_bytes: *s_pub.as_bytes(),
        psk,
    };
    Ok((msg, state))
}

impl NoiseInitiatorState {
    /// Завершает рукопожатие по ответу респондера (92 байта с `expected_tag = cfg.h2`).
    pub fn consume_response(
        self,
        expected_tag: u32,
        msg: &[u8],
    ) -> Result<TransportKeys, AwgCryptoError> {
        if msg.len() != WG_RESP_MSG_LEN {
            return Err(AwgCryptoError::InvalidPacketLen {
                expected: WG_RESP_MSG_LEN,
                actual: msg.len(),
            });
        }
        let tag = u32::from_le_bytes([msg[0], msg[1], msg[2], msg[3]]);
        let recv_idx = u32::from_le_bytes([msg[4], msg[5], msg[6], msg[7]]);
        let ack_idx = u32::from_le_bytes([msg[8], msg[9], msg[10], msg[11]]);
        if tag != expected_tag || ack_idx != self.sender_index {
            return Err(AwgCryptoError::AeadFailure);
        }
        let key = mac1_key_for_peer(&self.static_public_bytes);
        let expected_mac1 = blake2s_mac16(&key, &msg[..60]);
        if expected_mac1 != msg[60..76] {
            return Err(AwgCryptoError::BadMac1);
        }

        let r_eph_bytes: [u8; 32] = msg[12..44].try_into().expect("32 bytes");
        let r_eph = PublicKey::from(r_eph_bytes);
        let enc_empty = &msg[44..60];

        let mut c = self.chaining_key;
        let mut h = self.hash;
        c = kdf1(&c, r_eph.as_bytes());
        h = blake2s_hash(&[&h, r_eph.as_bytes()]);

        // ee = DH(e_i, e_r)
        let ee = self.ephemeral_secret.diffie_hellman(&r_eph);
        c = kdf1(&c, ee.as_bytes());

        // se = DH(s_i, e_r)
        let s_priv = StaticSecret::from(self.static_secret_bytes);
        let se = s_priv.diffie_hellman(&r_eph);
        c = kdf1(&c, se.as_bytes());

        // psk2
        let (new_c, tau, k) = kdf3(&c, &self.psk);
        c = new_c;
        h = blake2s_hash(&[&h, &tau]);
        let _empty = aead_open(&k, 0, &h, enc_empty)?;

        let (send_key, recv_key) = kdf2(&c, &[]);
        Ok(TransportKeys {
            sender_index: self.sender_index,
            receiver_index: recv_idx,
            send_key,
            recv_key,
            send_counter: 0,
            recv_max_counter: None,
        })
    }
}

/// Сторона респондера (для тестирования полного `Noise_IKpsk2`-обмена на loopback).
pub fn accept_initiation(
    responder_priv_b64: &str,
    expected_initiator_pub_b64: &str,
    psk_b64: Option<&str>,
    init_tag: u32,
    resp_tag: u32,
    resp_sender_index: u32,
    init_msg: &[u8],
) -> Result<(Vec<u8>, TransportKeys), AwgCryptoError> {
    if init_msg.len() != WG_INIT_MSG_LEN {
        return Err(AwgCryptoError::InvalidPacketLen {
            expected: WG_INIT_MSG_LEN,
            actual: init_msg.len(),
        });
    }
    let tag = u32::from_le_bytes([init_msg[0], init_msg[1], init_msg[2], init_msg[3]]);
    if tag != init_tag {
        return Err(AwgCryptoError::AeadFailure);
    }
    let r_priv_bytes = decode_key_32(responder_priv_b64, "Responder.PrivateKey")?;
    let i_expected_pub = decode_key_32(expected_initiator_pub_b64, "Initiator.PublicKey")?;
    let psk = match psk_b64 {
        Some(p) => decode_key_32(p, "PresharedKey")?,
        None => [0u8; 32],
    };

    let r_priv = StaticSecret::from(r_priv_bytes);
    let r_pub = PublicKey::from(&r_priv);
    let expected_mac1 = blake2s_mac16(&mac1_key_for_peer(r_pub.as_bytes()), &init_msg[..116]);
    if expected_mac1 != init_msg[116..132] {
        return Err(AwgCryptoError::BadMac1);
    }

    let i_sender_idx = u32::from_le_bytes([init_msg[4], init_msg[5], init_msg[6], init_msg[7]]);
    let i_eph_bytes: [u8; 32] = init_msg[8..40].try_into().expect("32 bytes");
    let i_eph = PublicKey::from(i_eph_bytes);
    let enc_static = &init_msg[40..88];
    let enc_ts = &init_msg[88..116];

    let (mut c, mut h) = initial_state(r_pub.as_bytes());
    h = blake2s_hash(&[&h, i_eph.as_bytes()]);
    c = kdf1(&c, i_eph.as_bytes());

    let es = r_priv.diffie_hellman(&i_eph);
    let (new_c, k1) = kdf2(&c, es.as_bytes());
    c = new_c;
    let i_pub_bytes = aead_open(&k1, 0, &h, enc_static)?;
    if i_pub_bytes.as_slice() != i_expected_pub {
        return Err(AwgCryptoError::AeadFailure);
    }
    h = blake2s_hash(&[&h, enc_static]);
    let i_pub = PublicKey::from(i_expected_pub);

    let ss = r_priv.diffie_hellman(&i_pub);
    let (new_c, k2) = kdf2(&c, ss.as_bytes());
    c = new_c;
    let _ts = aead_open(&k2, 0, &h, enc_ts)?;
    h = blake2s_hash(&[&h, enc_ts]);

    // Ответ респондера
    let re_priv = StaticSecret::random_from_rng(OsRng);
    let re_pub = PublicKey::from(&re_priv);
    c = kdf1(&c, re_pub.as_bytes());
    h = blake2s_hash(&[&h, re_pub.as_bytes()]);
    c = kdf1(&c, re_priv.diffie_hellman(&i_eph).as_bytes());
    c = kdf1(&c, re_priv.diffie_hellman(&i_pub).as_bytes());
    let (new_c, tau, k3) = kdf3(&c, &psk);
    c = new_c;
    h = blake2s_hash(&[&h, &tau]);
    let enc_empty = aead_seal(&k3, 0, &h, &[]);

    let mut resp = Vec::with_capacity(WG_RESP_MSG_LEN);
    resp.extend_from_slice(&resp_tag.to_le_bytes());
    resp.extend_from_slice(&resp_sender_index.to_le_bytes());
    resp.extend_from_slice(&i_sender_idx.to_le_bytes());
    resp.extend_from_slice(re_pub.as_bytes());
    resp.extend_from_slice(&enc_empty);
    let mac1 = blake2s_mac16(&mac1_key_for_peer(&i_expected_pub), &resp);
    resp.extend_from_slice(&mac1);
    resp.extend_from_slice(&[0u8; 16]);

    debug_assert_eq!(resp.len(), WG_RESP_MSG_LEN);
    let (recv_key, send_key) = kdf2(&c, &[]);
    Ok((
        resp,
        TransportKeys {
            sender_index: resp_sender_index,
            receiver_index: i_sender_idx,
            send_key,
            recv_key,
            send_counter: 0,
            recv_max_counter: None,
        },
    ))
}
