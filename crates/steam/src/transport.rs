//! 到 CM 服务器的 WebSocket,可以经 HTTP 代理。一个任务负责收发、定时 ping 和发现断线
//! (steam-vent 自己不告诉调用方连接断了)。

use std::sync::Arc;
use std::time::Duration;

use base64::Engine;
use base64::engine::general_purpose::STANDARD;
use bytes::{Bytes, BytesMut};
use futures_util::{SinkExt, StreamExt, sink, stream};
use rustls::crypto::aws_lc_rs;
use rustls::pki_types::ServerName;
use rustls::{ClientConfig, RootCertStore};
use steam_vent::NetworkError;
use steam_vent::connection::UnAuthenticatedConnection;
use tokio::io::{AsyncRead, AsyncReadExt, AsyncWrite, AsyncWriteExt};
use tokio::net::TcpStream;
use tokio::sync::mpsc;
use tokio::time::{Instant, interval, timeout};
use tokio_rustls::TlsConnector;
use tokio_tungstenite::tungstenite::Message;
use tokio_tungstenite::{Connector, WebSocketStream, client_async_tls_with_config};
use tokio_util::sync::{CancellationToken, DropGuard};

const CONNECT_TIMEOUT: Duration = Duration::from_secs(15);
const PING_EVERY: Duration = Duration::from_secs(30);
/// 这么久什么都没收到(连 pong 都没有)就当断了
const SILENCE_LIMIT: Duration = Duration::from_secs(80);
const REPLY_MAX: usize = 16 * 1024;

/// 一个 HTTP 代理。
#[derive(Clone, PartialEq, Eq, Hash)]
pub struct Proxy {
    /// 连代理本身也用 TLS
    pub https: bool,
    pub host: String,
    pub port: u16,
    pub username: String,
    pub password: String,
}

#[derive(Debug, thiserror::Error)]
pub enum ConnectError {
    #[error("连不上代理：{0}")]
    Proxy(String),
    #[error("代理账号或密码不对")]
    ProxyAuth,
    #[error("连不上 Steam：{0}")]
    Steam(String),
    #[error("连接超时")]
    Timeout,
}

pub trait Socket: AsyncRead + AsyncWrite + Send + Unpin {}
impl<T: AsyncRead + AsyncWrite + Send + Unpin> Socket for T {}

/// 连接的状态:`closed` 在断线时触发;这个值丢掉时连接关闭。
pub struct Link {
    pub closed: CancellationToken,
    _stop: DropGuard,
}

fn tls_config() -> Arc<ClientConfig> {
    let mut roots = RootCertStore::empty();
    roots.extend(webpki_roots::TLS_SERVER_ROOTS.iter().cloned());
    let config = ClientConfig::builder_with_provider(Arc::new(aws_lc_rs::default_provider()))
        .with_safe_default_protocol_versions()
        .expect("aws-lc-rs 支持默认的 TLS 版本");
    Arc::new(config.with_root_certificates(roots).with_no_client_auth())
}

/// 经代理的 CONNECT 隧道连到 `target`(host:port)。
async fn tunnel(proxy: &Proxy, target: &str, tls: &Arc<ClientConfig>) -> Result<Box<dyn Socket>, ConnectError> {
    let failed = |error: std::io::Error| ConnectError::Proxy(error.to_string());
    let host = proxy.host.trim_matches(['[', ']']);
    let tcp = TcpStream::connect((host, proxy.port)).await.map_err(failed)?;
    let mut socket: Box<dyn Socket> = if proxy.https {
        let name = ServerName::try_from(host.to_owned()).map_err(|error| ConnectError::Proxy(error.to_string()))?;
        Box::new(TlsConnector::from(Arc::clone(tls)).connect(name, tcp).await.map_err(failed)?)
    } else {
        Box::new(tcp)
    };
    let mut request = format!("CONNECT {target} HTTP/1.1\r\nHost: {target}\r\n");
    if !proxy.username.is_empty() {
        let login = STANDARD.encode(format!("{}:{}", proxy.username, proxy.password));
        request.push_str(&format!("Proxy-Authorization: Basic {login}\r\n"));
    }
    request.push_str("\r\n");
    socket.write_all(request.as_bytes()).await.map_err(failed)?;
    socket.flush().await.map_err(failed)?;

    // 一次读一个字节:头后面紧跟的是隧道里的数据,不能多读
    let mut reply = Vec::new();
    while !reply.ends_with(b"\r\n\r\n") {
        if reply.len() > REPLY_MAX {
            return Err(ConnectError::Proxy("代理的回复太长".to_owned()));
        }
        reply.push(socket.read_u8().await.map_err(failed)?);
    }
    let reply = String::from_utf8_lossy(&reply);
    match reply.split_whitespace().nth(1) {
        Some("200") => Ok(socket),
        Some("407") => Err(ConnectError::ProxyAuth),
        other => Err(ConnectError::Proxy(format!("代理回了 HTTP {}", other.unwrap_or("?")))),
    }
}

