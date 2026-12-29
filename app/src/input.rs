//! egui の入力イベントを RFB の入力へ変換する。

use std::collections::HashMap;

use eframe::egui::{Event, Key, Modifiers, MouseWheelUnit, PointerButton, Pos2, Rect, Vec2};
use rustvnc_core::Input;

/// トラックパッドで、この距離 (point) ごとにホイール 1 目盛りとして送る。
const POINTS_PER_NOTCH: f32 = 20.0;

pub struct RemoteInput {
    /// 接続先が Apple の画面共有。Option の送り方が変わる。
    apple: bool,
    held: HashMap<Key, u32>,
    position: (u16, u16),
    buttons: u8,
    scroll: Vec2,
}

/// 画面上の表示矩形とリモート解像度の対応。
pub struct View {
    pub rect: Rect,
    pub size: (usize, usize),
    pub hovered: bool,
    pub focused: bool,
}

impl View {
    fn to_remote(&self, pos: Pos2) -> (u16, u16) {
        let p = (pos - self.rect.min) / self.rect.size();
        let axis = |v: f32, n: usize| (v * n as f32).clamp(0.0, n.saturating_sub(1) as f32) as u16;
        (axis(p.x, self.size.0), axis(p.y, self.size.1))
    }
}

impl RemoteInput {
    pub fn new(apple: bool) -> Self {
        Self {
            apple,
            held: HashMap::new(),
            position: (0, 0),
            buttons: 0,
            scroll: Vec2::ZERO,
        }
    }

    /// 押しっぱなしのキーとボタンを離す。フォーカスを失うと keyup が届かないため必要。
    pub fn release_all(&mut self, out: &mut Vec<Input>) {
        out.extend(self.held.drain().map(|(_, keysym)| Input::Key {
            keysym,
            down: false,
        }));
        if self.buttons != 0 {
            self.buttons = 0;
            out.push(self.pointer(0));
        }
    }

    pub fn handle(&mut self, event: &Event, view: &View, out: &mut Vec<Input>) {
        match event {
            Event::PointerMoved(pos) if view.hovered || self.buttons != 0 => {
                let position = view.to_remote(*pos);
                if position != self.position {
                    self.position = position;
                    out.push(self.pointer(0));
                }
            }
            Event::PointerButton {
                pos,
                button,
                pressed,
                ..
            } => {
                let bit = match button {
                    PointerButton::Primary => 1,
                    PointerButton::Middle => 2,
                    PointerButton::Secondary => 4,
                    _ => return,
                };
                if *pressed && !(view.hovered && view.rect.contains(*pos)) {
                    return;
                }
                if !pressed && self.buttons & bit == 0 {
                    return;
                }
                self.position = view.to_remote(*pos);
                self.buttons = if *pressed {
                    self.buttons | bit
                } else {
                    self.buttons & !bit
                };
                out.push(self.pointer(0));
            }
            Event::MouseWheel { unit, delta, .. } if view.hovered => {
                self.scroll += match unit {
                    MouseWheelUnit::Point => *delta / POINTS_PER_NOTCH,
                    MouseWheelUnit::Line => *delta,
                    MouseWheelUnit::Page => *delta * 10.0,
                };
                let notches = Vec2::new(self.scroll.x.trunc(), self.scroll.y.trunc());
                self.scroll -= notches;
                self.wheel(notches.y, 8, 16, out);
                self.wheel(notches.x, 32, 64, out);
            }
            _ if !view.focused => {}
            Event::Key {
                key,
                pressed: true,
                modifiers,
                ..
            } => {
                if let Some(keysym) = keysym(*key, *modifiers, self.apple) {
                    self.held.insert(*key, keysym);
                    out.push(Input::Key { keysym, down: true });
                }
            }
            Event::Key {
                key,
                pressed: false,
                ..
            } => {
                if let Some(keysym) = self.held.remove(key) {
                    out.push(Input::Key {
                        keysym,
                        down: false,
                    });
                }
            }
            // 修飾キー付きは Key 側で送る。Option+A が "å" になるのを避ける。
            Event::Text(text) if !self.shortcut_held() => {
                text.chars().for_each(|c| tap(char_keysym(c), out));
            }
            // Windows の egui は Shift+Delete / Shift+Insert も切り取り / 貼り付けに置き換える。
            // Cmd/Ctrl+Shift+X/V は置き換えないため、Shift が押されていればこちらになる。
            Event::Cut if self.shift_held() => tap(0xffff, out),
            Event::Paste(_) | Event::PasteImage(_) if self.shift_held() => tap(0xff63, out),
            // egui が Cmd/Ctrl+C/X/V を専用イベントに置き換えるため、元のキーに戻す。
            Event::Copy => tap('c'.into(), out),
            Event::Cut => tap('x'.into(), out),
            Event::Paste(_) | Event::PasteImage(_) => tap('v'.into(), out),
            _ => {}
        }
    }

