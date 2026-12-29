use std::{
    sync::{
        Arc, Mutex, MutexGuard,
        atomic::{AtomicBool, Ordering},
    },
    time::Duration,
};

use tokio::{
    net::TcpStream,
    sync::{
        mpsc::{UnboundedReceiver, UnboundedSender, unbounded_channel},
        watch,
    },
    time::{MissedTickBehavior, interval, timeout},
};
use vnc::{
    ClientKeyEvent, ClientMouseEvent, PixelFormat, VncClient, VncConnector, VncEncoding, VncError,
    VncEvent, X11Event,
};

use crate::{
    Device, Framebuffer,
    vencrypt::{self, Stream},
};

const TCP_TIMEOUT: Duration = Duration::from_secs(10);
const HANDSHAKE_TIMEOUT: Duration = Duration::from_secs(20);
const SEND_TIMEOUT: Duration = Duration::from_secs(10);
pub(crate) const NO_PASSWORD: &str = "パスワードが必要。デバイスを編集して設定する";
const REFRESH_INTERVAL: Duration = Duration::from_millis(33);

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Status {
    Connecting,
    Connected,
    Failed(String),
    /// 証明書が `Device::fingerprint` と一致しない。値はサーバの指紋。
    /// 認証情報は送っていない。利用者が確認したら `fingerprint` に入れて接続し直す。
    Untrusted(String),
}

