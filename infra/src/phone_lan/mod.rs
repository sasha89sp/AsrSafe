//! Wi-Fi LAN-мост `AsrSafe Android → AsrSafe Windows`:
//! - обнаружение по UDP-маяку (`discovery.rs`) или ручной ввод `IP:PORT`,
//! - зашифрованный канал `X25519 + одноразовый 6-значный PIN + ChaCha20-Poly1305` (`crypto.rs`),
//! - потоковая передача с докачкой по байтовому смещению `.part` и проверкой `SHA-256`.
//!
//! Без новых зависимостей Cargo (ADR-019).

pub mod crypto;
pub mod discovery;

use std::fs::{self, File, OpenOptions};
use std::io::{self, Read, Seek, SeekFrom, Write};
use std::net::{SocketAddr, TcpListener, TcpStream};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use std::thread;
use std::time::Duration;

use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};

use asrsafe_core::{BackupSource, SourceEntry};

pub use crypto::{generate_pairing_pin, is_valid_pin, LanCipherChannel, STREAM_CHUNK_BYTES};
pub use discovery::{
    listen_beacons, parse_manual_endpoint, send_beacon, DiscoveredPeer, LanBeacon,
    LAN_DISCOVERY_PORT,
};

const TAG_DATA: u8 = 0x01;
const TAG_EOF: u8 = 0x02;

#[derive(Debug, Clone, Serialize, Deserialize)]
enum LanRequest {
    OfferFile {
        relative_path: String,
        size_bytes: u64,
        mtime_unix: i64,
        sha256: String,
    },
    Finish,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
enum LanResponse {
    ResumeOffset { offset_bytes: u64 },
    AlreadyVerified,
    Verified,
    Error { message: String },
}

/// Итог приёма файлов сервером.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct LanTransferSummary {
    pub files_received: usize,
    pub files_already_present: usize,
    pub bytes_transferred: u64,
}

/// Проверяет безопасность относительного пути (защита от Path Traversal и дисков Windows).
pub fn is_safe_lan_rel_path(rel: &str) -> bool {
    let norm = rel.replace('\\', "/");
    if norm.is_empty() || norm.starts_with('/') || norm.len() > 1024 || norm.contains(':') {
        return false;
    }
    if norm.chars().any(|c| c == '\0' || c == '\n' || c == '\r') {
        return false;
    }
    norm.split('/')
        .all(|seg| !seg.is_empty() && seg != "." && seg != "..")
}

fn sha256_file_hex(path: &Path) -> io::Result<String> {
    let mut file = File::open(path)?;
    let mut hasher = Sha256::new();
    let mut buf = [0u8; 64 * 1024];
    loop {
        let n = file.read(&mut buf)?;
        if n == 0 {
            break;
        }
        hasher.update(&buf[..n]);
    }
    Ok(hex::encode(hasher.finalize()))
}

fn send_json<T: Serialize, S: Read + Write>(
    ch: &mut LanCipherChannel<S>,
    msg: &T,
) -> io::Result<()> {
    let bytes = serde_json::to_vec(msg).map_err(|e| io::Error::new(io::ErrorKind::InvalidData, e))?;
    ch.write_frame(&bytes)
}

fn recv_json<T: for<'de> Deserialize<'de>, S: Read + Write>(
    ch: &mut LanCipherChannel<S>,
) -> io::Result<T> {
    let bytes = ch.read_frame()?;
    serde_json::from_slice(&bytes).map_err(|e| io::Error::new(io::ErrorKind::InvalidData, e))
}

