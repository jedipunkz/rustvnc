//! 最小の RFB 3.8 サーバを立て、接続から描画・入力・切断までを通す。

use std::{
    io::{Read, Write},
    net::{TcpListener, TcpStream},
    sync::{
        Arc,
        atomic::{AtomicUsize, Ordering},
        mpsc,
    },
    thread,
    time::{Duration, Instant},
};

use rustvnc_core::{Device, Input, Session, Status};

fn read<const N: usize>(s: &mut TcpStream) -> [u8; N] {
    let mut buf = [0; N];
    s.read_exact(&mut buf).unwrap();
    buf
}

fn device(port: u16) -> Device {
    Device {
        id: 1,
        name: "t".into(),
        host: "127.0.0.1".into(),
        port,
        username: String::new(),
        fingerprint: String::new(),
    }
}

/// 認証なしで 2x1 の画面を持つサーバとして、接続を確立する。
fn handshake(s: &mut TcpStream) {
    s.write_all(b"RFB 003.008\n").unwrap();
    assert_eq!(&read::<12>(s), b"RFB 003.008\n");
    s.write_all(&[1, 1]).unwrap(); // security: None
    assert_eq!(read::<1>(s), [1]);
    s.write_all(&[0; 4]).unwrap();
    read::<1>(s); // ClientInit
    s.write_all(&[0, 2, 0, 1]).unwrap(); // 2x1
    s.write_all(&[32, 24, 0, 1, 0, 255, 0, 255, 0, 255, 16, 8, 0, 0, 0, 0])
        .unwrap();
    s.write_all(&[0, 0, 0, 1, b't']).unwrap();
}

/// 1 接続だけ受けて `handler` に渡すサーバを立てる。
fn serve(handler: impl FnOnce(TcpStream) + Send + 'static) -> (u16, thread::JoinHandle<()>) {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let port = listener.local_addr().unwrap().port();
    let server = thread::spawn(move || handler(listener.accept().unwrap().0));
    (port, server)
}

fn wait_failure(session: &Session) -> String {
    let mut message = String::new();
    wait("failed", || match session.status() {
        Status::Failed(m) => {
            message = m;
            true
        }
        _ => false,
    });
    message
}

fn wait(what: &str, mut done: impl FnMut() -> bool) {
    let start = Instant::now();
    while !done() {
        assert!(start.elapsed() < Duration::from_secs(5), "timeout: {what}");
        thread::sleep(Duration::from_millis(5));
    }
}

#[test]
fn draws_sends_input_and_disconnects() {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let port = listener.local_addr().unwrap().port();
    let (tx, received) = mpsc::channel();

    let server = thread::spawn(move || {
        let (mut s, _) = listener.accept().unwrap();
        handshake(&mut s);

        let mut sent = false;
        let mut kind = [0];
        while matches!(s.read(&mut kind), Ok(1)) {
            match kind[0] {
                0 => drop(read::<19>(&mut s)),
                2 => {
                    let head = read::<3>(&mut s);
                    for _ in 0..u16::from_be_bytes([head[1], head[2]]) {
                        read::<4>(&mut s);
                    }
                }
                3 => {
                    read::<9>(&mut s);
                    if !sent {
                        sent = true;
                        s.write_all(&[0, 0, 0, 1, 0, 0, 0, 0, 0, 2, 0, 1, 0, 0, 0, 0])
                            .unwrap();
                        s.write_all(&[10, 20, 30, 0, 40, 50, 60, 0]).unwrap();
                    }
                }
                4 => tx.send(read::<7>(&mut s).to_vec()).unwrap(),
                5 => tx.send(read::<5>(&mut s).to_vec()).unwrap(),
                other => panic!("unexpected message {other}"),
            }
        }
    });

    let session = Session::connect(device(port), || Ok(String::new()), || {});
    wait("connected", || session.status() == Status::Connected);
    let mut pixels = Vec::new();
    wait("pixels", || {
        if let Some(p) = session.framebuffer().take_patch() {
            pixels = p.rgba;
        }
        pixels == [10, 20, 30, 255, 40, 50, 60, 255]
    });

    session.send(Input::Key {
        keysym: 0xff0d,
        down: true,
    });
    session.send(Input::Pointer {
        x: 1,
        y: 0,
        buttons: 4,
    });
    let next = || received.recv_timeout(Duration::from_secs(5)).unwrap();
    assert_eq!(next(), [1, 0, 0, 0, 0, 0xff, 0x0d]);
    assert_eq!(next(), [4, 0, 1, 0, 0]);

    drop(session);
    wait("server sees disconnect", || server.is_finished());
    server.join().unwrap();
}

