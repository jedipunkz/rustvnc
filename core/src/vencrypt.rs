//! VeNCrypt X509Plain (TLS + ユーザー名とパスワード)。wayvnc などが使う。
//! vnc-rs が対応しないため、認証までをここで行い、残りを vnc-rs に渡す。

use std::{
    io,
    pin::Pin,
    sync::Arc,
    task::{Context, Poll},
};

use tokio::{
    io::{AsyncRead, AsyncReadExt, AsyncWrite, AsyncWriteExt, ReadBuf},
    net::TcpStream,
};
use tokio_rustls::{
    TlsConnector,
    rustls::{
        ClientConfig, DigitallySignedStruct, Error, SignatureScheme,
        client::danger::{HandshakeSignatureValid, ServerCertVerified, ServerCertVerifier},
        crypto::{CryptoProvider, aws_lc_rs, verify_tls12_signature, verify_tls13_signature},
        pki_types::{CertificateDer, ServerName, UnixTime},
    },
};

use crate::{Device, Status};

const VERSION: &[u8; 12] = b"RFB 003.008\n";
const VENCRYPT: u8 = 19;
const X509_PLAIN: u32 = 262;
const MAX_REASON: u32 = 4096;

pub(crate) trait Stream: AsyncRead + AsyncWrite + Unpin + Send + Sync {}
impl<T: AsyncRead + AsyncWrite + Unpin + Send + Sync> Stream for T {}

/// サーバが VeNCrypt を提示すれば TLS で認証まで済ませ、認証不要のサーバに見せて返す。
/// 提示しなければ、読んだ内容を再生するだけのストリームを返す。
pub(crate) async fn negotiate(
    mut tcp: TcpStream,
    device: &Device,
    password: &str,
) -> Result<Box<dyn Stream>, Status> {
    let mut seen = vec![0; VERSION.len()];
    tcp.read_exact(&mut seen).await.map_err(io_error)?;
    let mut offers_tls = false;
    let mut sent = 0;
    if seen == VERSION {
        tcp.write_all(VERSION).await.map_err(io_error)?;
        sent = VERSION.len();
        let count = tcp.read_u8().await.map_err(io_error)?;
        let mut types = vec![0; count.into()];
        tcp.read_exact(&mut types).await.map_err(io_error)?;
        offers_tls = types.contains(&VENCRYPT);
        seen.push(count);
        seen.extend(types);
    }
    if offers_tls {
        let tls = authenticate(tcp, device, password).await?;
        // 認証済みなので、方式 None (1) が 1 件と成功 (0) を返すサーバに見せる。
        let mut prologue = VERSION.to_vec();
        prologue.extend([1, 1, 0, 0, 0, 0]);
        return Ok(Box::new(Replay::new(tls, prologue, VERSION.len() + 1)));
    }
    // 偽サーバが TLS を外して、認証なしや弱い方式へ格下げするのを防ぐ。
    if !device.fingerprint.is_empty() {
        return Err(Status::Failed(
            "以前は TLS で接続したが、サーバが TLS を提示しない。意図した変更ならデバイスを登録し直す"
                .into(),
        ));
    }
    Ok(Box::new(Replay::new(tcp, seen, sent)))
}

async fn authenticate(
    mut tcp: TcpStream,
    device: &Device,
    password: &str,
) -> Result<impl Stream + use<>, Status> {
    if password.is_empty() {
        return Err(Status::Failed(crate::session::NO_PASSWORD.into()));
    }
    tcp.write_u8(VENCRYPT).await.map_err(io_error)?;
    let mut version = [0; 2];
    tcp.read_exact(&mut version).await.map_err(io_error)?;
    if version < [0, 2] {
        return Err(unsupported());
    }
    tcp.write_all(&[0, 2]).await.map_err(io_error)?;
    if tcp.read_u8().await.map_err(io_error)? != 0 {
        return Err(unsupported());
    }
    let mut offered = false;
    for _ in 0..tcp.read_u8().await.map_err(io_error)? {
        offered |= tcp.read_u32().await.map_err(io_error)? == X509_PLAIN;
    }
    if !offered {
        return Err(unsupported());
    }
    tcp.write_u32(X509_PLAIN).await.map_err(io_error)?;
    if tcp.read_u8().await.map_err(io_error)? != 1 {
        return Err(unsupported());
    }

    let tls_error = |e: &dyn std::fmt::Display| Status::Failed(format!("TLS で接続できない: {e}"));
    let provider = Arc::new(aws_lc_rs::default_provider());
    let mut config = ClientConfig::builder_with_provider(Arc::clone(&provider))
        .with_safe_default_protocol_versions()
        .map_err(|e| tls_error(&e))?
        .dangerous()
        .with_custom_certificate_verifier(Arc::new(KeyOwnership(provider)))
        .with_no_client_auth();
    config.enable_sni = false;
    // 名前は検証に使わない。相手は指紋で確かめる。
    let name = ServerName::try_from("localhost").map_err(|e| tls_error(&e))?;
    let mut tls = TlsConnector::from(Arc::new(config))
        .connect(name, tcp)
        .await
        .map_err(|e| tls_error(&e))?;

    // 指紋が一致するまで、ユーザー名もパスワードも送らない。
    let certificate = tls
        .get_ref()
        .1
        .peer_certificates()
        .and_then(|c| c.first())
        .ok_or_else(|| tls_error(&"証明書がない"))?;
    let fingerprint = fingerprint(certificate);
    if fingerprint != device.fingerprint {
        return Err(Status::Untrusted(fingerprint));
    }

    let (user, password) = (device.username.as_bytes(), password.as_bytes());
    let mut message = Vec::with_capacity(8 + user.len() + password.len());
    for part in [user, password] {
        let len = u32::try_from(part.len()).map_err(|_| unsupported())?;
        message.extend(len.to_be_bytes());
    }
    message.extend(user);
    message.extend(password);
    tls.write_all(&message).await.map_err(io_error)?;
    tls.flush().await.map_err(io_error)?;

    if tls.read_u32().await.map_err(io_error)? != 0 {
        // 理由を送らずに切断するサーバもある。
        let mut reason = Vec::new();
        if let Ok(len) = tls.read_u32().await {
            let _ = (&mut tls)
                .take(len.min(MAX_REASON).into())
                .read_to_end(&mut reason)
                .await;
        }
        let reason = String::from_utf8_lossy(&reason);
        return Err(Status::Failed(format!(
            "ユーザー名かパスワードが違う ({reason})"
        )));
    }
    Ok(tls)
}

