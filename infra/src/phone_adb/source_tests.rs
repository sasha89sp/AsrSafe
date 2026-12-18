use std::sync::Arc;

use super::*;
use crate::archiver::pack_streaming_batch_from_source;
use crate::phone_adb::AdbRunner;

struct MockAdbRunner {
    has_root: bool,
    sdk: u32,
    unauthorized: bool,
}

impl AdbRunner for MockAdbRunner {
    fn run(&self, args: &[String]) -> Result<Vec<u8>, BackupSourceError> {
        let joined = args.join(" ");
        if joined == "version" {
            return Ok(b"Android Debug Bridge version 1.0.41\n".to_vec());
        }
        if joined == "devices -l" {
            let state = if self.unauthorized {
                "unauthorized"
            } else {
                "device"
            };
            return Ok(format!(
                "List of devices attached\nMOCK123\t{state} model:Pixel_9_Pro device:komodo\n"
            )
            .into_bytes());
        }
        if self.unauthorized {
            return Err(BackupSourceError::AdbUnauthorized);
        }
        if joined.contains("ro.build.version.sdk") {
            return Ok(format!("{}\n", self.sdk).into_bytes());
        }
        if joined.contains("ro.product.manufacturer") {
            return Ok(b"Google\n".to_vec());
        }
        if joined.contains("ro.product.model") {
            return Ok(b"Pixel 9 Pro\n".to_vec());
        }
        if joined.ends_with(" su -c id") {
            return if self.has_root {
                Ok(b"uid=0(root) gid=0(root)\n".to_vec())
            } else {
                Err(BackupSourceError::RootRequired("no su".to_string()))
            };
        }
        if joined.ends_with(" id") {
            return Ok(b"uid=2000(shell) gid=2000(shell)\n".to_vec());
        }
        if joined.contains("pm list packages -f -3") {
            return Ok(b"package:/data/app/tg/base.apk=org.telegram.messenger\n".to_vec());
        }
        if joined.contains("pm path org.telegram.messenger") {
            return Ok(
                b"package:/data/app/tg/base.apk\npackage:/data/app/tg/split_arm64.apk\n".to_vec(),
            );
        }
        if joined.contains("dumpsys package") {
            return Ok(b"  versionCode=5100 minSdk=23\n  versionName=11.4.2\n".to_vec());
        }
        if joined.contains("stat -c '%s' '/data/app/tg/base.apk'") {
            return Ok(b"14\n".to_vec());
        }
        if joined.contains("stat -c '%s' '/data/app/tg/split_arm64.apk'") {
            return Ok(b"15\n".to_vec());
        }
        if joined.contains("wc -c") {
            return Ok(b"15\n".to_vec());
        }
        if joined.contains("/sdcard/DCIM") {
            return Ok(b"11\t1700000001\t/sdcard/DCIM/photo.jpg\n".to_vec());
        }
        if joined.contains("Android/obb") {
            return Ok(b"org.telegram.messenger\n".to_vec());
        }
        Ok(Vec::new())
    }

    fn spawn_stdout(&self, args: &[String]) -> Result<Box<dyn Read + Send>, BackupSourceError> {
        let joined = args.join(" ");
        if joined.contains("photo.jpg") {
            return Ok(Box::new(Cursor::new(b"jpeg-stream".to_vec())));
        }
        if joined.contains("base.apk") {
            return Ok(Box::new(Cursor::new(b"apk-base-bytes".to_vec())));
        }
        if joined.contains("split_arm64.apk") {
            return Ok(Box::new(Cursor::new(b"apk-split-bytes".to_vec())));
        }
        if joined.contains("tar -cf -") {
            return Ok(Box::new(Cursor::new(b"root-tar-stream".to_vec())));
        }
        Err(BackupSourceError::NotFound(joined))
    }
}

#[test]
fn unauthorized_device_maps_to_clear_error() {
    let client = AdbClient::with_runner(
        Arc::new(MockAdbRunner {
            has_root: false,
            sdk: 34,
            unauthorized: true,
        }),
        "adb",
    );
    let devs = client.list_devices().expect("list");
    let err = client
        .inspect_device(&devs[0])
        .expect_err("must reject unauthorized");
    assert!(matches!(err, BackupSourceError::AdbUnauthorized));
}

#[test]
fn adb_source_enforces_root_guard_and_packs_to_zip64() {
    let client = AdbClient::with_runner(
        Arc::new(MockAdbRunner {
            has_root: false,
            sdk: 34,
            unauthorized: false,
        }),
        "adb",
    );
    let devs = client.list_devices().expect("list");
    let (dev, diag) = client.inspect_device(&devs[0]).expect("inspect");
    assert!(diag.adb_backup_restricted);
    assert!(!dev.has_root);

    let src = AdbBackupSource::open(
        client,
        dev,
        diag,
        AdbSourceOptions {
            include_apks_obb: true,
            allow_root_app_data: true,
            ..Default::default()
        },
    )
    .expect("open");

    let entries = src.list_entries().expect("entries");
    assert!(entries.iter().any(|e| e.relative_path == "DCIM/photo.jpg"));
    assert!(entries
        .iter()
        .any(|e| e.relative_path == EXPORT_PACKAGES_PATH));
    assert!(entries
        .iter()
        .any(|e| e.relative_path.ends_with("split_arm64.apk")));
    // Без Root раздел /data/data не должен попадать в список и обязан вернуть RootRequired
    assert!(!entries
        .iter()
        .any(|e| e.relative_path.starts_with(ROOT_DATA_PREFIX)));
    let root_err = src.open_read("_root/data_data/org.telegram.messenger.tar");
    assert!(matches!(root_err, Err(BackupSourceError::RootRequired(_))));

    let tmp = std::env::temp_dir().join(format!("asrsafe_adb_test_{}.zip", uuid::Uuid::new_v4()));
    let res = pack_streaming_batch_from_source(&src, &entries, &tmp, Some("pw123"), false)
        .expect("pack zip64");
    assert!(res.packed_files.len() >= 4);
    let _ = std::fs::remove_file(&tmp);
}

#[test]
fn adb_source_exposes_root_tar_only_when_root_present() {
    let client = AdbClient::with_runner(
        Arc::new(MockAdbRunner {
            has_root: true,
            sdk: 33,
            unauthorized: false,
        }),
        "adb",
    );
    let devs = client.list_devices().expect("list");
    let (dev, diag) = client.inspect_device(&devs[0]).expect("inspect");
    assert!(dev.has_root);

    let src = AdbBackupSource::open(
        client,
        dev,
        diag,
        AdbSourceOptions {
            allow_root_app_data: true,
            ..Default::default()
        },
    )
    .expect("open");
    let mut reader = src
        .open_read("_root/data_data/org.telegram.messenger.tar")
        .expect("root stream");
    let mut buf = Vec::new();
    reader.read_to_end(&mut buf).expect("read");
    assert_eq!(buf, b"root-tar-stream");
}