/// ユーザー名を設定したデバイスは、VNC 認証しか出さないサーバに応答しない。
#[test]
fn refuses_downgrade_from_apple_auth() {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let port = listener.local_addr().unwrap().port();
    let server = thread::spawn(move || {
        let (mut s, _) = listener.accept().unwrap();
        s.write_all(b"RFB 003.008\n").unwrap();
        read::<12>(&mut s);
        s.write_all(&[1, 2]).unwrap(); // security: VncAuth
        let mut rest = Vec::new();
        let _ = s.read_to_end(&mut rest);
        assert!(rest.is_empty(), "client answered: {rest:?}");
    });
    let mut d = device(port);
    d.username = "user".into();
    let session = Session::connect(d, || Ok("secret".into()), || {});
    wait("failed", || matches!(session.status(), Status::Failed(_)));
    server.join().unwrap();
}

#[test]
fn password_error_is_reported_without_connecting() {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    listener.set_nonblocking(true).unwrap();
    let port = listener.local_addr().unwrap().port();
    let (tx, changed) = mpsc::channel();
    let session = Session::connect(
        device(port),
        || Err("denied".into()),
        move || tx.send(()).unwrap(),
    );
    changed.recv_timeout(Duration::from_secs(5)).unwrap();
    assert_eq!(session.status(), Status::Failed("denied".into()));
    assert!(listener.accept().is_err());
}

#[test]
fn refused_connection_is_reported() {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let port = listener.local_addr().unwrap().port();
    drop(listener);
    let session = Session::connect(device(port), || Ok(String::new()), || {});
    assert!(wait_failure(&session).starts_with("接続できない"));
}

#[test]
fn missing_password_is_reported() {
    let (port, server) = serve(|mut s| {
        s.write_all(b"RFB 003.008\n").unwrap();
        read::<12>(&mut s);
        s.write_all(&[1, 2]).unwrap(); // security: VncAuth
        let _ = s.read_to_end(&mut Vec::new());
    });
    let session = Session::connect(device(port), || Ok(String::new()), || {});
    assert!(wait_failure(&session).starts_with("パスワードが必要"));
    server.join().unwrap();
}

#[test]
fn wrong_password_is_reported() {
    let (port, server) = serve(|mut s| {
        s.write_all(b"RFB 003.008\n").unwrap();
        read::<12>(&mut s);
        s.write_all(&[1, 2]).unwrap(); // security: VncAuth
        assert_eq!(read::<1>(&mut s), [2]);
        s.write_all(&[7; 16]).unwrap(); // challenge
        let response = read::<16>(&mut s);
        assert_ne!(response, [7; 16]);
        s.write_all(&[0, 0, 0, 1, 0, 0, 0, 12]).unwrap();
        s.write_all(b"bad password").unwrap();
        let _ = s.read_to_end(&mut Vec::new());
    });
    let session = Session::connect(device(port), || Ok("secret".into()), || {});
    assert_eq!(wait_failure(&session), "パスワードが違う (bad password)");
    server.join().unwrap();
}

/// 認証方式を出す前の拒否は、パスワードの誤りとして扱わない。
#[test]
fn refusal_before_auth_is_not_a_wrong_password() {
    let (port, server) = serve(|mut s| {
        s.write_all(b"RFB 003.008\n").unwrap();
        read::<12>(&mut s);
        s.write_all(&[0, 0, 0, 0, 4]).unwrap(); // security: 0 件 + 理由
        s.write_all(b"busy").unwrap();
        let _ = s.read_to_end(&mut Vec::new());
    });
    let session = Session::connect(device(port), || Ok("secret".into()), || {});
    let message = wait_failure(&session);
    assert!(message.contains("busy"), "{message}");
    assert!(!message.contains("パスワード"), "{message}");
    server.join().unwrap();
}

/// 認証に通った後の失敗も、パスワードの誤りとして扱わない。
#[test]
fn failure_after_auth_is_not_a_wrong_password() {
    let (port, server) = serve(|mut s| {
        s.write_all(b"RFB 003.008\n").unwrap();
        read::<12>(&mut s);
        s.write_all(&[1, 2]).unwrap(); // security: VncAuth
        read::<1>(&mut s);
        s.write_all(&[7; 16]).unwrap(); // challenge
        read::<16>(&mut s);
        s.write_all(&[0; 4]).unwrap(); // 認証成功
        read::<1>(&mut s); // ClientInit
        s.write_all(&[0, 2, 0, 1]).unwrap(); // 2x1
        s.write_all(&[32, 24, 0, 1, 0, 255, 0, 255, 0, 255, 16, 8, 0, 0, 0, 0])
            .unwrap();
        s.write_all(&[0xff; 4]).unwrap(); // 長すぎる画面名
        let _ = s.read_to_end(&mut Vec::new());
    });
    let session = Session::connect(device(port), || Ok("secret".into()), || {});
    let message = wait_failure(&session);
    assert!(message.contains("exceeds size limit"), "{message}");
    assert!(!message.contains("パスワード"), "{message}");
    server.join().unwrap();
}

