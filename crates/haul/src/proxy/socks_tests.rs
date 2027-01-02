//! SOCKS proxies.

use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::TcpListener;

use super::*;

fn request(url: &str) -> reqwest::RequestBuilder {
    let profile = ProxyProfile::new(1, "a", url, None, None).unwrap();
    let client = reqwest::Client::builder().proxy(profile.to_reqwest());
    client.build().unwrap().get("http://hoster.example/")
}

/// Answers one request itself and returns the host it was asked for.
async fn serve(listener: TcpListener) -> String {
    let (mut s, _) = listener.accept().await.unwrap();
    s.read_exact(&mut [0; 3]).await.unwrap();
    s.write_all(&[5, 0]).await.unwrap();
    let mut head = [0; 5];
    s.read_exact(&mut head).await.unwrap();
    assert_eq!(head[3], 3, "an address instead of a name");
    let mut host = vec![0; head[4].into()];
    s.read_exact(&mut host).await.unwrap();
    s.read_u16().await.unwrap();
    s.write_all(&[5, 0, 0, 1, 0, 0, 0, 0, 0, 0]).await.unwrap();
    let _ = s.read(&mut [0; 4096]).await.unwrap();
    let answer = b"HTTP/1.1 200 OK\r\ncontent-length: 0\r\nconnection: close\r\n\r\n";
    s.write_all(answer).await.unwrap();
    String::from_utf8(host).unwrap()
}

/// Also with `socks5`, whose targets reqwest would look up itself.
#[tokio::test]
async fn the_proxy_looks_up_the_hoster() {
    for scheme in ["socks5", "socks5h"] {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let url = format!("{scheme}://{}", listener.local_addr().unwrap());
        let (host, answer) = tokio::join!(serve(listener), request(&url).send());
        answer.unwrap();
        assert_eq!(host, "hoster.example", "{scheme}");
    }
}

#[tokio::test]
async fn an_unreachable_proxy_is_down() {
    let closed = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let url = format!("socks5://{}", closed.local_addr().unwrap());
    drop(closed);
    let err = request(&url).send().await.unwrap_err();
    assert!(is_down(&err), "{err:?}");
}
