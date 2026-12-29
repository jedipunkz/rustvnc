//! パスワードを macOS キーチェーンに保存する。

use security_framework::passwords::{
    delete_generic_password, get_generic_password, set_generic_password,
};

const SERVICE: &str = "rustvnc";
const NOT_FOUND: i32 = -25300; // errSecItemNotFound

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