#[test]
fn server_disconnect_is_reported() {
    let (close, closed) = mpsc::channel::<()>();
    let (port, server) = serve(move |mut s| {
        handshake(&mut s);
        closed.recv().unwrap();
    });
    let session = Session::connect(device(port), || Ok(String::new()), || {});
    wait("connected", || session.status() == Status::Connected);
    close.send(()).unwrap();
    wait_failure(&session);
    server.join().unwrap();
}

/// サーバが画面外の矩形を送ってきたら、描画せずに切断する。
#[test]
fn rect_outside_the_screen_ends_the_session() {
    let (port, server) = serve(|mut s| {
        handshake(&mut s);
        s.write_all(&[0, 0, 0, 1, 0, 2, 0, 0, 0, 1, 0, 1, 0, 0, 0, 0])
            .unwrap();
        s.write_all(&[1, 2, 3, 0]).unwrap();
        let _ = s.read_to_end(&mut Vec::new());
    });
    let session = Session::connect(device(port), || Ok(String::new()), || {});
    wait_failure(&session);
    let patch = session.framebuffer().take_patch().unwrap();
    assert_eq!(patch.rgba, [0, 0, 0, 255, 0, 0, 0, 255]);
    server.join().unwrap();
}

/// 応答しないサーバへの接続中でも、drop すればタイムアウトを待たずに切断する。
#[test]
fn drop_while_connecting_disconnects() {
    let (tx, accepted) = mpsc::channel();
    let (port, server) = serve(move |mut s| {
        tx.send(()).unwrap();
        let _ = s.read_to_end(&mut Vec::new());
    });
    let session = Session::connect(device(port), || Ok(String::new()), || {});
    accepted.recv_timeout(Duration::from_secs(5)).unwrap();
    assert_eq!(session.status(), Status::Connecting);
    drop(session);
    wait("server sees disconnect", || server.is_finished());
    server.join().unwrap();
}

#[test]
fn hidden_session_stops_requesting_updates() {
    let requests = Arc::new(AtomicUsize::new(0));
    let count = Arc::clone(&requests);
    let (port, server) = serve(move |mut s| {
        handshake(&mut s);
        let mut kind = [0];
        while matches!(s.read(&mut kind), Ok(1)) {
            match kind[0] {
                0 => drop(read::<19>(&mut s)),
                2 => {
                    let head = read::<3>(&mut s);
                    for _ in 0..u16::from_be_bytes([head[1], head[2]]) {
                        read::<4>(&mut s);
                    }
                }
                3 => {
                    read::<9>(&mut s);
                    count.fetch_add(1, Ordering::Relaxed);
                }
                other => panic!("unexpected message {other}"),
            }
        }
    });
    let session = Session::connect(device(port), || Ok(String::new()), || {});
    wait("requests", || requests.load(Ordering::Relaxed) >= 3);

    session.set_visible(false);
    // 切り替え時に待機中だった 1 回分は届きうる。
    thread::sleep(Duration::from_millis(200));
    let before = requests.load(Ordering::Relaxed);
    thread::sleep(Duration::from_millis(200));
    assert_eq!(requests.load(Ordering::Relaxed), before);
    assert_eq!(session.status(), Status::Connected);

    // サーバからの通知も入力もなしに再開する。
    session.set_visible(true);
    wait("resumed", || requests.load(Ordering::Relaxed) > before);

    drop(session);
    server.join().unwrap();
}

