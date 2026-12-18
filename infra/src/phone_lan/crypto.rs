//! Криптографический слой Wi-Fi LAN-моста AsrSafe:
//! - одноразовый 6-значный PIN,
//! - эфемерный обмен ключами X25519 (Forward Secrecy),
//! - взаимное подтверждение владения PIN через BLAKE2s (константное сравнение),
//! - потоковый AEAD-канал `ChaCha20-Poly1305` с монотонными счётчиками nonce и `ZeroizeOnDrop`.
//!
//! Использует только уже подключённые в workspace крейты (`x25519-dalek`,
//! `chacha20poly1305`, `blake2`, `rand`, `zeroize`).

use std::io::{self, Read, Write};

use blake2::{Blake2s256, Digest};
use chacha20poly1305::aead::{Aead, KeyInit, Payload};
use chacha20poly1305::{ChaCha20Poly1305, Nonce};
use rand::rngs::OsRng;
use rand::Rng;
use x25519_dalek::{EphemeralSecret, PublicKey};
use zeroize::{Zeroize, ZeroizeOnDrop};

pub const LAN_PROTO_MAGIC: &[u8; 8] = b"ASRLAN01";
pub const MAX_FRAME_BYTES: usize = 1024 * 1024; // 1 МиБ на кадр
pub const STREAM_CHUNK_BYTES: usize = 256 * 1024; // 256 КиБ на чанк передачи

/// Генерирует одноразовый 6-значный цифровой PIN для сопряжения по Wi-Fi LAN.
pub fn generate_pairing_pin() -> String {
    let value: u32 = OsRng.gen_range(0..1_000_000);
    format!("{value:06}")
}

/// Проверяет формат PIN (ровно 6 ASCII-цифр).
pub fn is_valid_pin(pin: &str) -> bool {
    let t = pin.trim();
    t.len() == 6 && t.bytes().all(|b| b.is_ascii_digit())
}

/// Сравнение за константное время для проверки криптографических тегов подтверждения.
pub fn ct_eq(a: &[u8], b: &[u8]) -> bool {
    if a.len() != b.len() {
        return false;
    }
    let mut diff = 0u8;
    for (&x, &y) in a.iter().zip(b.iter()) {
        diff |= x ^ y;
    }
    diff == 0
}

#[derive(Zeroize, ZeroizeOnDrop)]
struct DerivedKeys {
    c2s_key: [u8; 32],
    s2c_key: [u8; 32],
    client_proof: [u8; 32],
    server_proof: [u8; 32],
}

fn derive_session_keys(
    shared: &[u8; 32],
    pin: &str,
    client_pub: &[u8; 32],
    server_pub: &[u8; 32],
) -> DerivedKeys {
    let mut transcript = Blake2s256::new();
    transcript.update(LAN_PROTO_MAGIC);
    transcript.update(shared);
    transcript.update(pin.trim().as_bytes());
    transcript.update(client_pub);
    transcript.update(server_pub);
    let master: [u8; 32] = transcript.finalize().into();

    let kdf = |label: &[u8]| -> [u8; 32] {
        let mut h = Blake2s256::new();
        h.update(master);
        h.update(label);
        h.finalize().into()
    };

    DerivedKeys {
        c2s_key: kdf(b"c2s-key"),
        s2c_key: kdf(b"s2c-key"),
        client_proof: kdf(b"client-proof"),
        server_proof: kdf(b"server-proof"),
    }
}

fn make_nonce(counter: u64) -> Nonce {
    let mut raw = [0u8; 12];
    raw[4..12].copy_from_slice(&counter.to_le_bytes());
    *Nonce::from_slice(&raw)
}

/// Зашифрованный двунаправленный кадровый канал поверх любого `Read + Write` (TCP).
pub struct LanCipherChannel<S> {
    stream: S,
    send_key: [u8; 32],
    recv_key: [u8; 32],
    send_counter: u64,
    recv_counter: u64,
}

impl<S> Drop for LanCipherChannel<S> {
    fn drop(&mut self) {
        self.send_key.zeroize();
        self.recv_key.zeroize();
    }
}