fn handle_receiver_session<S: Read + Write>(
    stream: S,
    pin: &str,
    dest_root: &Path,
) -> io::Result<LanTransferSummary> {
    let mut ch = LanCipherChannel::accept_server(stream, pin)?;
    let mut summary = LanTransferSummary::default();

    loop {
        match recv_json::<LanRequest, _>(&mut ch)? {
            LanRequest::Finish => return Ok(summary),
            LanRequest::OfferFile {
                relative_path,
                size_bytes,
                mtime_unix: _,
                sha256,
            } => {
                if !is_safe_lan_rel_path(&relative_path) {
                    send_json(
                        &mut ch,
                        &LanResponse::Error {
                            message: format!("Небезопасный путь: {relative_path}"),
                        },
                    )?;
                    continue;
                }
                let final_path = dest_root.join(relative_path.replace('\\', "/"));
                let part_path = PathBuf::from(format!("{}.part", final_path.display()));
                if let Some(parent) = final_path.parent() {
                    fs::create_dir_all(parent)?;
                }

                // Если файл уже лежит на диске и SHA-256 совпадает — пропускаем повторную передачу
                if final_path.is_file() {
                    if let Ok(existing_sha) = sha256_file_hex(&final_path) {
                        if existing_sha.eq_ignore_ascii_case(&sha256) {
                            summary.files_already_present += 1;
                            send_json(&mut ch, &LanResponse::AlreadyVerified)?;
                            continue;
                        }
                    }
                }

                let existing_part_len = fs::metadata(&part_path)
                    .map(|m| m.len())
                    .unwrap_or(0);
                let resume_offset = if existing_part_len <= size_bytes {
                    existing_part_len
                } else {
                    let _ = fs::remove_file(&part_path);
                    0
                };
                send_json(
                    &mut ch,
                    &LanResponse::ResumeOffset {
                        offset_bytes: resume_offset,
                    },
                )?;

                let mut part_file = OpenOptions::new()
                    .create(true)
                    .write(true)
                    .truncate(resume_offset == 0)
                    .open(&part_path)?;
                part_file.seek(SeekFrom::Start(resume_offset))?;
                let mut written_this_session = 0u64;

                loop {
                    let frame = ch.read_frame()?;
                    let Some((&tag, body)) = frame.split_first() else {
                        return Err(io::Error::new(
                            io::ErrorKind::InvalidData,
                            "Пустой кадр данных",
                        ));
                    };
                    if tag == TAG_DATA {
                        part_file.write_all(body)?;
                        written_this_session += body.len() as u64;
                    } else if tag == TAG_EOF {
                        break;
                    } else {
                        return Err(io::Error::new(
                            io::ErrorKind::InvalidData,
                            "Неизвестный тег кадра",
                        ));
                    }
                }
                part_file.flush()?;
                let _ = part_file.sync_all();
                drop(part_file);

                let actual_sha = sha256_file_hex(&part_path)?;
                if !actual_sha.eq_ignore_ascii_case(&sha256) {
                    let _ = fs::remove_file(&part_path);
                    send_json(
                        &mut ch,
                        &LanResponse::Error {
                            message: "Контрольная сумма SHA-256 не совпала — временный файл удалён"
                                .to_string(),
                        },
                    )?;
                    continue;
                }
                fs::rename(&part_path, &final_path)?;
                summary.files_received += 1;
                summary.bytes_transferred += written_this_session;
                send_json(&mut ch, &LanResponse::Verified)?;
            }
        }
    }
}

/// Запущенный приёмник Wi-Fi LAN с одноразовым 6-значным PIN.
pub struct LanReceiverHandle {
    pub local_addr: SocketAddr,
    pub pin: String,
    stop: Arc<AtomicBool>,
    join: Option<thread::JoinHandle<io::Result<LanTransferSummary>>>,
}

impl LanReceiverHandle {
    /// Запускает односессионный (или многосессионный до `stop`) приёмник в фоновом потоке.
    pub fn spawn_single_session(
        bind_addr: SocketAddr,
        dest_root: PathBuf,
        pin: String,
    ) -> io::Result<Self> {
        let listener = TcpListener::bind(bind_addr)?;
        listener.set_nonblocking(true)?;
        let local_addr = listener.local_addr()?;
        let stop = Arc::new(AtomicBool::new(false));
        let stop_bg = Arc::clone(&stop);
        let pin_bg = pin.clone();

        let join = thread::spawn(move || -> io::Result<LanTransferSummary> {
            fs::create_dir_all(&dest_root)?;
            while !stop_bg.load(Ordering::SeqCst) {
                match listener.accept() {
                    Ok((stream, _peer)) => {
                        let _ = stream.set_nonblocking(false);
                        let _ = stream.set_read_timeout(Some(Duration::from_secs(60)));
                        let _ = stream.set_write_timeout(Some(Duration::from_secs(60)));
                        return handle_receiver_session(stream, &pin_bg, &dest_root);
                    }
                    Err(err) if err.kind() == io::ErrorKind::WouldBlock => {
                        thread::sleep(Duration::from_millis(50));
                    }
                    Err(err) => return Err(err),
                }
            }
            Ok(LanTransferSummary::default())
        });

        Ok(Self {
            local_addr,
            pin,
            stop,
            join: Some(join),
        })
    }

