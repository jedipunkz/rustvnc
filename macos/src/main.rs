mod input;
mod keychain;

use std::{
    collections::HashMap,
    path::PathBuf,
    time::{SystemTime, UNIX_EPOCH},
};

use eframe::egui::{
    self, Align, Button, CentralPanel, Color32, ColorImage, Event, EventFilter, Frame, Id, Key,
    Layout, Modal, Panel, Rect, Response, RichText, ScrollArea, Sense, TextEdit, TextureHandle,
    TextureOptions, Ui, Vec2, pos2,
};
use input::{RemoteInput, View};
use rustvnc_core::{Device, Session, Status, load_devices, save_devices};

fn main() -> eframe::Result {
    let options = eframe::NativeOptions {
        viewport: egui::ViewportBuilder::default()
            .with_inner_size([1200.0, 760.0])
            .with_min_inner_size([640.0, 400.0]),
        ..Default::default()
    };
    eframe::run_native(
        "rustvnc",
        options,
        Box::new(|cc| {
            // Cmd +/-/0 はリモートへ送るため、egui 側の拡大縮小を止める。
            cc.egui_ctx.options_mut(|o| o.zoom_with_keyboard = false);
            Ok(Box::new(App::new()?))
        }),
    )
}

struct Live {
    session: Session,
    texture: Option<TextureHandle>,
    input: RemoteInput,
}

enum Dialog {
    Edit {
        device: Device,
        port: String,
        password: String,
        is_new: bool,
        error: String,
        opened: bool,
    },
    Delete(Device),
}

struct App {
    path: PathBuf,
    devices: Vec<Device>,
    selected: Option<u64>,
    live: HashMap<u64, Live>,
    dialog: Option<Dialog>,
    error: Option<String>,
}

impl App {
    fn new() -> Result<Self, String> {
        let path = std::env::home_dir()
            .ok_or("ホームディレクトリが不明")?
            .join("Library/Application Support/rustvnc/devices.json");
        // 壊れたファイルを空の一覧で上書きしないよう、読めなければ起動しない。
        let devices =
            load_devices(&path).map_err(|e| format!("{} を読めない: {e}", path.display()))?;
        Ok(Self {
            path,
            selected: devices.first().map(|d| d.id),
            devices,
            live: HashMap::new(),
            dialog: None,
            error: None,
        })
    }

    fn save(&mut self, devices: Vec<Device>) -> Result<(), String> {
        save_devices(&self.path, &devices).map_err(|e| format!("デバイスを保存できない: {e}"))?;
        self.devices = devices;
        Ok(())
    }

    fn connect(&mut self, device: &Device, ctx: &egui::Context) {
        let (id, ctx) = (device.id, ctx.clone());
        let session = Session::connect(
            device.clone(),
            move || keychain::get(id),
            move || ctx.request_repaint(),
        );
        let input = RemoteInput::new(!device.username.is_empty());
        self.live.insert(
            id,
            Live {
                session,
                texture: None,
                input,
            },
        );
    }

