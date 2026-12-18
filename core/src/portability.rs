//! Гибридные переносимые якоря путей для задач и внутренних каталогов.
//! Позволяют переносить папку AsrSafe (внутри ПК или на другой ПК) без потери задач.

use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub enum PathAnchor {
    Absolute,
    AppRelative,
    UserProfile,
    Documents,
    AppData,
    UsbMarker {
        volume_label: String,
        serial_number: String,
        marker_file: String,
    },
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PortablePath {
    pub anchor: PathAnchor,
    pub relative_path: String,
    pub fallback_display: String,
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct AnchorEnv {
    pub app_dir: String,
    pub user_profile: Option<String>,
    pub documents: Option<String>,
    pub app_data: Option<String>,
    pub usb_mount: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ResolvedPathStatus {
    Resolved(String),
    MissingAnchor { display: String },
}

fn normalize_sep(path: &str) -> String {
    path.replace('\\', "/").trim_end_matches('/').to_string()
}

fn join_path(base: &str, rel: &str) -> String {
    let b = base.trim_end_matches(['/', '\\']);
    let r = rel.trim_start_matches(['/', '\\']);
    if r.is_empty() {
        b.to_string()
    } else if b.is_empty() {
        r.to_string()
    } else if b.contains('\\') {
        format!("{}\\{}", b, r.replace('/', "\\"))
    } else {
        format!("{}/{}", b, r.replace('\\', "/"))
    }
}

impl PortablePath {
    /// Кодирует абсолютный путь в наиболее переносимый якорь относительно `env`.
    pub fn encode(abs_path: &str, env: &AnchorEnv) -> Self {
        let norm = normalize_sep(abs_path);
        let checks = [
            (PathAnchor::Documents, env.documents.as_deref()),
            (PathAnchor::AppData, env.app_data.as_deref()),
            (PathAnchor::UserProfile, env.user_profile.as_deref()),
            (PathAnchor::AppRelative, Some(env.app_dir.as_str())),
        ];

        for (anchor, maybe_base) in checks {
            if let Some(base) = maybe_base {
                let norm_base = normalize_sep(base);
                let norm_lower = norm.to_lowercase();
                let base_lower = norm_base.to_lowercase();
                if !norm_base.is_empty() && norm_lower.starts_with(&base_lower) {
                    let rest = norm[norm_base.len()..].trim_start_matches('/');
                    let display_prefix = match anchor {
                        PathAnchor::Documents => "%DOCUMENTS%",
                        PathAnchor::AppData => "%APPDATA%",
                        PathAnchor::UserProfile => "%USERPROFILE%",
                        PathAnchor::AppRelative => "%APPDIR%",
                        PathAnchor::Absolute | PathAnchor::UsbMarker { .. } => "",
                    };
                    let fallback_display = if rest.is_empty() {
                        display_prefix.to_string()
                    } else {
                        format!("{display_prefix}\\{}", rest.replace('/', "\\"))
                    };
                    return Self {
                        anchor,
                        relative_path: rest.to_string(),
                        fallback_display,
                    };
                }
            }
        }

        Self {
            anchor: PathAnchor::Absolute,
            relative_path: abs_path.to_string(),
            fallback_display: abs_path.to_string(),
        }
    }

    /// Восстанавливает актуальный путь на текущем ПК.
    pub fn resolve(&self, env: &AnchorEnv) -> ResolvedPathStatus {
        match &self.anchor {
            PathAnchor::Absolute => ResolvedPathStatus::Resolved(self.relative_path.clone()),
            PathAnchor::AppRelative => {
                if env.app_dir.is_empty() {
                    ResolvedPathStatus::MissingAnchor {
                        display: self.fallback_display.clone(),
                    }
                } else {
                    ResolvedPathStatus::Resolved(join_path(&env.app_dir, &self.relative_path))
                }
            }
            PathAnchor::UserProfile => match &env.user_profile {
                Some(base) => ResolvedPathStatus::Resolved(join_path(base, &self.relative_path)),
                None => ResolvedPathStatus::MissingAnchor {
                    display: self.fallback_display.clone(),
                },
            },
            PathAnchor::Documents => match &env.documents {
                Some(base) => ResolvedPathStatus::Resolved(join_path(base, &self.relative_path)),
                None => ResolvedPathStatus::MissingAnchor {
                    display: self.fallback_display.clone(),
                },
            },
            PathAnchor::AppData => match &env.app_data {
                Some(base) => ResolvedPathStatus::Resolved(join_path(base, &self.relative_path)),
                None => ResolvedPathStatus::MissingAnchor {
                    display: self.fallback_display.clone(),
                },
            },
            PathAnchor::UsbMarker { .. } => match &env.usb_mount {
                Some(base) => ResolvedPathStatus::Resolved(join_path(base, &self.relative_path)),
                None => ResolvedPathStatus::MissingAnchor {
                    display: self.fallback_display.clone(),
                },
            },
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn encodes_and_relocates_documents_across_pcs() {
        let pc_a = AnchorEnv {
            app_dir: r"D:\Tools\AsrSafe".to_string(),
            user_profile: Some(r"C:\Users\Alice".to_string()),
            documents: Some(r"C:\Users\Alice\Documents".to_string()),
            app_data: Some(r"C:\Users\Alice\AppData\Roaming".to_string()),
            usb_mount: None,
        };
        let encoded = PortablePath::encode(r"C:\Users\Alice\Documents\Work\Notes", &pc_a);
        assert_eq!(encoded.anchor, PathAnchor::Documents);
        assert_eq!(encoded.fallback_display, r"%DOCUMENTS%\Work\Notes");

        let pc_b = AnchorEnv {
            app_dir: r"E:\Portable\AsrSafe".to_string(),
            user_profile: Some(r"C:\Users\Bob".to_string()),
            documents: Some(r"D:\BobDocs".to_string()),
            app_data: None,
            usb_mount: None,
        };
        assert_eq!(
            encoded.resolve(&pc_b),
            ResolvedPathStatus::Resolved(r"D:\BobDocs\Work\Notes".to_string())
        );
    }

    #[test]
    fn encodes_app_relative_and_usb_anchor() {
        let env = AnchorEnv {
            app_dir: "/opt/asrsafe".to_string(),
            user_profile: Some("/home/user".to_string()),
            documents: Some("/home/user/Documents".to_string()),
            app_data: None,
            usb_mount: Some("/media/usb0".to_string()),
        };
        let rel = PortablePath::encode("/opt/asrsafe/Backups/Game", &env);
        assert_eq!(rel.anchor, PathAnchor::AppRelative);

        let moved = AnchorEnv {
            app_dir: "/srv/asrsafe".to_string(),
            ..env.clone()
        };
        assert_eq!(
            rel.resolve(&moved),
            ResolvedPathStatus::Resolved("/srv/asrsafe/Backups/Game".to_string())
        );

        let usb_path = PortablePath {
            anchor: PathAnchor::UsbMarker {
                volume_label: "BACKUP_USB".to_string(),
                serial_number: "4F9A-82C1".to_string(),
                marker_file: ".asrbox_target".to_string(),
            },
            relative_path: "AsrSafe".to_string(),
            fallback_display: "USB(BACKUP_USB):/AsrSafe".to_string(),
        };
        assert_eq!(
            usb_path.resolve(&env),
            ResolvedPathStatus::Resolved("/media/usb0/AsrSafe".to_string())
        );
    }
}
