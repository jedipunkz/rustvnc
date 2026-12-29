mod input;
mod keychain;

use std::{
    collections::HashMap,
    path::PathBuf,
    time::{SystemTime, UNIX_EPOCH},
};

use eframe::egui::{
    self, Align, Button, CentralPanel, Color32, ColorImage, Event, EventFilter, FontSelection,
    Frame, Id, Key, Label, Layout, Modal, Panel, Rect, Response, RichText, Role, ScrollArea, Sense,
    Spinner, StrokeKind, TextEdit, TextWrapMode, TextureHandle, TextureOptions, Ui, UiBuilder,
    Vec2, WidgetInfo, WidgetText, pos2,
};
use input::{RemoteInput, View};
use rustvnc_core::{Device, Session, Status, load_devices, save_devices};

fn main() -> eframe::Result {
    let options = eframe::NativeOptions {
        viewport: egui::ViewportBuilder::default()
            // 空のアイコンを渡し、eframe の既定アイコンで .app のものが上書きされるのを防ぐ。
            .with_icon(egui::IconData::default())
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
        // TLS で認証するのは Mac 以外。
        let apple = !device.username.is_empty() && device.fingerprint.is_empty();
        let input = RemoteInput::new(apple);
        self.live.insert(
            id,
            Live {
                session,
                texture: None,
                input,
            },
        );
    }

    /// 利用者が確認した証明書を記憶して接続し直す。
    fn trust(&mut self, mut device: Device, fingerprint: String, ctx: &egui::Context) {
        device.fingerprint = fingerprint;
        let mut devices = self.devices.clone();
        if let Some(d) = devices.iter_mut().find(|d| d.id == device.id) {
            d.clone_from(&device);
        }
        match self.save(devices) {
            Ok(()) => self.connect(&device, ctx),
            Err(e) => self.error = Some(e),
        }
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
            let mut connect = None;
            for device in &self.devices {
                let status = self.live.get(&device.id).map(|l| l.session.status());
                let row = device_row(ui, device, &status, self.selected == Some(device.id));
                if row.clicked() {
                    self.selected = Some(device.id);
                }
                if row.double_clicked() && matches!(status, None | Some(Status::Failed(_))) {
                    connect = Some(device.clone());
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
            if let Some(device) = connect {
                self.connect(&device, ui.ctx());
            }
        });
    }

    fn main_pane(&mut self, ui: &mut Ui) {
        if let Some(error) = self.error.clone() {
            ui.horizontal_wrapped(|ui| {
                ui.colored_label(error_color(ui), error);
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
            centered(ui, |ui| {
                ui.heading("デバイスがない");
                ui.weak("接続先を登録すると、ここに画面を表示する。");
                ui.add_space(12.0);
                if ui.add(primary_button(ui, "デバイスを追加")).clicked() {
                    self.dialog = Some(edit_dialog(new_device(), true));
                }
            });
            return;
        };
        let status = self.live.get(&device.id).map(|l| l.session.status());
        let address = format!("{}:{}", device.host, device.port);

        ui.horizontal(|ui| {
            // ボタンの幅を先に確保し、長い名前は残りの幅で省略する。
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                if status == Some(Status::Connected) && ui.button("切断").clicked() {
                    self.live.remove(&device.id);
                }
                if ui.button("削除").clicked() {
                    self.dialog = Some(Dialog::Delete(device.clone()));
                }
                if ui.button("編集").clicked() {
                    self.dialog = Some(edit_dialog(device.clone(), false));
                }
                ui.with_layout(Layout::left_to_right(Align::Center), |ui| {
                    let address = WidgetText::from(RichText::new(&address).weak()).into_galley(
                        ui,
                        Some(TextWrapMode::Extend),
                        f32::INFINITY,
                        FontSelection::Default,
                    );
                    let rest = ui.available_width();
                    let name = rest - address.size().x - ui.spacing().item_spacing.x;
                    ui.scope(|ui| {
                        ui.set_max_width(name.max(rest * 0.5));
                        ui.add(Label::new(RichText::new(&device.name).strong()).truncate());
                    });
                    ui.add(Label::new(address.job.clone()).truncate());
                });
            });
        });
        ui.separator();

        match status {
            None => centered(ui, |ui| {
                ui.add(Label::new(RichText::new(&device.name).heading().strong()).truncate());
                ui.add(Label::new(RichText::new(&address).weak()).truncate());
                ui.add_space(12.0);
                if ui.add(primary_button(ui, "接続")).clicked() {
                    self.connect(&device, ui.ctx());
                }
            }),
            Some(Status::Connecting) => centered(ui, |ui| {
                ui.add(Spinner::new().size(28.0));
                ui.add_space(4.0);
                ui.add(Label::new(format!("{} に接続中", device.host)).truncate());
                ui.add_space(12.0);
                if ui.add(Button::new("中止").min_size(BUTTON)).clicked() {
                    self.live.remove(&device.id);
                }
            }),
            Some(Status::Failed(message)) => centered(ui, |ui| {
                // 見出しになる前置きは本文で繰り返さない。
                let (heading, message) = message
                    .split_once(": ")
                    .filter(|(head, _)| ["接続できない", "切断された"].contains(head))
                    .unwrap_or(("接続エラー", &message));
                ui.label(RichText::new(heading).heading().color(error_color(ui)));
                // サーバが送る長い理由でボタンを画面外へ押し出さない。
                ScrollArea::vertical()
                    .max_height((ui.available_height() - 80.0).clamp(40.0, 160.0))
                    .show(ui, |ui| ui.add(Label::new(message).wrap().selectable(true)));
                ui.add_space(12.0);
                let width = BUTTON.x * 2.0 + ui.spacing().item_spacing.x;
                ui.allocate_ui(Vec2::new(width, BUTTON.y), |ui| {
                    ui.horizontal(|ui| {
                        if ui.add(primary_button(ui, "再接続")).clicked() {
                            self.connect(&device, ui.ctx());
                        }
                        if ui.add(Button::new("編集").min_size(BUTTON)).clicked() {
                            self.dialog = Some(edit_dialog(device.clone(), false));
                        }
                    });
                });
            }),
            Some(Status::Untrusted(fingerprint)) => centered(ui, |ui| {
                let (heading, message) = if device.fingerprint.is_empty() {
                    ("証明書を確認", "初めて接続するサーバ。")
                } else {
                    (
                        "証明書が変わった",
                        "以前と違う証明書が届いた。サーバ側で更新した覚えがなければ、偽サーバの可能性がある。",
                    )
                };
                ui.label(RichText::new(heading).heading().color(error_color(ui)));
                ui.label(message);
                ui.label("サーバの証明書の SHA-256 指紋が次と一致するときだけ信頼する。パスワードはまだ送っていない。");
                ui.add(
                    Label::new(RichText::new(&fingerprint).monospace())
                        .wrap()
                        .selectable(true),
                );
                ui.add_space(12.0);
                let button = Button::new("信頼して接続").min_size(BUTTON);
                if ui.add(button).clicked() {
                    self.trust(device.clone(), fingerprint, ui.ctx());
                }
            }),
            Some(Status::Connected) => {
                let enabled = self.dialog.is_none();
                if let Some(live) = self.live.get_mut(&device.id) {
                    live.show(ui, device.id, enabled);
                }
            }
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
                        field(ui, "ユーザー名", TextEdit::singleline(&mut device.username).hint_text("Mac か wayvnc のとき"));
                        let hint = if *is_new { "" } else { "空欄なら変更しない" };
                        field(ui, "パスワード", TextEdit::singleline(password).password(true).hint_text(hint));
                    });
                    ui.add_space(12.0);
                    ui.weak("パスワードは macOS キーチェーンに保存する。");
                    ui.weak("wayvnc などの TLS 接続を除き、画面と入力は暗号化されない。信頼できないネットワークでは SSH トンネルか VPN を使う。");
                    let selection = ui.visuals().selection;
                    if !error.is_empty() {
                        ui.add_space(8.0);
                        ui.colored_label(error_color(ui), error.as_str());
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
            // 別のサーバになるので、証明書は確認し直す。
            if (&d.host, d.port) != (&device.host, device.port) {
                device.fingerprint.clear();
            }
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
        fingerprint: String::new(),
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

const BUTTON: Vec2 = Vec2::new(112.0, 32.0);

fn primary_button(ui: &Ui, text: &str) -> Button<'static> {
    let selection = &ui.visuals().selection;
    Button::new(RichText::new(text).color(selection.stroke.color))
        .fill(selection.bg_fill)
        .min_size(BUTTON)
}

/// 既定の赤は背景との差が小さく読みにくい。
fn error_color(ui: &Ui) -> Color32 {
    if ui.visuals().dark_mode {
        Color32::from_rgb(255, 110, 100)
    } else {
        Color32::from_rgb(190, 25, 20)
    }
}

/// 残りの領域の中央に、短い案内とボタンを縦に並べる。
fn centered(ui: &mut Ui, add: impl FnOnce(&mut Ui)) {
    let area = ui.available_rect_before_wrap();
    let size = Vec2::new(area.width().min(420.0), area.height());
    let rect = Rect::from_center_size(area.center(), size);
    let layout = Layout::top_down(Align::Center);
    ui.scope_builder(UiBuilder::new().max_rect(rect).layout(layout), |ui| {
        // 内容の高さはどの状態でも 110 前後。
        ui.add_space(((area.height() - 110.0) / 2.0).max(0.0));
        add(ui);
    });
}

/// 名前と接続状態の 2 行。行全体を 1 つのボタンとして扱う。
fn device_row(ui: &mut Ui, device: &Device, status: &Option<Status>, selected: bool) -> Response {
    let (color, state) = match status {
        Some(Status::Connected) => (Color32::from_rgb(52, 199, 89), "接続済み"),
        Some(Status::Connecting) => (Color32::from_rgb(255, 204, 0), "接続処理中"),
        Some(Status::Failed(_)) => (Color32::from_rgb(255, 69, 58), "エラー"),
        Some(Status::Untrusted(_)) => (Color32::from_rgb(255, 69, 58), "証明書の確認待ち"),
        None => (Color32::GRAY, "未接続"),
    };
    let size = Vec2::new(ui.available_width(), 44.0);
    let (rect, response) = ui.allocate_exact_size(size, Sense::click());
    response.widget_info(|| {
        let label = format!("{} {state}", device.name);
        WidgetInfo::selected(Role::Button, ui.is_enabled(), selected, label)
    });

    let visuals = ui.style().interact_selectable(&response, selected);
    if selected || response.hovered() || response.has_focus() {
        ui.painter().rect(
            rect,
            visuals.corner_radius,
            visuals.weak_bg_fill,
            visuals.bg_stroke,
            StrokeKind::Inside,
        );
    }
    ui.painter()
        .circle_filled(pos2(rect.left() + 14.0, rect.center().y), 4.0, color);
    let weak = if selected || response.hovered() {
        visuals.text_color()
    } else {
        ui.visuals().weak_text_color()
    };
    let left = rect.left() + 28.0;
    for (text, y, color) in [
        (RichText::new(&device.name), 14.0, visuals.text_color()),
        (RichText::new(state).size(11.0), 31.0, weak),
    ] {
        let galley = WidgetText::from(text).into_galley(
            ui,
            Some(TextWrapMode::Truncate),
            rect.right() - 8.0 - left,
            FontSelection::Default,
        );
        let pos = pos2(left, rect.top() + y - galley.size().y / 2.0);
        ui.painter().galley(pos, galley, color);
    }
    response.on_hover_text(format!("{}\n{}:{}", device.name, device.host, device.port))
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
            fingerprint: String::new(),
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