fn io_error(error: io::Error) -> Status {
    Status::Failed(format!("認証中に切断された: {error}"))
}

fn unsupported() -> Status {
    Status::Failed("サーバの VeNCrypt が X509Plain に非対応".into())
}

/// `openssl x509 -noout -fingerprint -sha256` と同じ表記。
fn fingerprint(certificate: &[u8]) -> String {
    let digest = ::aws_lc_rs::digest::digest(&::aws_lc_rs::digest::SHA256, certificate);
    let hex: Vec<_> = digest.as_ref().iter().map(|b| format!("{b:02X}")).collect();
    hex.join(":")
}

/// 証明書の秘密鍵を持つことだけを検証する。どの証明書を信頼するかは、
/// 自己署名が普通のため CA ではなく、接続後に指紋で判断する。
#[derive(Debug)]
struct KeyOwnership(Arc<CryptoProvider>);

impl ServerCertVerifier for KeyOwnership {
    fn verify_server_cert(
        &self,
        _: &CertificateDer<'_>,
        _: &[CertificateDer<'_>],
        _: &ServerName<'_>,
        _: &[u8],
        _: UnixTime,
    ) -> Result<ServerCertVerified, Error> {
        Ok(ServerCertVerified::assertion())
    }

    fn verify_tls12_signature(
        &self,
        message: &[u8],
        cert: &CertificateDer<'_>,
        dss: &DigitallySignedStruct,
    ) -> Result<HandshakeSignatureValid, Error> {
        verify_tls12_signature(
            message,
            cert,
            dss,
            &self.0.signature_verification_algorithms,
        )
    }

    fn verify_tls13_signature(
        &self,
        message: &[u8],
        cert: &CertificateDer<'_>,
        dss: &DigitallySignedStruct,
    ) -> Result<HandshakeSignatureValid, Error> {
        verify_tls13_signature(
            message,
            cert,
            dss,
            &self.0.signature_verification_algorithms,
        )
    }

    fn supported_verify_schemes(&self) -> Vec<SignatureScheme> {
        self.0.signature_verification_algorithms.supported_schemes()
    }
}

/// `prologue` を先に読ませ、最初の `skip` byte の書き込みは送信済みとして捨てる。
struct Replay<S> {
    stream: S,
    prologue: Vec<u8>,
    skip: usize,
}

impl<S> Replay<S> {
    fn new(stream: S, prologue: Vec<u8>, skip: usize) -> Self {
        Self {
            stream,
            prologue,
            skip,
        }
    }
}

impl<S: AsyncRead + Unpin> AsyncRead for Replay<S> {
    fn poll_read(
        mut self: Pin<&mut Self>,
        cx: &mut Context<'_>,
        buf: &mut ReadBuf<'_>,
    ) -> Poll<io::Result<()>> {
        if self.prologue.is_empty() {
            return Pin::new(&mut self.stream).poll_read(cx, buf);
        }
        let n = self.prologue.len().min(buf.remaining());
        buf.put_slice(&self.prologue[..n]);
        self.prologue.drain(..n);
        Poll::Ready(Ok(()))
    }
}

impl<S: AsyncWrite + Unpin> AsyncWrite for Replay<S> {
    fn poll_write(
        mut self: Pin<&mut Self>,
        cx: &mut Context<'_>,
        buf: &[u8],
    ) -> Poll<io::Result<usize>> {
        if self.skip == 0 {
            return Pin::new(&mut self.stream).poll_write(cx, buf);
        }
        let n = self.skip.min(buf.len());
        self.skip -= n;
        Poll::Ready(Ok(n))
    }

    fn poll_flush(mut self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<io::Result<()>> {
        Pin::new(&mut self.stream).poll_flush(cx)
    }

    fn poll_shutdown(mut self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<io::Result<()>> {
        Pin::new(&mut self.stream).poll_shutdown(cx)
    }
}
