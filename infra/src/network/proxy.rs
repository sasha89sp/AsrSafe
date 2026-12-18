//! Конфигурация и сборка HTTP/SOCKS5-прокси для всех реализаций `CloudTransport`.

use std::time::Duration;

use reqwest::{Client, Proxy};
use serde::{Deserialize, Serialize};
use thiserror::Error;

#[derive(Debug, Error)]
pub enum ProxyError {
    #[error("Не указан адрес прокси-сервера")]
    EmptyHost,
    #[error("Некорректный порт прокси: {0}")]
    InvalidPort(u16),
    #[error("Некорректный URL прокси: {0}")]
    InvalidUrl(String),
    #[error("Не удалось создать HTTP-клиент: {0}")]
    ClientBuild(#[from] reqwest::Error),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
pub enum ProxyKind {
    #[default]
    Direct,
    Http,
    Socks5,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, Default)]
pub struct ProxyConfig {
    pub kind: ProxyKind,
    pub host: String,
    pub port: u16,
    pub username: Option<String>,
    pub password: Option<String>,
    /// Использует удалённый DNS (`socks5h://`) для защиты от DNS-утечек.
    pub remote_dns: bool,
}

impl ProxyConfig {
    pub fn direct() -> Self {
        Self::default()
    }

    pub fn is_enabled(&self) -> bool {
        self.kind != ProxyKind::Direct
    }

    pub fn validate(&self) -> Result<(), ProxyError> {
        if !self.is_enabled() {
            return Ok(());
        }
        if self.host.trim().is_empty() {
            return Err(ProxyError::EmptyHost);
        }
        if self.port == 0 {
            return Err(ProxyError::InvalidPort(self.port));
        }
        Ok(())
    }

    pub fn scheme(&self) -> &'static str {
        match (self.kind, self.remote_dns) {
            (ProxyKind::Http, _) => "http",
            (ProxyKind::Socks5, true) => "socks5h",
            (ProxyKind::Socks5, false) => "socks5",
            (ProxyKind::Direct, _) => "",
        }
    }

    /// Возвращает рабочий URL прокси (с авторизацией, если задана).
    pub fn proxy_url(&self) -> Result<Option<String>, ProxyError> {
        self.validate()?;
        if !self.is_enabled() {
            return Ok(None);
        }
        let host = self.host.trim();
        let scheme = self.scheme();
        let formatted_host = if host.contains(':') && !host.starts_with('[') {
            format!("[{host}]")
        } else {
            host.to_string()
        };
        let auth = match (&self.username, &self.password) {
            (Some(u), Some(p)) if !u.is_empty() => {
                format!("{}:{}@", urlencoding::encode(u), urlencoding::encode(p))
            }
            (Some(u), None) if !u.is_empty() => format!("{}@", urlencoding::encode(u)),
            _ => String::new(),
        };
        Ok(Some(format!(
            "{scheme}://{auth}{formatted_host}:{}",
            self.port
        )))
    }

    /// Безопасное представление прокси для UI и журналов (без пароля).
    pub fn masked_label(&self) -> String {
        if !self.is_enabled() {
            return "Прямое подключение".to_string();
        }
        let scheme = self.scheme();
        let host = self.host.trim();
        match &self.username {
            Some(u) if !u.is_empty() => format!("{scheme}://{u}:***@{host}:{}", self.port),
            _ => format!("{scheme}://{host}:{}", self.port),
        }
    }

    /// Разбирает строку вида `socks5h://user:pass@127.0.0.1:1080` или `http://host:port`.
    pub fn from_url(raw: &str) -> Result<Self, ProxyError> {
        let trimmed = raw.trim();
        if trimmed.is_empty() {
            return Ok(Self::direct());
        }
        let (scheme, rest) = trimmed
            .split_once("://")
            .ok_or_else(|| ProxyError::InvalidUrl(trimmed.to_string()))?;
        let (kind, remote_dns) = match scheme.to_ascii_lowercase().as_str() {
            "http" | "https" => (ProxyKind::Http, false),
            "socks5" => (ProxyKind::Socks5, false),
            "socks5h" => (ProxyKind::Socks5, true),
            _ => return Err(ProxyError::InvalidUrl(trimmed.to_string())),
        };
        let (auth_part, host_port) = match rest.rsplit_once('@') {
            Some((a, hp)) => (Some(a), hp),
            None => (None, rest),
        };
        let host_port = host_port.trim_end_matches('/');
        let (host, port_str) = host_port
            .rsplit_once(':')
            .ok_or_else(|| ProxyError::InvalidUrl(trimmed.to_string()))?;
        let port = port_str
            .parse::<u16>()
            .map_err(|_| ProxyError::InvalidUrl(trimmed.to_string()))?;
        let (username, password) = match auth_part {
            Some(a) => match a.split_once(':') {
                Some((u, p)) => (
                    Some(
                        urlencoding::decode(u)
                            .map(|c| c.into_owned())
                            .unwrap_or_else(|_| u.to_string()),
                    ),
                    Some(
                        urlencoding::decode(p)
                            .map(|c| c.into_owned())
                            .unwrap_or_else(|_| p.to_string()),
                    ),
                ),
                None => (Some(a.to_string()), None),
            },
            None => (None, None),
        };

        let cfg = Self {
            kind,
            host: host.trim_matches(|c| c == '[' || c == ']').to_string(),
            port,
            username,
            password,
            remote_dns,
        };
        cfg.validate()?;
        Ok(cfg)
    }
}

/// Единый билдер `reqwest::Client` с поддержкой `rustls-tls`, таймаутов и HTTP/SOCKS5 прокси.
pub fn build_http_client(
    timeout: Duration,
    user_agent: Option<&str>,
    proxy: Option<&ProxyConfig>,
) -> Result<Client, ProxyError> {
    let mut builder = Client::builder()
        .connect_timeout(Duration::from_secs(15))
        .timeout(timeout);

    if let Some(ua) = user_agent {
        builder = builder.user_agent(ua);
    }

    if let Some(cfg) = proxy {
        if let Some(url) = cfg.proxy_url()? {
            let mut req_proxy = Proxy::all(&url)?;
            if let (Some(user), Some(pass)) = (&cfg.username, &cfg.password) {
                if !user.is_empty() {
                    req_proxy = req_proxy.basic_auth(user, pass);
                }
            }
            builder = builder.proxy(req_proxy);
        }
    }

    Ok(builder.build()?)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn builds_and_masks_socks5h_proxy() {
        let cfg = ProxyConfig::from_url("socks5h://alice:s3cr%40t@127.0.0.1:1080").expect("valid");
        assert_eq!(cfg.kind, ProxyKind::Socks5);
        assert!(cfg.remote_dns);
        assert_eq!(cfg.host, "127.0.0.1");
        assert_eq!(cfg.port, 1080);
        assert_eq!(cfg.password.as_deref(), Some("s3cr@t"));
        assert!(!cfg.masked_label().contains("s3cr"));
        assert_eq!(cfg.masked_label(), "socks5h://alice:***@127.0.0.1:1080");
    }

    #[test]
    fn validates_empty_host_and_builds_http_client() {
        let bad = ProxyConfig {
            kind: ProxyKind::Http,
            host: "   ".to_string(),
            port: 8080,
            ..Default::default()
        };
        assert!(matches!(bad.proxy_url(), Err(ProxyError::EmptyHost)));

        let client = build_http_client(
            Duration::from_secs(30),
            Some("AsrSafe/1.0"),
            Some(&ProxyConfig::direct()),
        );
        assert!(client.is_ok());
    }
}
