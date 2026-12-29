//! macOS 固有の処理。パスワードはキーチェーンに保存する。

use std::path::PathBuf;

use eframe::egui::IconData;
use security_framework::passwords::{
    delete_generic_password, get_generic_password, set_generic_password,
};

pub const CREDENTIAL_STORE: &str = "macOS キーチェーン";
const SERVICE: &str = "rustvnc";
const NOT_FOUND: i32 = -25300; // errSecItemNotFound

pub fn data_dir() -> Option<PathBuf> {
    Some(std::env::home_dir()?.join("Library/Application Support/rustvnc"))
}

/// 空のアイコンを返し、eframe の既定アイコンで .app のものが上書きされるのを防ぐ。
pub fn window_icon() -> IconData {
    IconData::default()
}

pub fn get(id: u64) -> Result<String, String> {
    match get_generic_password(SERVICE, &id.to_string()) {
        Ok(bytes) => {
            String::from_utf8(bytes).map_err(|_| "キーチェーンの値が UTF-8 ではない".into())
        }
        Err(e) if e.code() == NOT_FOUND => Ok(String::new()),
        Err(e) => Err(format!("キーチェーンを読めない: {e}")),
    }
}

pub fn set(id: u64, password: &str) -> Result<(), String> {
    set_generic_password(SERVICE, &id.to_string(), password.as_bytes())
        .map_err(|e| format!("キーチェーンに保存できない: {e}"))
}

pub fn delete(id: u64) -> Result<(), String> {
    match delete_generic_password(SERVICE, &id.to_string()) {
        Err(e) if e.code() != NOT_FOUND => Err(format!("キーチェーンから削除できない: {e}")),
        _ => Ok(()),
    }
}