/// VeNCrypt X509Plain のサーバとして 1 接続を受け、TLS で届いた認証情報を返す。
/// `accept` なら認証を通し、続けて画面を送る。
fn serve_tls(accept: bool) -> (u16, thread::JoinHandle<Vec<u8>>) {
    use tokio_rustls::rustls::{ServerConfig, ServerConnection, StreamOwned, crypto::aws_lc_rs};

    let cert = rcgen::generate_simple_self_signed(["vnc".to_owned()]).unwrap();
    let config = ServerConfig::builder_with_provider(Arc::new(aws_lc_rs::default_provider()))
        .with_safe_default_protocol_versions()
        .unwrap()
        .with_no_client_auth()
        .with_single_cert(
            vec![cert.cert.der().clone()],
            cert.signing_key.serialize_der().try_into().unwrap(),
        )
        .unwrap();
    let config = Arc::new(config);
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let port = listener.local_addr().unwrap().port();
    let server = thread::spawn(move || {
        // 1 回目は指紋の確認、2 回目は指紋を渡した接続。
        let mut received = Vec::new();
        for _ in 0..2 {
            let (mut s, _) = listener.accept().unwrap();
            s.write_all(b"RFB 003.008\n").unwrap();
            read::<12>(&mut s);
            s.write_all(&[3, 19, 129, 5]).unwrap();
            assert_eq!(read::<1>(&mut s), [19]);
            s.write_all(&[0, 2]).unwrap();
            assert_eq!(read::<2>(&mut s), [0, 2]);
            s.write_all(&[0, 1, 0, 0, 1, 6]).unwrap(); // X509Plain
            assert_eq!(read::<4>(&mut s), [0, 0, 1, 6]);
            s.write_all(&[1]).unwrap();
            let tls = ServerConnection::new(Arc::clone(&config)).unwrap();
            let mut s = StreamOwned::new(tls, s);
            let mut credentials = [0; 8 + 4 + 6];
            if s.read_exact(&mut credentials).is_err() {
                continue;
            }
            received.extend(credentials);
            if !accept {
                s.write_all(&[0, 0, 0, 1, 0, 0, 0, 6]).unwrap();
                s.write_all(b"denied").unwrap();
                continue;
            }
            s.write_all(&[0; 4]).unwrap();
            s.read_exact(&mut [0]).unwrap(); // ClientInit
            s.write_all(&[0, 2, 0, 1]).unwrap(); // 2x1
            s.write_all(&[32, 24, 0, 1, 0, 255, 0, 255, 0, 255, 16, 8, 0, 0, 0, 0])
                .unwrap();
            s.write_all(&[0, 0, 0, 1, b't']).unwrap();
            s.write_all(&[0, 0, 0, 1, 0, 0, 0, 0, 0, 2, 0, 1, 0, 0, 0, 0])
                .unwrap();
            s.write_all(&[10, 20, 30, 0, 40, 50, 60, 0]).unwrap();
            let _ = s.read_to_end(&mut Vec::new());
        }
        received
    });
    (port, server)
}

/// 未確認の証明書で止まることを確かめ、指紋を信頼した設定を返す。
fn trusted(port: u16) -> Device {
    let mut d = device(port);
    d.username = "user".into();
    d.fingerprint = "00:11".into(); // 不一致も未確認と同じ扱い
    let session = Session::connect(d.clone(), || Ok("secret".into()), || {});
    wait("untrusted", || match session.status() {
        Status::Untrusted(f) => {
            d.fingerprint = f;
            true
        }
        _ => false,
    });
    assert_eq!(d.fingerprint.len(), 32 * 3 - 1);
    d
}

#[test]
fn tls_login_sends_credentials_only_to_a_trusted_certificate() {
    let (port, server) = serve_tls(true);
    let d = trusted(port);
    let session = Session::connect(d, || Ok("secret".into()), || {});
    let mut pixels = Vec::new();
    wait("pixels", || {
        if let Some(p) = session.framebuffer().take_patch() {
            pixels = p.rgba;
        }
        pixels == [10, 20, 30, 255, 40, 50, 60, 255]
    });
    drop(session);
    // 届いたのは信頼後の 1 回分だけ。
    assert_eq!(server.join().unwrap(), b"\0\0\0\x04\0\0\0\x06usersecret");
}

#[test]
fn tls_login_rejection_is_reported() {
    let (port, server) = serve_tls(false);
    let d = trusted(port);
    let session = Session::connect(d, || Ok("secret".into()), || {});
    assert_eq!(
        wait_failure(&session),
        "ユーザー名かパスワードが違う (denied)"
    );
    server.join().unwrap();
}

/// TLS で接続したことのあるサーバが TLS を出さなくなったら、認証なしでも接続しない。
#[test]
fn refuses_downgrade_from_tls() {
    let (port, server) = serve(|mut s| {
        s.write_all(b"RFB 003.008\n").unwrap();
        read::<12>(&mut s);
        s.write_all(&[2, 1, 30]).unwrap(); // security: None, Apple
        let mut rest = Vec::new();
        let _ = s.read_to_end(&mut rest);
        assert!(rest.is_empty(), "client answered: {rest:?}");
    });
    let mut d = device(port);
    d.username = "user".into();
    d.fingerprint = "00:11".into();
    let session = Session::connect(d, || Ok("secret".into()), || {});
    assert!(wait_failure(&session).contains("TLS を提示しない"));
    server.join().unwrap();
}

/// VeNCrypt を出さないサーバとの、ユーザー名ありの接続はこれまでどおり通る。
#[test]
fn username_without_tls_still_connects() {
    let (port, server) = serve(|mut s| {
        handshake(&mut s);
        let _ = s.read_to_end(&mut Vec::new());
    });
    let mut d = device(port);
    d.username = "user".into();
    let session = Session::connect(d, || Ok("secret".into()), || {});
    wait("connected", || session.status() == Status::Connected);
    drop(session);
    server.join().unwrap();
}