    fn sidebar(&mut self, ui: &mut Ui) {
        ui.add_space(8.0);
        ui.horizontal(|ui| {
            ui.heading("デバイス");
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                if ui.button("＋ 追加").clicked() {
                    self.dialog = Some(edit_dialog(new_device(), true));
                }
            });
        });
        ui.separator();
        ScrollArea::vertical().auto_shrink(false).show(ui, |ui| {
            for device in &self.devices {
                let (color, state) = match self.live.get(&device.id).map(|l| l.session.status()) {
                    Some(Status::Connected) => (Color32::from_rgb(52, 199, 89), "接続中"),
                    Some(Status::Connecting) => (Color32::from_rgb(255, 204, 0), "接続処理中"),
                    Some(Status::Failed(_)) => (Color32::from_rgb(255, 69, 58), "エラー"),
                    None => (Color32::GRAY, "未接続"),
                };
                let selected = self.selected == Some(device.id);
                let row = ui
                    .horizontal(|ui| {
                        let (dot, response) =
                            ui.allocate_exact_size(Vec2::new(10.0, 26.0), Sense::hover());
                        ui.painter().circle_filled(dot.center(), 4.0, color);
                        response.on_hover_text(state);
                        let size = Vec2::new(ui.available_width(), 26.0);
                        ui.add(
                            egui::Button::selectable(selected, &device.name)
                                .truncate()
                                .min_size(size),
                        )
                    })
                    .inner
                    .on_hover_text(format!("{}:{} ({state})", device.host, device.port));
                if row.clicked() {
                    self.selected = Some(device.id);
                }
                row.context_menu(|ui| {
                    if ui.button("編集").clicked() {
                        self.dialog = Some(edit_dialog(device.clone(), false));
                        ui.close();
                    }
                    if ui.button("削除").clicked() {
                        self.dialog = Some(Dialog::Delete(device.clone()));
                        ui.close();
                    }
                });
            }
        });
    }

    fn main_pane(&mut self, ui: &mut Ui) {
        if let Some(error) = self.error.clone() {
            ui.horizontal(|ui| {
                ui.colored_label(ui.visuals().error_fg_color, error);
                if ui.button("閉じる").clicked() {
                    self.error = None;
                }
            });
        }
        let Some(device) = self
            .devices
            .iter()
            .find(|d| Some(d.id) == self.selected)
            .cloned()
        else {
            ui.centered_and_justified(|ui| ui.label("左の「＋ 追加」からデバイスを登録する"));
            return;
        };
        let status = self.live.get(&device.id).map(|l| l.session.status());

        ui.horizontal(|ui| {
            ui.strong(&device.name);
            ui.weak(format!("{}:{}", device.host, device.port));
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                match status {
                    Some(Status::Connected) if ui.button("切断").clicked() => {
                        self.live.remove(&device.id);
                    }
                    Some(Status::Connecting) if ui.button("中止").clicked() => {
                        self.live.remove(&device.id);
                    }
                    None | Some(Status::Failed(_)) if ui.button("接続").clicked() => {
                        self.connect(&device, ui.ctx());
                    }
                    _ => {}
                }
                if ui.button("削除").clicked() {
                    self.dialog = Some(Dialog::Delete(device.clone()));
                }
                if ui.button("編集").clicked() {
                    self.dialog = Some(edit_dialog(device.clone(), false));
                }
            });
        });
        ui.separator();

        let enabled = self.dialog.is_none();
        match self.live.get_mut(&device.id) {
            None => {
                ui.centered_and_justified(|ui| ui.label("未接続"));
            }
            Some(live) => match live.session.status() {
                Status::Connecting => {
                    ui.centered_and_justified(|ui| ui.spinner());
                }
                Status::Failed(message) => {
                    ui.centered_and_justified(|ui| {
                        ui.label(RichText::new(message).color(ui.visuals().error_fg_color))
                    });
                }
                Status::Connected => live.show(ui, device.id, enabled),
            },
        }
    }

    fn dialogs(&mut self, ctx: &egui::Context) {
        let Some(mut dialog) = self.dialog.take() else {
            return;
        };
        let mut keep = true;
        let is_edit = matches!(dialog, Dialog::Edit { .. });
        let frame = Frame::popup(&ctx.global_style()).inner_margin(20.0);
        let modal = Modal::new(Id::unique("dialog")).frame(frame).show(ctx, |ui| {
            ui.set_width(380.0);
            ui.spacing_mut().button_padding = Vec2::new(14.0, 5.0);
            match &mut dialog {
                Dialog::Edit { device, port, password, is_new, error, opened } => {
                    // 「追加」などを Enter で押して開いたフレームでは保存しない。
                    let enter = *opened && enter_pressed(ui);
                    ui.heading(if *is_new { "デバイスを追加" } else { "デバイスを編集" });
                    ui.add_space(12.0);
                    egui::Grid::new("form").num_columns(2).spacing([16.0, 10.0]).show(ui, |ui| {
                        let name = field(ui, "名前", TextEdit::singleline(&mut device.name).hint_text("空欄ならホスト名"));
                        if !std::mem::replace(opened, true) {
                            name.request_focus();
                        }
                        field(ui, "ホスト", TextEdit::singleline(&mut device.host).hint_text("192.168.1.10"));
                        field(ui, "ポート", TextEdit::singleline(port));
                        field(ui, "ユーザー名", TextEdit::singleline(&mut device.username).hint_text("接続先が Mac のとき"));
                        let hint = if *is_new { "" } else { "空欄なら変更しない" };
                        field(ui, "パスワード", TextEdit::singleline(password).password(true).hint_text(hint));
                    });
                    ui.add_space(12.0);
                    ui.weak("パスワードは macOS キーチェーンに保存する。");
                    ui.weak("VNC の画面と入力は暗号化されない。信頼できないネットワークでは SSH トンネルか VPN を使う。");
                    let selection = ui.visuals().selection;
                    if !error.is_empty() {
                        ui.add_space(8.0);
                        ui.colored_label(ui.visuals().error_fg_color, error.as_str());
                    }
                    let (save, cancel) = buttons(ui, "保存", selection.bg_fill, selection.stroke.color);
                    if save.clicked() || enter && !cancel.has_focus() {
                        match self.submit(device, port, password, *is_new) {
                            Ok(()) => keep = false,
                            Err(e) => *error = e,
                        }
                    }
                    keep &= !cancel.clicked();
                }
                Dialog::Delete(device) => {
                    ui.heading("デバイスを削除");
                    ui.add_space(12.0);
                    ui.label(format!("「{}」と保存済みパスワードを削除する。\n元に戻せない。", device.name));
                    let (delete, cancel) = buttons(ui, "削除", Color32::from_rgb(200, 40, 30), Color32::WHITE);
                    if delete.clicked() {
                        self.error = self.delete(device.id).err();
                        keep = false;
                    }
                    keep &= !cancel.clicked();
                }
            }
        });
        // 入力を失わないよう、編集中は背景のクリックで閉じない。
        let ignore = is_edit && modal.backdrop_response.clicked();
        if keep && (ignore || !modal.should_close()) {
            self.dialog = Some(dialog);
        }
    }

    fn submit(
        &mut self,
        device: &Device,
        port: &str,
        password: &str,
        is_new: bool,
    ) -> Result<(), String> {
        let mut device = device.clone();
        for s in [&mut device.name, &mut device.host, &mut device.username] {
            *s = s.trim().to_owned();
        }
        if device.host.is_empty() {
            return Err("ホストを入力する".into());
        }
        device.port = port
            .trim()
            .parse()
            .ok()
            .filter(|p| *p != 0)
            .ok_or("ポートは 1〜65535")?;
        if device.name.is_empty() {
            device.name.clone_from(&device.host);
        }
        if !password.is_empty() {
            keychain::set(device.id, password)?;
        }
        let id = device.id;
        let mut devices = self.devices.clone();
        let mut stale = false;
        if is_new {
            devices.push(device);
        } else if let Some(d) = devices.iter_mut().find(|d| d.id == id) {
            stale = needs_reconnect(d, &device, password);
            *d = device;
        }
        self.save(devices)?;
        // 旧設定の接続を残さない。
        if stale {
            self.live.remove(&id);
        }
        self.selected = Some(id);
        Ok(())
    }

    fn delete(&mut self, id: u64) -> Result<(), String> {
        keychain::delete(id)?;
        let selected = selection_after_delete(&self.devices, self.selected, id);
        self.save(
            self.devices
                .iter()
                .filter(|d| d.id != id)
                .cloned()
                .collect(),
        )?;
        self.live.remove(&id);
        self.selected = selected;
        Ok(())
    }
}