async fn open(server: &str, proxy: Option<&Proxy>) -> Result<WebSocketStream<impl Socket + use<>>, ConnectError> {
    let tls = tls_config();
    let failed = |error: &dyn std::fmt::Display| ConnectError::Steam(error.to_string());
    let target = if server.contains(':') { server.to_owned() } else { format!("{server}:443") };
    let socket: Box<dyn Socket> = match proxy {
        Some(proxy) => tunnel(proxy, &target, &tls).await?,
        None => Box::new(TcpStream::connect(&target).await.map_err(|error| failed(&error))?),
    };
    let url = format!("wss://{target}/cmsocket/");
    let (socket, _) = client_async_tls_with_config(url, socket, None, Some(Connector::Rustls(tls)))
        .await
        .map_err(|error| failed(&error))?;
    Ok(socket)
}

/// 连到一台 CM 服务器(`host:port`)。
pub async fn connect(server: &str, proxy: Option<&Proxy>) -> Result<(UnAuthenticatedConnection, Link), ConnectError> {
    let socket = timeout(CONNECT_TIMEOUT, open(server, proxy)).await.map_err(|_| ConnectError::Timeout)??;
    let (outgoing, out_queue) = mpsc::channel::<BytesMut>(32);
    let (in_queue, incoming) = mpsc::channel::<Result<BytesMut, NetworkError>>(32);
    let (closed, stop) = (CancellationToken::new(), CancellationToken::new());
    tokio::spawn(pump(socket, out_queue, in_queue, closed.clone(), stop.clone()));

    let sender = Box::pin(sink::unfold(outgoing, |queue, mut message: BytesMut| async move {
        fix_header(&mut message);
        queue.send(message).await.map_err(|_| NetworkError::EOF)?;
        Ok::<_, NetworkError>(queue)
    }));
    let receiver = Box::pin(stream::unfold(incoming, |mut queue| async move { Some((queue.recv().await?, queue)) }));
    let connection = UnAuthenticatedConnection::from_sender_receiver(sender, receiver)
        .await
        .map_err(|error| ConnectError::Steam(error.to_string()))?;
    Ok((connection, Link { closed, _stop: stop.drop_guard() }))
}

/// 非 protobuf 消息的头长 36 字节,steam-vent 写成了 32。
pub(crate) fn fix_header(message: &mut [u8]) {
    const PROTOBUF: u8 = 0x80;
    const LENGTH: u8 = 36;
    if message.len() >= usize::from(LENGTH) && message[3] & PROTOBUF == 0 {
        message[4] = LENGTH;
    }
}