    pub fn stop(&mut self) {
        self.stop.store(true, Ordering::SeqCst);
    }

    pub fn wait_result(mut self) -> io::Result<LanTransferSummary> {
        match self.join.take() {
            Some(h) => h
                .join()
                .map_err(|_| io::Error::other("Поток LAN-сервера завершился паникой"))?,
            None => Ok(LanTransferSummary::default()),
        }
    }
}

impl Drop for LanReceiverHandle {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::SeqCst);
    }
}

/// Отправляет файлы из любого read-only `BackupSource` на приёмник Windows/PC по Wi-Fi LAN
/// с шифрованием, докачкой и проверкой SHA-256.
pub fn send_source_over_lan(
    addr: SocketAddr,
    pin: &str,
    source: &dyn BackupSource,
    entries: &[SourceEntry],
) -> io::Result<LanTransferSummary> {
    let stream = TcpStream::connect_timeout(&addr, Duration::from_secs(10))?;
    let _ = stream.set_read_timeout(Some(Duration::from_secs(60)));
    let _ = stream.set_write_timeout(Some(Duration::from_secs(60)));
    let mut ch = LanCipherChannel::connect_client(stream, pin)?;
    let mut summary = LanTransferSummary::default();

    for entry in entries {
        if entry.is_dir {
            continue;
        }
        let norm = entry.relative_path.replace('\\', "/");
        if !is_safe_lan_rel_path(&norm) {
            continue;
        }

        // Вычисляем SHA-256 по первому проходу чтения (строго read-only)
        let mut reader = source
            .open_read(&norm)
            .map_err(|e| io::Error::other(e.to_string()))?;
        let mut hasher = Sha256::new();
        let mut buf = vec![0u8; 64 * 1024];
        let mut exact_len = 0u64;
        loop {
            let n = reader.read(&mut buf)?;
            if n == 0 {
                break;
            }
            hasher.update(&buf[..n]);
            exact_len += n as u64;
        }
        let sha256 = hex::encode(hasher.finalize());
        drop(reader);

        send_json(
            &mut ch,
            &LanRequest::OfferFile {
                relative_path: norm.clone(),
                size_bytes: exact_len,
                mtime_unix: entry.mtime_unix,
                sha256,
            },
        )?;

        match recv_json::<LanResponse, _>(&mut ch)? {
            LanResponse::AlreadyVerified => {
                summary.files_already_present += 1;
                continue;
            }
            LanResponse::Error { message } => {
                return Err(io::Error::other(message));
            }
            LanResponse::Verified => {
                summary.files_received += 1;
                continue;
            }
            LanResponse::ResumeOffset { offset_bytes } => {
                let mut reader = source
                    .open_read(&norm)
                    .map_err(|e| io::Error::other(e.to_string()))?;
                // Пропускаем уже принятые байты при докачке .part
                let mut remaining = offset_bytes;
                let mut skip_buf = vec![0u8; 64 * 1024];
                while remaining > 0 {
                    let take = skip_buf.len().min(remaining as usize);
                    let n = reader.read(&mut skip_buf[..take])?;
                    if n == 0 {
                        break;
                    }
                    remaining -= n as u64;
                }

                let mut chunk = vec![0u8; STREAM_CHUNK_BYTES + 1];
                chunk[0] = TAG_DATA;
                loop {
                    let n = reader.read(&mut chunk[1..])?;
                    if n == 0 {
                        break;
                    }
                    ch.write_frame(&chunk[..=n])?;
                    summary.bytes_transferred += n as u64;
                }
                ch.write_frame(&[TAG_EOF])?;

                match recv_json::<LanResponse, _>(&mut ch)? {
                    LanResponse::Verified => summary.files_received += 1,
                    LanResponse::Error { message } => return Err(io::Error::other(message)),
                    other => {
                        return Err(io::Error::new(
                            io::ErrorKind::InvalidData,
                            format!("Неожиданный ответ LAN-сервера: {other:?}"),
                        ));
                    }
                }
            }
        }
    }

    send_json(&mut ch, &LanRequest::Finish)?;
    Ok(summary)
}

