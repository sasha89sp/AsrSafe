//! Протокольные помощники TeraBox: классификация `errno`, извлечение `jsToken`,
//! сборка `multipart/form-data` для чанков `superfile2` и DTO ответов API.

use serde::Deserialize;

use super::CloudError;

pub const TERABOX_CHUNK_SIZE: usize = 4 * 1024 * 1024;
pub const TERABOX_MAX_FILE_BYTES: u64 = 4 * 1024 * 1024 * 1024;
pub const TERABOX_DEFAULT_HOST: &str = "www.terabox.com";
pub const USER_AGENT: &str =
    "Mozilla/5.0 (Windows NT 10.0; Win64; x64) AppleWebKit/537.36 (KHTML, like Gecko) Chrome/126.0.0.0 Safari/537.36";

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum TeraBoxErrno {
    SessionExpired,
    JsTokenInvalid,
    AlreadyExists,
    RateLimited,
    Other(i32),
}

pub fn classify_errno(errno: i32) -> TeraBoxErrno {
    match errno {
        -6 => TeraBoxErrno::SessionExpired,
        111 => TeraBoxErrno::JsTokenInvalid,
        -8 => TeraBoxErrno::AlreadyExists,
        9013 | 9019 => TeraBoxErrno::RateLimited,
        other => TeraBoxErrno::Other(other),
    }
}

pub fn map_errno_to_error(errno: i32, context: &str) -> CloudError {
    match classify_errno(errno) {
        TeraBoxErrno::SessionExpired => CloudError::Auth {
            code: errno,
            message: "Истекла сессия TeraBox (cookie ndus). Обновите ndus в настройках."
                .to_string(),
        },
        TeraBoxErrno::JsTokenInvalid => CloudError::Auth {
            code: errno,
            message: format!("Устарел jsToken ({context}) — требуется обновление токена"),
        },
        TeraBoxErrno::AlreadyExists => CloudError::Api {
            status: 409,
            message: format!("Файл или папка уже существует ({context})"),
        },
        TeraBoxErrno::RateLimited => CloudError::Api {
            status: 429,
            message: format!("Лимит частоты запросов TeraBox ({context}, errno={errno}) — пауза"),
        },
        TeraBoxErrno::Other(code) => CloudError::Api {
            status: 500,
            message: format!("Ошибка TeraBox ({context}, errno={code})"),
        },
    }
}

/// Очищает и нормализует значение cookie ndus для TeraBox:
/// удаляет префикс "ndus=", кавычки, пробелы и извлекает ndus из полной строки Cookie.
pub fn sanitize_ndus_cookie(raw: &str) -> String {
    let mut s = raw.trim();
    if let Some(stripped) = s.strip_prefix("ndus=") {
        s = stripped.trim();
    }
    if s.contains(';') {
        for part in s.split(';') {
            let p = part.trim();
            if let Some(val) = p.strip_prefix("ndus=") {
                s = val.trim();
                break;
            }
        }
    }
    s.trim_matches('"').trim_matches('\'').trim().to_string()
}

/// Извлекает `jsToken` из HTML-страницы `/main` TeraBox.
pub fn extract_js_token(html: &str) -> Option<String> {
    let markers = [
        ("fn%28%22", "%22%29"),
        ("fn(\"", "\")"),
        ("fn('", "')"),
        ("\"jsToken\":\"", "\""),
        ("'jsToken':'", "'"),
        ("jsToken = '", "'"),
        ("jsToken = \"", "\""),
        ("jsToken=\"", "\""),
        ("jsToken='", "'"),
    ];
    for (start_pat, end_pat) in markers {
        if let Some(idx) = html.find(start_pat) {
            let tail = &html[idx + start_pat.len()..];
            if let Some(end) = tail.find(end_pat) {
                let candidate = tail[..end].trim();
                if candidate.len() >= 16 {
                    return Some(candidate.to_string());
                }
            }
        }
    }
    None
}

pub fn build_multipart_chunk(boundary: &str, data: &[u8]) -> Vec<u8> {
    let mut out = Vec::with_capacity(data.len() + 256);
    out.extend_from_slice(format!("--{boundary}\r\n").as_bytes());
    out.extend_from_slice(
        b"Content-Disposition: form-data; name=\"file\"; filename=\"blob\"\r\nContent-Type: application/octet-stream\r\n\r\n",
    );
    out.extend_from_slice(data);
    out.extend_from_slice(format!("\r\n--{boundary}--\r\n").as_bytes());
    out
}

#[derive(Deserialize)]
pub struct QuotaResp {
    #[serde(default)]
    pub errno: i32,
    #[serde(default)]
    pub total: u64,
    #[serde(default)]
    pub used: u64,
}

#[derive(Deserialize)]
pub struct ListEntry {
    pub server_filename: String,
    pub path: String,
    #[serde(default)]
    pub isdir: u8,
    #[serde(default)]
    pub size: u64,
}

#[derive(Deserialize)]
pub struct ListResp {
    #[serde(default)]
    pub errno: i32,
    #[serde(default)]
    pub list: Vec<ListEntry>,
}

#[derive(Deserialize)]
pub struct GenericErrnoResp {
    #[serde(default)]
    pub errno: i32,
    #[serde(default)]
    pub return_type: i32,
    #[serde(default)]
    pub uploadid: String,
    #[serde(default)]
    pub host: String,
    #[serde(default)]
    pub server: Vec<String>,
    #[serde(default)]
    pub errmsg: String,
}

#[derive(Deserialize)]
pub struct FileMetaItem {
    #[serde(default)]
    pub dlink: String,
}

#[derive(Deserialize)]
pub struct FileMetasResp {
    #[serde(default)]
    pub errno: i32,
    #[serde(default)]
    pub info: Vec<FileMetaItem>,
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn extracts_jstoken_and_classifies_errnos() {
        let html = r#"<script>window.yunData = {}; eval(decodeURIComponent("fn%28%22ABCDEF1234567890XYZ%22%29"));</script>"#;
        assert_eq!(
            extract_js_token(html).as_deref(),
            Some("ABCDEF1234567890XYZ")
        );
        assert_eq!(classify_errno(-6), TeraBoxErrno::SessionExpired);
        assert_eq!(classify_errno(111), TeraBoxErrno::JsTokenInvalid);
        assert_eq!(classify_errno(-8), TeraBoxErrno::AlreadyExists);
        assert_eq!(classify_errno(9013), TeraBoxErrno::RateLimited);
        assert_eq!(classify_errno(9019), TeraBoxErrno::RateLimited);
    }
}
