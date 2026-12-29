//! 最小の RFB 3.8 サーバを立て、接続から描画・入力・切断までを通す。

use std::{
    io::{Read, Write},
    net::{TcpListener, TcpStream},
    sync::mpsc,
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
    }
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
        s.write_all(b"RFB 003.008\n").unwrap();
        assert_eq!(&read::<12>(&mut s), b"RFB 003.008\n");
        s.write_all(&[1, 1]).unwrap(); // security: None
        assert_eq!(read::<1>(&mut s), [1]);
        s.write_all(&[0; 4]).unwrap();
        read::<1>(&mut s); // ClientInit
        s.write_all(&[0, 2, 0, 1]).unwrap(); // 2x1
        s.write_all(&[32, 24, 0, 1, 0, 255, 0, 255, 0, 255, 16, 8, 0, 0, 0, 0])
            .unwrap();
        s.write_all(&[0, 0, 0, 1, b't']).unwrap();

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