    fn shift_held(&self) -> bool {
        [Key::ShiftLeft, Key::ShiftRight]
            .iter()
            .any(|k| self.held.contains_key(k))
    }

    fn shortcut_held(&self) -> bool {
        use Key::*;
        [
            ControlLeft,
            ControlRight,
            AltLeft,
            AltRight,
            SuperLeft,
            SuperRight,
        ]
        .iter()
        .any(|k| self.held.contains_key(k))
    }

    fn pointer(&self, wheel: u8) -> Input {
        let (x, y) = self.position;
        Input::Pointer {
            x,
            y,
            buttons: self.buttons | wheel,
        }
    }

    fn wheel(&self, notches: f32, positive: u8, negative: u8, out: &mut Vec<Input>) {
        let bit = if notches > 0.0 { positive } else { negative };
        for _ in 0..notches.abs().min(50.0) as u32 {
            out.push(self.pointer(bit));
            out.push(self.pointer(0));
        }
    }
}

fn tap(keysym: u32, out: &mut Vec<Input>) {
    out.push(Input::Key { keysym, down: true });
    out.push(Input::Key {
        keysym,
        down: false,
    });
}

fn char_keysym(c: char) -> u32 {
    match c as u32 {
        c @ (0x20..=0x7e | 0xa0..=0xff) => c,
        c => 0x0100_0000 | c,
    }
}

