use std::{fs, io, path::Path};

use serde::{Deserialize, Serialize};

/// パスワードは含めない。OS の資格情報ストアに `id` をキーとして保存する。
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Device {
    pub id: u64,
    pub name: String,
    pub host: String,
    pub port: u16,
    /// 空なら VNC パスワード認証、値があれば Apple (ARD) 認証。
    #[serde(default)]
    pub username: String,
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
        }];
        save_devices(&path, &devices).unwrap();
        assert_eq!(load_devices(&path).unwrap(), devices);

        fs::write(&path, "{broken").unwrap();
        assert!(load_devices(&path).is_err());
        fs::remove_dir_all(dir).unwrap();
    }
}