#[cfg(test)]
mod tests {
    use super::*;
    use asrsafe_core::{MemoryBackupSource, PhoneCategory, PhoneTransportKind};

    #[test]
    fn lan_pin_handshake_rejects_wrong_pin() {
        let dest = std::env::temp_dir().join(format!("asrsafe_lan_bad_{}", uuid::Uuid::new_v4()));
        let srv = LanReceiverHandle::spawn_single_session(
            "127.0.0.1:0".parse().expect("addr"),
            dest.clone(),
            "123456".to_string(),
        )
        .expect("spawn");
        let addr = srv.local_addr;

        let src = MemoryBackupSource::new("android-1", PhoneTransportKind::LanWifi, false);
        let err = send_source_over_lan(addr, "999999", &src, &[]).expect_err("must reject bad pin");
        assert_eq!(err.kind(), io::ErrorKind::PermissionDenied);
        let _ = srv.wait_result();
        let _ = fs::remove_dir_all(&dest);
    }

    #[test]
    fn lan_transfers_streams_resumes_and_verifies_sha256_on_loopback() {
        let dest = std::env::temp_dir().join(format!("asrsafe_lan_ok_{}", uuid::Uuid::new_v4()));
        fs::create_dir_all(dest.join("DCIM")).expect("mkdir");
        let payload = vec![b'Z'; 400_000];
        // Имитируем оборванную передачу: первые 120 000 байт уже в .part
        fs::write(dest.join("DCIM/big.bin.part"), &payload[..120_000]).expect("seed part");

        let pin = generate_pairing_pin();
        let srv = LanReceiverHandle::spawn_single_session(
            "127.0.0.1:0".parse().expect("addr"),
            dest.clone(),
            pin.clone(),
        )
        .expect("spawn");
        let addr = srv.local_addr;

        let mut src = MemoryBackupSource::new("android-1", PhoneTransportKind::LanWifi, false);
        src.insert_file(
            "DCIM/big.bin",
            payload.clone(),
            1700000000,
            Some(PhoneCategory::PhotosVideo),
        );
        let entries = src.list_entries().expect("entries");

        let tx_sum = send_source_over_lan(addr, &pin, &src, &entries).expect("send");
        let rx_sum = srv.wait_result().expect("recv");
        assert_eq!(tx_sum.files_received, 1);
        assert_eq!(rx_sum.files_received, 1);
        assert_eq!(rx_sum.bytes_transferred, (payload.len() - 120_000) as u64);
        assert_eq!(fs::read(dest.join("DCIM/big.bin")).expect("read"), payload);
        assert!(!dest.join("DCIM/big.bin.part").exists());

        let _ = fs::remove_dir_all(&dest);
    }

    #[test]
    fn udp_beacon_roundtrip_on_loopback() {
        let probe = std::net::UdpSocket::bind("127.0.0.1:0").expect("bind");
        let target = probe.local_addr().expect("addr");
        drop(probe);

        let rx = thread::spawn(move || listen_beacons(target, Duration::from_millis(600)));
        thread::sleep(Duration::from_millis(80));
        let beacon = LanBeacon::new("win-pc", "Desktop", "Windows", 45822);
        send_beacon(&beacon, target).expect("send beacon");
        let peers = rx.join().expect("join").expect("listen");
        assert_eq!(peers.len(), 1);
        assert_eq!(peers[0].endpoint(), "127.0.0.1:45822");
    }
}
