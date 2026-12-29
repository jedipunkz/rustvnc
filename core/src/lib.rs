//! OS に依存しない部分: VNC 接続、画面バッファ、デバイス一覧の保存。

mod device;
mod framebuffer;
mod session;
mod vencrypt;

pub use device::{Device, load_devices, save_devices};
pub use framebuffer::{Framebuffer, Patch};
pub use session::{Input, Session, Status};