impl From<String> for Status {
    fn from(message: String) -> Self {
        Self::Failed(message)
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Input {
    /// `keysym` は X11 keysym。
    Key { keysym: u32, down: bool },
    /// `buttons` は RFB のビットマスク (1=左, 2=中, 4=右, 8/16/32/64=スクロール上下左右)。
    Pointer { x: u16, y: u16, buttons: u8 },
}

struct Shared {
    status: Mutex<Status>,
    framebuffer: Mutex<Framebuffer>,
    visible: watch::Sender<bool>,
}

/// 1 接続 = 1 スレッド。drop すると切断する。
pub struct Session {
    shared: Arc<Shared>,
    input: UnboundedSender<Input>,
}

impl Session {
    /// `password` は確認ダイアログで止まりうるため、UI ではなく接続スレッドで呼ぶ。
    /// `on_change` は画面か状態が変わるたびに呼ぶ。
    pub fn connect(
        device: Device,
        password: impl FnOnce() -> Result<String, String> + Send + 'static,
        on_change: impl Fn() + Send + 'static,
    ) -> Self {
        let shared = Arc::new(Shared {
            status: Mutex::new(Status::Connecting),
            framebuffer: Mutex::default(),
            visible: watch::Sender::new(true),
        });
        let (input, mut rx) = unbounded_channel();
        let worker = Arc::clone(&shared);
        std::thread::spawn(move || {
            let result = password().map_err(Status::from).and_then(|password| {
                let runtime = tokio::runtime::Builder::new_current_thread()
                    .enable_all()
                    .build()
                    .map_err(|e| e.to_string())?;
                let result = runtime.block_on(run(device, password, &worker, &mut rx, &on_change));
                // 名前解決が残っていても切断を待たせない。
                runtime.shutdown_background();
                result
            });
            if let Err(status) = result {
                *worker.status.lock().unwrap() = status;
            }
            on_change();
        });
        Self { shared, input }
    }

    pub fn status(&self) -> Status {
        self.shared.status.lock().unwrap().clone()
    }

    pub fn framebuffer(&self) -> MutexGuard<'_, Framebuffer> {
        self.shared.framebuffer.lock().unwrap()
    }

    pub fn send(&self, input: Input) {
        // 切断後の入力は捨ててよい。切断自体は status で通知する。
        let _ = self.input.send(input);
    }

    /// 非表示の間は画面更新を要求しない。接続は維持する。
    /// 毎フレーム呼んでよい。値が変わったときだけ接続スレッドを起こす。
    pub fn set_visible(&self, visible: bool) {
        self.shared
            .visible
            .send_if_modified(|current| std::mem::replace(current, visible) != visible);
    }
}

/// `Ok` は利用者による切断。それ以外の終了はすべて `Err`。
async fn run(
    device: Device,
    password: String,
    shared: &Shared,
    rx: &mut UnboundedReceiver<Input>,
    on_change: &impl Fn(),
) -> Result<(), Status> {
    let vnc = tokio::select! {
        result = open(device, password) => result?,
        () = closed(rx) => return Ok(()),
    };
    *shared.status.lock().unwrap() = Status::Connected;
    on_change();

    // ponytail: vnc-rs は更新完了を通知しないため、応答を待たず定期的に差分を要求する。
    // 無変化時も約 300 byte/s 流れる。問題になれば crate 側に完了イベントを足す。
    let mut refresh = interval(REFRESH_INTERVAL);
    refresh.set_missed_tick_behavior(MissedTickBehavior::Delay);
    let mut visible = shared.visible.subscribe();
    loop {
        tokio::select! {
            event = vnc.recv_event() => {
                if apply(event.map_err(describe)?, &mut shared.framebuffer.lock().unwrap())? {
                    on_change();
                }
            }
            input = rx.recv() => match input {
                Some(input) => send(&vnc, input.into()).await?,
                None => return Ok(()),
            },
            _ = refresh.tick(), if *visible.borrow() => {
                send(&vnc, X11Event::Refresh).await?;
            }
            // refresh の条件はループの先頭でしか見ないため、切り替え時に起きて評価し直す。
            _ = visible.changed() => {}
        }
    }
}

async fn closed(rx: &mut UnboundedReceiver<Input>) {
    while rx.recv().await.is_some() {}
}

async fn send(vnc: &VncClient, event: X11Event) -> Result<(), String> {
    timeout(SEND_TIMEOUT, vnc.input(event))
        .await
        .map_err(|_| "サーバが応答しない".to_owned())?
        .map_err(describe)
}

async fn open(device: Device, password: String) -> Result<VncClient, Status> {
    let tcp = timeout(
        TCP_TIMEOUT,
        TcpStream::connect((device.host.as_str(), device.port)),
    )
    .await
    .map_err(|_| "接続がタイムアウトした".to_owned())?
    .map_err(|e| format!("接続できない: {e}"))?;
    tcp.set_nodelay(true).map_err(|e| e.to_string())?;

    timeout(HANDSHAKE_TIMEOUT, handshake(tcp, device, password))
        .await
        .map_err(|_| "VNC の応答がタイムアウトした".to_owned())?
}

async fn handshake(tcp: TcpStream, device: Device, password: String) -> Result<VncClient, Status> {
    // ユーザー名の要る方式のうち、Apple 認証だけは vnc-rs が処理する。
    let stream: Box<dyn Stream> = if device.username.is_empty() {
        Box::new(tcp)
    } else {
        vencrypt::negotiate(tcp, &device, &password).await?
    };
    let mut connector = VncConnector::new(stream)
        // Tight は JPEG が混ざり別途デコーダが要るため使わない。
        .add_encoding(VncEncoding::Zrle)
        .add_encoding(VncEncoding::CopyRect)
        .add_encoding(VncEncoding::Raw)
        .add_encoding(VncEncoding::DesktopSizePseudo)
        .set_pixel_format(PixelFormat::rgba());
    let password_used = Arc::new(AtomicBool::new(false));
    let used = Arc::clone(&password_used);
    // ユーザー名があるときは VNC 認証を設定しない。偽サーバが方式を格下げして
    // OS アカウントのパスワードを弱い DES 応答で引き出すのを防ぐ。
    if !device.username.is_empty() {
        connector = connector.set_ard_credentials(device.username, password);
    } else if !password.is_empty() {
        connector = connector.set_auth_method(async move {
            used.store(true, Ordering::Relaxed);
            Ok(password)
        });
    }

    let handshake = async { connector.build()?.try_start().await?.finish() };
    handshake.await.map_err(|error| {
        Status::Failed(match error {
            VncError::General(reason)
                if password_used.load(Ordering::Relaxed) && is_server_reason(&reason) =>
            {
                if reason.is_empty() {
                    describe(VncError::WrongPassword)
                } else {
                    format!("パスワードが違う ({reason})")
                }
            }
            other => describe(other),
        })
    })
}

/// vnc-rs 0.6.1 は RFB 3.8 の認証拒否を、サーバの理由を入れた `General` で返す。
/// パスワードを使った後に出る `General` は、ほかに crate 自身の次の 2 文言しかない。
/// 長すぎる文字列は、認証後の画面名でも起きるため拒否とは断定しない。
/// 試行回数超過などの拒否も「パスワードが違う」になるが、理由を併記するので区別できる。
fn is_server_reason(message: &str) -> bool {
    message != "VNC string exceeds size limit"
        && !message.starts_with("Unknown authentication result: ")
}

/// 画面が変わったら `true`。
fn apply(event: VncEvent, fb: &mut Framebuffer) -> Result<bool, String> {
    match event {
        VncEvent::SetResolution(s) => fb.resize(s.width, s.height),
        VncEvent::RawImage(rect, data) => fb.draw(rect, &data)?,
        VncEvent::Copy(dst, src) => fb.copy(dst, src)?,
        VncEvent::Error(message) => return Err(format!("切断された: {message}")),
        _ => return Ok(false),
    }
    Ok(true)
}

fn describe(error: VncError) -> String {
    match error {
        VncError::NoPassword => NO_PASSWORD.into(),
        VncError::WrongPassword => "パスワードが違う".into(),
        VncError::ArdAuthFailed(reason) => format!("ユーザー名かパスワードが違う ({reason})"),
        VncError::ArdNotOffered => {
            "サーバがユーザー名での認証に非対応。ユーザー名を空にして VNC パスワードを使う".into()
        }
        VncError::General(m)
            if m == "Security type apart from Vnc Auth has not been implemented" =>
        {
            "サーバが VNC パスワード認証に非対応。ユーザー名も設定する".into()
        }
        VncError::ClientNotRunning => "サーバとの接続が切れた".into(),
        VncError::InvalidImageData => {
            "画面データを扱えない (解像度の上限は約 829 万画素 = 3840x2160)".into()
        }
        other => other.to_string(),
    }
}

impl From<Input> for X11Event {
    fn from(input: Input) -> Self {
        match input {
            Input::Key { keysym, down } => X11Event::KeyEvent(ClientKeyEvent {
                keycode: keysym,
                down,
            }),
            Input::Pointer { x, y, buttons } => X11Event::PointerEvent(ClientMouseEvent {
                position_x: x,
                position_y: y,
                bottons: buttons,
            }),
        }
    }
}
