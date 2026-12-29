//! Windows 固有の処理。パスワードは資格情報マネージャーに保存する。

use std::{collections::HashMap, path::PathBuf};

use eframe::egui::IconData;
use keyring_core::{Entry, Error, api::CredentialStoreApi};
use windows_native_keyring_store::Store;

pub const CREDENTIAL_STORE: &str = "Windows 資格情報マネージャー";
const SERVICE: &str = "rustvnc";

pub fn data_dir() -> Option<PathBuf> {
    Some(PathBuf::from(std::env::var_os("APPDATA")?).join("rustvnc"))
}

/// exe のアイコンはウィンドウとタスクバーに使われないため、実行時にも渡す。
pub fn window_icon() -> IconData {
    let png = include_bytes!("../../../macos/assets/icon.png");
    eframe::icon_data::from_png_bytes(png).unwrap_or_default()
}

fn entry(id: u64) -> Result<Entry, Error> {
    // 既定の Enterprise はドメインの他の PC にも複製されうるため、この PC に限る。
    let local = HashMap::from([("persistence", "Local")]);
    Store::new()?.build(SERVICE, &id.to_string(), Some(&local))
}

pub fn get(id: u64) -> Result<String, String> {
    match entry(id).and_then(|e| e.get_password()) {
        Ok(password) => Ok(password),
        Err(Error::NoEntry) => Ok(String::new()),
        Err(e) => Err(format!("資格情報マネージャーを読めない: {e}")),
    }
}

pub fn set(id: u64, password: &str) -> Result<(), String> {
    entry(id)
        .and_then(|e| e.set_password(password))
        .map_err(|e| format!("資格情報マネージャーに保存できない: {e}"))
}

pub fn delete(id: u64) -> Result<(), String> {
    match entry(id).and_then(|e| e.delete_credential()) {
        Ok(()) | Err(Error::NoEntry) => Ok(()),
        Err(e) => Err(format!("資格情報マネージャーから削除できない: {e}")),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn password_round_trip() {
        // 実際のデバイスの id は時刻から作るため、小さい値とは重ならない。
        let id = u64::from(std::process::id());
        assert_eq!(get(id).unwrap(), "");
        set(id, "パスワード").unwrap();
        assert_eq!(get(id).unwrap(), "パスワード");
        delete(id).unwrap();
        assert_eq!(get(id).unwrap(), "");
        delete(id).unwrap();
    }

    #[test]
    fn window_icon_is_decoded() {
        assert_eq!(window_icon().width, 1024);
    }
}