impl eframe::App for App {
    fn ui(&mut self, ui: &mut Ui, _frame: &mut eframe::Frame) {
        Panel::left("devices")
            .default_size(220.0)
            .size_range(160.0..=400.0)
            .show(ui, |ui| self.sidebar(ui));
        for (id, live) in &mut self.live {
            let visible = self.selected == Some(*id);
            live.session.set_visible(visible);
            if !visible {
                live.release_all();
            }
        }
        CentralPanel::default().show(ui, |ui| self.main_pane(ui));
        self.dialogs(ui.ctx());
    }
}

impl Live {
    fn release_all(&mut self) {
        let mut out = Vec::new();
        self.input.release_all(&mut out);
        out.into_iter().for_each(|i| self.session.send(i));
    }

    fn show(&mut self, ui: &mut Ui, id: u64, enabled: bool) {
        let size = self.upload(ui.ctx());
        let Some(texture) = &self.texture else { return };

        let area = ui.available_rect_before_wrap();
        let remote = Vec2::new(size.0 as f32, size.1 as f32);
        let scale = (area.size() / remote).min_elem();
        let rect = Rect::from_center_size(area.center(), remote * scale);
        let response = ui.interact(rect, Id::unique(("screen", id)), Sense::click_and_drag());
        response
            .widget_info(|| egui::WidgetInfo::labeled(egui::Role::Image, enabled, "リモート画面"));
        let uv = Rect::from_min_max(pos2(0.0, 0.0), pos2(1.0, 1.0));
        ui.painter().image(texture.id(), rect, uv, Color32::WHITE);

        if response.is_pointer_button_down_on() {
            response.request_focus();
        } else if response.clicked_elsewhere() || !enabled {
            response.surrender_focus();
        }
        let focused = response.has_focus() && ui.input(|i| i.focused);
        if focused {
            // Tab・矢印・Esc を egui のフォーカス移動に使わせず、リモートへ送る。
            let filter = EventFilter {
                tab: true,
                horizontal_arrows: true,
                vertical_arrows: true,
                escape: true,
            };
            ui.memory_mut(|m| m.set_focus_lock_filter(response.id, filter));
            ui.painter().rect_stroke(
                rect,
                0.0,
                ui.visuals().selection.stroke,
                egui::StrokeKind::Inside,
            );
        }

        let view = View {
            rect,
            size,
            hovered: enabled && response.contains_pointer(),
            focused,
        };
        let mut out = Vec::new();
        ui.input(|i| {
            i.events
                .iter()
                .for_each(|e| self.input.handle(e, &view, &mut out))
        });
        if !focused && !response.is_pointer_button_down_on() {
            self.input.release_all(&mut out);
        }
        out.into_iter().for_each(|i| self.session.send(i));
    }