async fn pump<S: Socket>(
    mut socket: WebSocketStream<S>,
    mut outgoing: mpsc::Receiver<BytesMut>,
    incoming: mpsc::Sender<Result<BytesMut, NetworkError>>,
    closed: CancellationToken,
    stop: CancellationToken,
) {
    let mut ping = interval(PING_EVERY);
    let mut heard = Instant::now();
    loop {
        let sent = tokio::select! {
            () = stop.cancelled() => {
                // 登出之类已经排上队的消息先发完
                while let Ok(message) = outgoing.try_recv() {
                    if socket.send(Message::Binary(message.freeze())).await.is_err() {
                        break;
                    }
                }
                break;
            }
            Some(message) = outgoing.recv() => socket.send(Message::Binary(message.freeze())).await,
            _ = ping.tick() => {
                if heard.elapsed() > SILENCE_LIMIT {
                    break;
                }
                socket.send(Message::Ping(Bytes::new())).await
            }
            received = socket.next() => match received {
                Some(Ok(message)) => {
                    heard = Instant::now();
                    if let Message::Binary(data) = message
                        && incoming.send(Ok(BytesMut::from(data))).await.is_err()
                    {
                        break;
                    }
                    Ok(())
                }
                Some(Err(_)) | None => break,
            },
        };
        if sent.is_err() {
            break;
        }
    }
    closed.cancel();
    let _ = timeout(Duration::from_secs(2), socket.close(None)).await;
}

#[cfg(test)]
mod tests {
    use tokio::net::TcpListener;

    use super::*;

    async fn fake_proxy(reply: &'static str) -> (Proxy, tokio::task::JoinHandle<String>) {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let port = listener.local_addr().unwrap().port();
        let seen = tokio::spawn(async move {
            let (mut socket, _) = listener.accept().await.unwrap();
            let mut request = Vec::new();
            while !request.ends_with(b"\r\n\r\n") {
                request.push(socket.read_u8().await.unwrap());
            }
            socket.write_all(reply.as_bytes()).await.unwrap();
            String::from_utf8(request).unwrap()
        });
        let proxy =
            Proxy { https: false, host: "127.0.0.1".into(), port, username: "user".into(), password: "p:w".into() };
        (proxy, seen)
    }

    /// 非 protobuf 的消息头:号码、头长、版本、两个 job、金丝雀、steamid、会话号,后面是正文。
    #[test]
    fn plain_messages_have_the_right_header() {
        use steam_vent::{NetMessageHeader, RawNetMessage};
        use steam_vent_proto::steammessages_clientserver_login::CMsgClientLogOff;

        let header = NetMessageHeader { session_id: 7, ..NetMessageHeader::default() };
        let plain = crate::session::Authorize { trans_id: 0x0102_0304_0506_0708 };
        let mut frame = RawNetMessage::from_message(header.clone(), plain).unwrap().into_bytes();
        fix_header(&mut frame);
        let mut wanted = 5505_u32.to_le_bytes().to_vec();
        wanted.extend([36, 2, 0]);
        wanted.extend([0xFF; 16]);
        wanted.push(239);
        wanted.extend([0; 8]);
        wanted.extend(7_i32.to_le_bytes());
        wanted.extend([8, 7, 6, 5, 4, 3, 2, 1, 1, 0, 0, 0]);
        assert_eq!(frame.as_ref(), wanted);

        let frame = RawNetMessage::from_message(header, CMsgClientLogOff::new()).unwrap().into_bytes();
        let mut fixed = frame.clone();
        fix_header(&mut fixed);
        assert_eq!(fixed, frame, "protobuf 的不能动");
    }

    #[tokio::test]
    async fn tunnel_sends_credentials_and_keeps_following_bytes() {
        let (proxy, seen) = fake_proxy("HTTP/1.1 200 OK\r\nVia: x\r\n\r\nhello").await;
        let mut socket = tunnel(&proxy, "cm.example:443", &tls_config()).await.ok().unwrap();
        let mut rest = [0; 5];
        socket.read_exact(&mut rest).await.unwrap();
        assert_eq!(&rest, b"hello");
        let request = seen.await.unwrap();
        assert!(request.starts_with("CONNECT cm.example:443 HTTP/1.1\r\n"));
        assert!(request.contains(&format!("Proxy-Authorization: Basic {}\r\n", STANDARD.encode("user:p:w"))));
    }

    #[tokio::test]
    async fn bad_proxy_password_is_reported() {
        let (proxy, _seen) = fake_proxy("HTTP/1.1 407 Auth\r\n\r\n").await;
        assert!(matches!(connect("cm.example:443", Some(&proxy)).await, Err(ConnectError::ProxyAuth)));
    }
}
