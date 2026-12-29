use std::{fs, io, path::Path};

use serde::{Deserialize, Serialize};

/// パスワードは含めない。OS の資格情報ストアに `id` をキーとして保存する。
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Device {
    pub id: u64,
    pub name: String,
    pub host: String,
    pub port: u16,
    /// 空なら VNC パスワード認証、値があれば VeNCrypt (TLS) か Apple (ARD) 認証。
    #[serde(default)]
    pub username: String,
    /// 信頼した TLS 証明書の SHA-256。空なら未確認。値があれば TLS 以外で接続しない。
    #[serde(default)]
    pub fingerprint: String,
}

/// ファイルが無ければ空。壊れている場合は上書きで失わないようエラーを返す。
pub fn load_devices(path: &Path) -> io::Result<Vec<Device>> {
    match fs::read(path) {
        Ok(bytes) => Ok(serde_json::from_slice(&bytes)?),
        Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(Vec::new()),
        Err(e) => Err(e),
    }
}

/// 書き込み途中で落ちても元ファイルが残るよう、一時ファイルから rename する。
pub fn save_devices(path: &Path, devices: &[Device]) -> io::Result<()> {
    if let Some(dir) = path.parent() {
        fs::create_dir_all(dir)?;
    }
    let tmp = path.with_extension("json.tmp");
    fs::write(&tmp, serde_json::to_vec_pretty(devices)?)?;
    fs::rename(tmp, path)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn round_trip_missing_and_corrupt() {
        let dir = std::env::temp_dir().join(format!("rustvnc-test-{}", std::process::id()));
        let path = dir.join("devices.json");
        assert!(load_devices(&path).unwrap().is_empty());

        let devices = vec![Device {
            id: 1,
            name: "書斎".into(),
            host: "192.0.2.1".into(),
            port: 5900,
            username: String::new(),
            fingerprint: "AB:CD".into(),
        }];
        save_devices(&path, &devices).unwrap();
        assert_eq!(load_devices(&path).unwrap(), devices);

        fs::write(&path, "{broken").unwrap();
        assert!(load_devices(&path).is_err());
        fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn overwrites_without_leaving_a_temporary_file() {
        let dir = std::env::temp_dir().join(format!("rustvnc-overwrite-{}", std::process::id()));
        let path = dir.join("nested/devices.json");
        let mut device = Device {
            id: 1,
            name: "a".into(),
            host: "192.0.2.1".into(),
            port: 5900,
            username: "user".into(),
            fingerprint: String::new(),
        };
        save_devices(&path, std::slice::from_ref(&device)).unwrap();
        device.name = "b".into();
        save_devices(&path, std::slice::from_ref(&device)).unwrap();

        assert_eq!(load_devices(&path).unwrap(), [device]);
        assert_eq!(fs::read_dir(path.parent().unwrap()).unwrap().count(), 1);
        fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn added_fields_are_optional_in_the_file() {
        let json = r#"{"id":1,"name":"a","host":"192.0.2.1","port":5900}"#;
        let device: Device = serde_json::from_str(json).unwrap();
        assert_eq!(device.username, "");
        assert_eq!(device.fingerprint, "");
    }
}