    /// 変更領域だけをテクスチャへ送り、リモート解像度を返す。
    fn upload(&mut self, ctx: &egui::Context) -> (usize, usize) {
        let (size, patch) = {
            let mut fb = self.session.framebuffer();
            (fb.size(), fb.take_patch())
        };
        if let Some(p) = patch {
            let image = ColorImage::from_rgba_premultiplied([p.width, p.height], &p.rgba);
            match &mut self.texture {
                Some(t) if t.resolution() == [size.0, size.1] => {
                    t.set_partial([p.x, p.y], image, TextureOptions::LINEAR);
                }
                // 解像度が変わった直後のパッチは必ず全画面になる。
                t => *t = Some(ctx.load_texture("remote", image, TextureOptions::LINEAR)),
            }
        }
        size
    }
}

fn new_device() -> Device {
    // 削除した id を再利用すると、残ったパスワードを別ホストへ送りうるため時刻から作る。
    let id = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |d| d.as_micros() as u64);
    Device {
        id,
        name: String::new(),
        host: String::new(),
        port: 5900,
        username: String::new(),
    }
}

/// 表示名だけの変更なら接続を保つ。
fn needs_reconnect(old: &Device, new: &Device, password: &str) -> bool {
    !password.is_empty()
        || (&old.host, old.port, &old.username) != (&new.host, new.port, &new.username)
}

