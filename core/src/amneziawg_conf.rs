//! Парсер и валидатор конфигурации AmneziaWG (`.conf`) с параметрами обфускации
//! `Jc`, `Jmin`, `Jmax`, `S1`, `S2`, `H1–H4`.

use serde::{Deserialize, Serialize};
use thiserror::Error;

#[derive(Debug, Error, PartialEq, Eq)]
pub enum AwgError {
    #[error("Отсутствует обязательное поле: {0}")]
    MissingField(&'static str),
    #[error("Некорректное числовое значение для {field}: {value}")]
    InvalidNumber { field: String, value: String },
    #[error("Некорректный диапазон Jmin/Jmax: Jmin={jmin} > Jmax={jmax}")]
    InvalidJunkRange { jmin: u16, jmax: u16 },
    #[error("Не указана секция [Interface] или [Peer]")]
    MissingSection,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct AmneziaWgConfig {
    pub private_key: String,
    pub address: String,
    pub mtu: u16,
    pub jc: u16,
    pub jmin: u16,
    pub jmax: u16,
    pub s1: u16,
    pub s2: u16,
    pub h1: u32,
    pub h2: u32,
    pub h3: u32,
    pub h4: u32,
    pub peer_public_key: String,
    #[serde(default)]
    pub preshared_key: Option<String>,
    pub endpoint: String,
    pub allowed_ips: String,
}

impl AmneziaWgConfig {
    pub fn parse(raw: &str) -> Result<Self, AwgError> {
        let mut section = "";
        let mut saw_interface = false;
        let mut saw_peer = false;

        let mut private_key = None;
        let mut address = None;
        let mut mtu = 1280u16;
        let mut jc = None;
        let mut jmin = None;
        let mut jmax = None;
        let mut s1 = None;
        let mut s2 = None;
        let mut h1 = None;
        let mut h2 = None;
        let mut h3 = None;
        let mut h4 = None;
        let mut peer_public_key = None;
        let mut preshared_key = None;
        let mut endpoint = None;
        let mut allowed_ips = Some("0.0.0.0/0".to_string());

        for raw_line in raw.lines() {
            let line = raw_line.split('#').next().unwrap_or("").trim();
            if line.is_empty() {
                continue;
            }
            if line.starts_with('[') && line.ends_with(']') {
                section = &line[1..line.len() - 1];
                if section.eq_ignore_ascii_case("Interface") {
                    saw_interface = true;
                } else if section.eq_ignore_ascii_case("Peer") {
                    saw_peer = true;
                }
                continue;
            }
            let Some((k, v)) = line.split_once('=') else {
                continue;
            };
            let key = k.trim();
            let val = v.trim();

            if section.eq_ignore_ascii_case("Interface") {
                match key {
                    "PrivateKey" => private_key = Some(val.to_string()),
                    "Address" => address = Some(val.to_string()),
                    "MTU" => mtu = parse_u16(key, val)?,
                    "Jc" => jc = Some(parse_u16(key, val)?),
                    "Jmin" => jmin = Some(parse_u16(key, val)?),
                    "Jmax" => jmax = Some(parse_u16(key, val)?),
                    "S1" => s1 = Some(parse_u16(key, val)?),
                    "S2" => s2 = Some(parse_u16(key, val)?),
                    "H1" => h1 = Some(parse_u32(key, val)?),
                    "H2" => h2 = Some(parse_u32(key, val)?),
                    "H3" => h3 = Some(parse_u32(key, val)?),
                    "H4" => h4 = Some(parse_u32(key, val)?),
                    _ => {}
                }
            } else if section.eq_ignore_ascii_case("Peer") {
                match key {
                    "PublicKey" => peer_public_key = Some(val.to_string()),
                    "PresharedKey" => {
                        if !val.is_empty() {
                            preshared_key = Some(val.to_string());
                        }
                    }
                    "Endpoint" => endpoint = Some(val.to_string()),
                    "AllowedIPs" => allowed_ips = Some(val.to_string()),
                    _ => {}
                }
            }
        }

        if !saw_interface || !saw_peer {
            return Err(AwgError::MissingSection);
        }

        let jmin_val = jmin.ok_or(AwgError::MissingField("Jmin"))?;
        let jmax_val = jmax.ok_or(AwgError::MissingField("Jmax"))?;
        if jmin_val > jmax_val {
            return Err(AwgError::InvalidJunkRange {
                jmin: jmin_val,
                jmax: jmax_val,
            });
        }

        Ok(Self {
            private_key: private_key.ok_or(AwgError::MissingField("PrivateKey"))?,
            address: address.ok_or(AwgError::MissingField("Address"))?,
            mtu,
            jc: jc.ok_or(AwgError::MissingField("Jc"))?,
            jmin: jmin_val,
            jmax: jmax_val,
            s1: s1.ok_or(AwgError::MissingField("S1"))?,
            s2: s2.ok_or(AwgError::MissingField("S2"))?,
            h1: h1.ok_or(AwgError::MissingField("H1"))?,
            h2: h2.ok_or(AwgError::MissingField("H2"))?,
            h3: h3.ok_or(AwgError::MissingField("H3"))?,
            h4: h4.ok_or(AwgError::MissingField("H4"))?,
            peer_public_key: peer_public_key.ok_or(AwgError::MissingField("Peer.PublicKey"))?,
            preshared_key,
            endpoint: endpoint.ok_or(AwgError::MissingField("Peer.Endpoint"))?,
            allowed_ips: allowed_ips.unwrap_or_else(|| "0.0.0.0/0".to_string()),
        })
    }
}

fn parse_u16(field: &str, value: &str) -> Result<u16, AwgError> {
    value.parse::<u16>().map_err(|_| AwgError::InvalidNumber {
        field: field.to_string(),
        value: value.to_string(),
    })
}

fn parse_u32(field: &str, value: &str) -> Result<u32, AwgError> {
    value.parse::<u32>().map_err(|_| AwgError::InvalidNumber {
        field: field.to_string(),
        value: value.to_string(),
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    const SAMPLE_CONF: &str = "\
[Interface]
PrivateKey = test_private_key_base64=
Address = 10.8.1.2/32
MTU = 1280
Jc = 4
Jmin = 40
Jmax = 70
S1 = 86
S2 = 112
H1 = 10203040
H2 = 20304050
H3 = 30405060
H4 = 40506070

[Peer]
PublicKey = test_peer_pub_base64=
Endpoint = 185.214.10.20:44321
AllowedIPs = 0.0.0.0/0
";

    #[test]
    fn parses_valid_amneziawg_config() {
        let cfg = AmneziaWgConfig::parse(SAMPLE_CONF).expect("valid config");
        assert_eq!(cfg.jc, 4);
        assert_eq!(cfg.jmin, 40);
        assert_eq!(cfg.jmax, 70);
        assert_eq!(cfg.s1, 86);
        assert_eq!(cfg.s2, 112);
        assert_eq!(cfg.h4, 40506070);
        assert_eq!(cfg.endpoint, "185.214.10.20:44321");
    }

    #[test]
    fn rejects_invalid_junk_range() {
        let bad = SAMPLE_CONF.replace("Jmin = 40", "Jmin = 120");
        assert_eq!(
            AmneziaWgConfig::parse(&bad),
            Err(AwgError::InvalidJunkRange {
                jmin: 120,
                jmax: 70
            })
        );
    }
}