impl<S: Read + Write> LanCipherChannel<S> {
    /// Серверное рукопожатие: X25519 + проверка PIN-тега клиента + ответный тег сервера.
    pub fn accept_server(mut stream: S, pin: &str) -> io::Result<Self> {
        if !is_valid_pin(pin) {
            return Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                "Некорректный PIN",
            ));
        }
        let mut magic = [0u8; 8];
        stream.read_exact(&mut magic)?;
        if &magic != LAN_PROTO_MAGIC {
            return Err(io::Error::new(
                io::ErrorKind::InvalidData,
                "Несовместимый заголовок LAN-протокола AsrSafe",
            ));
        }
        let mut client_pub_bytes = [0u8; 32];
        stream.read_exact(&mut client_pub_bytes)?;

        let server_secret = EphemeralSecret::random_from_rng(OsRng);
        let server_pub = PublicKey::from(&server_secret);
        let server_pub_bytes = *server_pub.as_bytes();
        let shared = server_secret.diffie_hellman(&PublicKey::from(client_pub_bytes));
        let keys =
            derive_session_keys(shared.as_bytes(), pin, &client_pub_bytes, &server_pub_bytes);

        stream.write_all(&server_pub_bytes)?;
        stream.write_all(&keys.server_proof)?;
        stream.flush()?;

        let mut client_proof = [0u8; 32];
        stream.read_exact(&mut client_proof)?;
        if !ct_eq(&client_proof, &keys.client_proof) {
            return Err(io::Error::new(
                io::ErrorKind::PermissionDenied,
                "Неверный 6-значный PIN сопряжения",
            ));
        }

        Ok(Self {
            stream,
            send_key: keys.s2c_key,
            recv_key: keys.c2s_key,
            send_counter: 0,
            recv_counter: 0,
        })
    }

    /// Клиентское рукопожатие: X25519 + проверка тега сервера + отправка PIN-тега клиента.
    pub fn connect_client(mut stream: S, pin: &str) -> io::Result<Self> {
        if !is_valid_pin(pin) {
            return Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                "PIN должен состоять ровно из 6 цифр",
            ));
        }
        let client_secret = EphemeralSecret::random_from_rng(OsRng);
        let client_pub = PublicKey::from(&client_secret);
        let client_pub_bytes = *client_pub.as_bytes();

        stream.write_all(LAN_PROTO_MAGIC)?;
        stream.write_all(&client_pub_bytes)?;
        stream.flush()?;

        let mut server_pub_bytes = [0u8; 32];
        stream.read_exact(&mut server_pub_bytes)?;
        let mut server_proof = [0u8; 32];
        stream.read_exact(&mut server_proof)?;

        let shared = client_secret.diffie_hellman(&PublicKey::from(server_pub_bytes));
        let keys =
            derive_session_keys(shared.as_bytes(), pin, &client_pub_bytes, &server_pub_bytes);
        if !ct_eq(&server_proof, &keys.server_proof) {
            return Err(io::Error::new(
                io::ErrorKind::PermissionDenied,
                "Неверный 6-значный PIN (сервер не подтвердил сопряжение)",
            ));
        }

        stream.write_all(&keys.client_proof)?;
        stream.flush()?;

        Ok(Self {
            stream,
            send_key: keys.c2s_key,
            recv_key: keys.s2c_key,
            send_counter: 0,
            recv_counter: 0,
        })
    }

    /// Шифрует и отправляет один кадр (`len: u32 LE || ChaCha20-Poly1305 ciphertext`).
    pub fn write_frame(&mut self, plaintext: &[u8]) -> io::Result<()> {
        if plaintext.len() > MAX_FRAME_BYTES {
            return Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                "Кадр превышает лимит MAX_FRAME_BYTES",
            ));
        }
        let cipher = ChaCha20Poly1305::new((&self.send_key).into());
        let nonce = make_nonce(self.send_counter);
        let aad = self.send_counter.to_le_bytes();
        let ct = cipher
            .encrypt(
                &nonce,
                Payload {
                    msg: plaintext,
                    aad: &aad,
                },
            )
            .map_err(|_| io::Error::other("Ошибка шифрования LAN-кадра"))?;
        self.send_counter = self
            .send_counter
            .checked_add(1)
            .ok_or_else(|| io::Error::other("Переполнение счётчика кадров"))?;

        let len = ct.len() as u32;
        self.stream.write_all(&len.to_le_bytes())?;
        self.stream.write_all(&ct)?;
        self.stream.flush()
    }

    /// Принимает и расшифровывает один кадр с проверкой тега аутентификации и счётчика.
    pub fn read_frame(&mut self) -> io::Result<Vec<u8>> {
        let mut len_buf = [0u8; 4];
        self.stream.read_exact(&mut len_buf)?;
        let ct_len = u32::from_le_bytes(len_buf) as usize;
        if ct_len == 0 || ct_len > MAX_FRAME_BYTES + 32 {
            return Err(io::Error::new(
                io::ErrorKind::InvalidData,
                "Некорректная длина зашифрованного LAN-кадра",
            ));
        }
        let mut ct = vec![0u8; ct_len];
        self.stream.read_exact(&mut ct)?;

        let cipher = ChaCha20Poly1305::new((&self.recv_key).into());
        let nonce = make_nonce(self.recv_counter);
        let aad = self.recv_counter.to_le_bytes();
        let pt = cipher
            .decrypt(
                &nonce,
                Payload {
                    msg: &ct,
                    aad: &aad,
                },
            )
            .map_err(|_| {
                io::Error::new(
                    io::ErrorKind::InvalidData,
                    "Ошибка аутентификации зашифрованного LAN-кадра",
                )
            })?;
        self.recv_counter = self
            .recv_counter
            .checked_add(1)
            .ok_or_else(|| io::Error::other("Переполнение счётчика приёма"))?;
        Ok(pt)
    }
}