/// 選択中のデバイスを消したときだけ、次、なければ前へ選択を移す。`devices` は削除前の一覧。
fn selection_after_delete(devices: &[Device], selected: Option<u64>, deleted: u64) -> Option<u64> {
    if selected != Some(deleted) {
        return selected;
    }
    let i = devices.iter().position(|d| d.id == deleted)?;
    devices
        .get(i + 1)
        .or_else(|| devices[..i].last())
        .map(|d| d.id)
}

fn edit_dialog(device: Device, is_new: bool) -> Dialog {
    let port = device.port.to_string();
    Dialog::Edit {
        device,
        port,
        password: String::new(),
        is_new,
        error: String::new(),
        opened: false,
    }
}

fn field(ui: &mut Ui, label: &str, edit: TextEdit<'_>) -> Response {
    let label = ui.label(label);
    let response = ui
        .add(edit.desired_width(f32::INFINITY))
        .labelled_by(label.id);
    // Enter で外れるフォーカスを戻し、エラー後もそのまま直せるようにする。
    if response.lost_focus() && ui.input(|i| i.key_pressed(Key::Enter)) {
        response.request_focus();
    }
    ui.end_row();
    response
}

/// 押しっぱなしと IME の変換確定を除いた Enter。
fn enter_pressed(ui: &Ui) -> bool {
    ui.input(|i| {
        // macOS の winit は変換確定の Enter を送らないが、同じフレームに来ても保存しない。
        !i.events.iter().any(|e| matches!(e, Event::Ime(_)))
            && i.events.iter().any(|e| {
                matches!(
                    e,
                    Event::Key {
                        key: Key::Enter,
                        pressed: true,
                        repeat: false,
                        ..
                    }
                )
            })
    })
}

/// macOS の並びで右端に主ボタン、その左にキャンセルを置く。
fn buttons(ui: &mut Ui, primary: &str, fill: Color32, text: Color32) -> (Response, Response) {
    ui.add_space(16.0);
    ui.horizontal(|ui| {
        ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
            let primary = Button::new(RichText::new(primary).color(text)).fill(fill);
            (ui.add(primary), ui.button("キャンセル"))
        })
        .inner
    })
    .inner
}

#[cfg(test)]
mod tests {
    use super::*;

    fn device(id: u64) -> Device {
        Device {
            id,
            name: "a".into(),
            host: "h".into(),
            port: 5900,
            username: "u".into(),
        }
    }

    #[test]
    fn reconnects_only_when_connection_settings_change() {
        let old = device(1);
        let changed = |edit: fn(&mut Device)| {
            let mut new = old.clone();
            edit(&mut new);
            needs_reconnect(&old, &new, "")
        };
        assert!(!changed(|_| {}));
        assert!(!changed(|d| d.name = "b".into()));
        assert!(changed(|d| d.host = "i".into()));
        assert!(changed(|d| d.port = 5901));
        assert!(changed(|d| d.username.clear()));
        assert!(needs_reconnect(&old, &old, "secret"));
    }

    #[test]
    fn selection_moves_only_when_selected_device_is_deleted() {
        let devices = [device(1), device(2), device(3)];
        let after = |selected, deleted| selection_after_delete(&devices, Some(selected), deleted);
        assert_eq!(after(2, 1), Some(2));
        assert_eq!(after(2, 3), Some(2));
        assert_eq!(after(1, 1), Some(2));
        assert_eq!(after(2, 2), Some(3));
        assert_eq!(after(3, 3), Some(2));
        assert_eq!(selection_after_delete(&devices[..1], Some(1), 1), None);
    }
}