/// `None` は「Text イベントで送る」か「対応する keysym が無い」。
fn keysym(key: Key, m: Modifiers, apple: bool) -> Option<u32> {
    use Key::*;
    Some(match key {
        Backspace => 0xff08,
        Tab => 0xff09,
        Enter => 0xff0d,
        Escape => 0xff1b,
        Delete => 0xffff,
        Home => 0xff50,
        ArrowLeft => 0xff51,
        ArrowUp => 0xff52,
        ArrowRight => 0xff53,
        ArrowDown => 0xff54,
        PageUp => 0xff55,
        PageDown => 0xff56,
        End => 0xff57,
        Insert => 0xff63,
        ShiftLeft => 0xffe1,
        ShiftRight => 0xffe2,
        ControlLeft => 0xffe3,
        ControlRight => 0xffe4,
        // Apple のサーバは Alt を Command と解釈するという報告があるため Meta で送る。
        AltLeft => {
            if apple {
                0xffe7
            } else {
                0xffe9
            }
        }
        AltRight => {
            if apple {
                0xffe8
            } else {
                0xffea
            }
        }
        SuperLeft => 0xffeb,
        SuperRight => 0xffec,
        _ => {
            if let Some(n) = key
                .name()
                .strip_prefix('F')
                .and_then(|n| n.parse::<u32>().ok())
            {
                return Some(0xffbe + n - 1);
            }
            if !(m.ctrl || m.alt || m.mac_cmd) {
                return None;
            }
            char_keysym(match key {
                Space => ' ',
                Minus => '-',
                Plus => '+',
                Equals => '=',
                Comma => ',',
                Period => '.',
                Slash => '/',
                Questionmark => '?',
                Backslash => '\\',
                Pipe => '|',
                Semicolon => ';',
                Colon => ':',
                Quote => '\'',
                Backtick => '`',
                Exclamationmark => '!',
                OpenBracket => '[',
                CloseBracket => ']',
                OpenCurlyBracket => '{',
                CloseCurlyBracket => '}',
                _ => {
                    let mut chars = key.name().chars();
                    let c = chars.next().filter(char::is_ascii_alphanumeric)?;
                    if chars.next().is_some() {
                        return None;
                    }
                    if m.shift { c } else { c.to_ascii_lowercase() }
                }
            })
        }
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use eframe::egui::{MouseWheelSource, TouchPhase, pos2, vec2};

    const VIEW: View = View {
        rect: Rect {
            min: pos2(100.0, 50.0),
            max: pos2(300.0, 150.0),
        },
        size: (400, 200),
        hovered: true,
        focused: true,
    };

    fn key(key: Key, pressed: bool, modifiers: Modifiers) -> Event {
        Event::Key {
            key,
            physical_key: None,
            pressed,
            repeat: false,
            modifiers,
        }
    }

    fn run(input: &mut RemoteInput, events: &[Event]) -> Vec<Input> {
        let mut out = Vec::new();
        events.iter().for_each(|e| input.handle(e, &VIEW, &mut out));
        out
    }

    fn down(keysym: u32) -> Input {
        Input::Key { keysym, down: true }
    }

    fn up(keysym: u32) -> Input {
        Input::Key {
            keysym,
            down: false,
        }
    }

    #[test]
    fn plain_text_is_sent_once() {
        let mut i = RemoteInput::new(false);
        let events = [
            key(Key::A, true, Modifiers::NONE),
            Event::Text("a".into()),
            key(Key::A, false, Modifiers::NONE),
        ];
        assert_eq!(run(&mut i, &events), [down(0x61), up(0x61)]);
        assert_eq!(char_keysym('あ'), 0x0100_3042);
    }

    #[test]
    fn shortcuts_use_the_base_key() {
        let mut i = RemoteInput::new(false);
        let events = [
            key(Key::AltLeft, true, Modifiers::ALT),
            key(Key::A, true, Modifiers::ALT),
            Event::Text("å".into()),
            key(Key::A, false, Modifiers::ALT),
            key(Key::AltLeft, false, Modifiers::NONE),
        ];
        assert_eq!(
            run(&mut i, &events),
            [down(0xffe9), down(0x61), up(0x61), up(0xffe9)]
        );
        assert_eq!(keysym(Key::F12, Modifiers::NONE, false), Some(0xffc9));
        assert_eq!(keysym(Key::F, Modifiers::CTRL, false), Some(0x66));
        assert_eq!(keysym(Key::AltLeft, Modifiers::ALT, true), Some(0xffe7));
    }

    #[test]
    fn copy_event_becomes_a_key_and_focus_loss_releases() {
        let mut i = RemoteInput::new(false);
        let events = [key(Key::SuperLeft, true, Modifiers::MAC_CMD), Event::Copy];
        assert_eq!(run(&mut i, &events), [down(0xffeb), down(0x63), up(0x63)]);
        let mut out = Vec::new();
        i.release_all(&mut out);
        assert_eq!(out, [up(0xffeb)]);
    }

    #[test]
    fn pointer_is_scaled_and_clamped() {
        assert_eq!(VIEW.to_remote(pos2(200.0, 100.0)), (200, 100));
        assert_eq!(VIEW.to_remote(pos2(999.0, -9.0)), (399, 0));

        let mut i = RemoteInput::new(false);
        let press = |pos, pressed| Event::PointerButton {
            pos,
            button: PointerButton::Secondary,
            pressed,
            modifiers: Modifiers::NONE,
        };
        assert!(run(&mut i, &[press(pos2(0.0, 0.0), true)]).is_empty());
        // 画面内で押したボタンは、画面外で離しても必ず離す。
        assert_eq!(
            run(
                &mut i,
                &[press(pos2(100.0, 50.0), true), press(pos2(0.0, 0.0), false)]
            ),
            [
                Input::Pointer {
                    x: 0,
                    y: 0,
                    buttons: 4
                },
                Input::Pointer {
                    x: 0,
                    y: 0,
                    buttons: 0
                }
            ]
        );
    }

    #[test]
    fn trackpad_scroll_accumulates_into_notches() {
        let mut i = RemoteInput::new(false);
        let scroll = || Event::MouseWheel {
            unit: MouseWheelUnit::Point,
            delta: vec2(0.0, -POINTS_PER_NOTCH / 2.0),
            phase: TouchPhase::Move,
            source: MouseWheelSource::Unknown,
            modifiers: Modifiers::NONE,
        };
        assert!(run(&mut i, &[scroll()]).is_empty());
        assert_eq!(
            run(&mut i, &[scroll()]),
            [
                Input::Pointer {
                    x: 0,
                    y: 0,
                    buttons: 16
                },
                Input::Pointer {
                    x: 0,
                    y: 0,
                    buttons: 0
                }
            ]
        );
    }

    fn pointer(x: u16, y: u16, buttons: u8) -> Input {
        Input::Pointer { x, y, buttons }
    }

    fn button(button: PointerButton, pos: Pos2, pressed: bool) -> Event {
        Event::PointerButton {
            pos,
            button,
            pressed,
            modifiers: Modifiers::NONE,
        }
    }

    fn wheel(unit: MouseWheelUnit, delta: Vec2) -> Event {
        Event::MouseWheel {
            unit,
            delta,
            phase: TouchPhase::Move,
            source: MouseWheelSource::Unknown,
            modifiers: Modifiers::NONE,
        }
    }

    #[test]
    fn unfocused_view_ignores_keyboard() {
        let mut i = RemoteInput::new(false);
        let view = View {
            focused: false,
            ..VIEW
        };
        let mut out = Vec::new();
        for event in [
            key(Key::Enter, true, Modifiers::NONE),
            Event::Text("a".into()),
            Event::Copy,
            Event::Paste("secret".into()),
        ] {
            i.handle(&event, &view, &mut out);
        }
        assert!(out.is_empty());
    }

    /// ローカルのクリップボードの中身は送らず、キーだけを送る。
    #[test]
    fn cut_and_paste_become_keys() {
        let mut i = RemoteInput::new(false);
        assert_eq!(
            run(&mut i, &[Event::Cut, Event::Paste("secret".into())]),
            [down(0x78), up(0x78), down(0x76), up(0x76)]
        );
    }

    #[test]
    fn shift_insert_and_shift_delete_keep_their_keys() {
        let mut i = RemoteInput::new(false);
        let events = [
            key(Key::ShiftLeft, true, Modifiers::SHIFT),
            Event::Paste("secret".into()),
            Event::Cut,
        ];
        assert_eq!(
            run(&mut i, &events),
            [
                down(0xffe1),
                down(0xff63),
                up(0xff63),
                down(0xffff),
                up(0xffff)
            ]
        );
    }

    #[test]
    fn text_characters_map_to_keysyms() {
        let mut i = RemoteInput::new(false);
        assert_eq!(
            run(&mut i, &[Event::Text("Aé€".into())]),
            [
                down(0x41),
                up(0x41),
                down(0xe9),
                up(0xe9),
                down(0x0100_20ac),
                up(0x0100_20ac)
            ]
        );
    }

    #[test]
    fn shortcut_keysyms_cover_letters_digits_and_symbols() {
        let ctrl = |key| keysym(key, Modifiers::CTRL, false);
        assert_eq!(ctrl(Key::Num1), Some(0x31));
        assert_eq!(ctrl(Key::Slash), Some(0x2f));
        assert_eq!(ctrl(Key::Space), Some(0x20));
        assert_eq!(
            keysym(Key::A, Modifiers::CTRL | Modifiers::SHIFT, false),
            Some(0x41)
        );
        // 修飾なしの文字は Text イベント側で送る。
        assert_eq!(keysym(Key::Slash, Modifiers::SHIFT, false), None);
        assert_eq!(keysym(Key::F1, Modifiers::NONE, false), Some(0xffbe));
        assert_eq!(keysym(Key::AltRight, Modifiers::ALT, true), Some(0xffe8));
        assert_eq!(keysym(Key::AltRight, Modifiers::ALT, false), Some(0xffea));
    }

    #[test]
    fn pointer_moves_only_when_hovered_or_dragging() {
        let mut i = RemoteInput::new(false);
        let outside = View {
            hovered: false,
            ..VIEW
        };
        let moved = Event::PointerMoved(pos2(200.0, 100.0));
        let mut out = Vec::new();
        i.handle(&moved, &outside, &mut out);
        assert!(out.is_empty());

        // 同じ位置への移動は 1 回だけ送る。
        assert_eq!(run(&mut i, &[moved.clone(), moved]), [pointer(200, 100, 0)]);

        run(
            &mut i,
            &[button(PointerButton::Primary, pos2(200.0, 100.0), true)],
        );
        i.handle(&Event::PointerMoved(pos2(999.0, 999.0)), &outside, &mut out);
        assert_eq!(out, [pointer(399, 199, 1)]);
    }

    #[test]
    fn buttons_combine_and_are_released_on_focus_loss() {
        let mut i = RemoteInput::new(false);
        let pos = pos2(200.0, 100.0);
        assert_eq!(
            run(
                &mut i,
                &[
                    // 押していないボタンの解放は送らない。
                    button(PointerButton::Primary, pos, false),
                    button(PointerButton::Primary, pos, true),
                    button(PointerButton::Middle, pos, true),
                    button(PointerButton::Primary, pos, false),
                ]
            ),
            [
                pointer(200, 100, 1),
                pointer(200, 100, 3),
                pointer(200, 100, 2)
            ]
        );

        let mut out = Vec::new();
        i.release_all(&mut out);
        i.release_all(&mut out);
        assert_eq!(out, [pointer(200, 100, 0)]);
    }

    #[test]
    fn wheel_directions_units_and_limit() {
        for (delta, bit) in [
            (vec2(0.0, 1.0), 8),
            (vec2(0.0, -1.0), 16),
            (vec2(1.0, 0.0), 32),
            (vec2(-1.0, 0.0), 64),
        ] {
            let mut i = RemoteInput::new(false);
            assert_eq!(
                run(&mut i, &[wheel(MouseWheelUnit::Line, delta)]),
                [pointer(0, 0, bit), pointer(0, 0, 0)]
            );
        }

        let count = |unit, y| {
            let mut i = RemoteInput::new(false);
            run(&mut i, &[wheel(unit, vec2(0.0, y))]).len() / 2
        };
        assert_eq!(count(MouseWheelUnit::Page, 1.0), 10);
        assert_eq!(count(MouseWheelUnit::Line, 1000.0), 50);
    }
}
