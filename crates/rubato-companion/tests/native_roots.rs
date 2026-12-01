//! The companion trusts the machine's CA store as well as the webpki roots (#391), for the
//! server websocket (tokio-tungstenite) and for HTTP (reqwest, pairing and the graph fetch).
//!
//! Its own test binary: `SSL_CERT_FILE` names the trusted CA for the whole process, and is set
//! once, before any TLS client loads its roots. Two throwaway CAs: a server whose certificate
//! one of them issued is reached, and one whose CA is not in the file is refused.

use std::net::SocketAddr;
use std::sync::Arc;

use rcgen::{BasicConstraints, CertificateParams, DnType, IsCa, Issuer, KeyPair, KeyUsagePurpose};
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::TcpListener;
use tokio_rustls::TlsAcceptor;
use tokio_rustls::rustls::ServerConfig;
use tokio_rustls::rustls::pki_types::{CertificateDer, PrivateKeyDer, PrivatePkcs8KeyDer};

struct Ca {
    pem: String,
    issuer: Issuer<'static, KeyPair>,
}

fn ca(name: &str) -> Ca {
    let key = KeyPair::generate().unwrap();
    let mut params = CertificateParams::new(Vec::<String>::new()).unwrap();
    params.is_ca = IsCa::Ca(BasicConstraints::Unconstrained);
    params.distinguished_name.push(DnType::CommonName, name);
    params.key_usages = vec![
        KeyUsagePurpose::KeyCertSign,
        KeyUsagePurpose::CrlSign,
        KeyUsagePurpose::DigitalSignature,
    ];
    let cert = params.self_signed(&key).unwrap();
    Ca {
        pem: cert.pem(),
        issuer: Issuer::new(params, key),
    }
}

/// A TLS acceptor for 127.0.0.1 and localhost, with a certificate `ca` issued.
fn acceptor(ca: &Ca) -> TlsAcceptor {
    let key = KeyPair::generate().unwrap();
    let params = CertificateParams::new(vec!["127.0.0.1".into(), "localhost".into()]).unwrap();
    let cert = params.signed_by(&key, &ca.issuer).unwrap();
    let chain: Vec<CertificateDer<'static>> = vec![cert.der().clone()];
    let key = PrivateKeyDer::Pkcs8(PrivatePkcs8KeyDer::from(key.serialize_der()));
    let config = ServerConfig::builder()
        .with_no_client_auth()
        .with_single_cert(chain, key)
        .unwrap();
    TlsAcceptor::from(Arc::new(config))
}

/// A websocket server over TLS that accepts every connection.
async fn wss_server(tls: TlsAcceptor) -> SocketAddr {
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    tokio::spawn(async move {
        while let Ok((tcp, _)) = listener.accept().await {
            let tls = tls.clone();
            tokio::spawn(async move {
                if let Ok(stream) = tls.accept(tcp).await {
                    let _ = tokio_tungstenite::accept_async(stream).await;
                }
            });
        }
    });
    addr
}

/// An HTTPS server that answers every request with 200 `ok`.
async fn https_server(tls: TlsAcceptor) -> SocketAddr {
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    tokio::spawn(async move {
        while let Ok((tcp, _)) = listener.accept().await {
            let tls = tls.clone();
            tokio::spawn(async move {
                let Ok(mut stream) = tls.accept(tcp).await else {
                    return;
                };
                let mut buf = Vec::new();
                let mut chunk = [0u8; 1024];
                while !buf.windows(4).any(|w| w == b"\r\n\r\n") {
                    match stream.read(&mut chunk).await {
                        Ok(0) | Err(_) => return,
                        Ok(n) => buf.extend_from_slice(&chunk[..n]),
                    }
                }
                let _ = stream
                    .write_all(
                        b"HTTP/1.1 200 OK\r\ncontent-length: 2\r\nconnection: close\r\n\r\nok",
                    )
                    .await;
                let _ = stream.shutdown().await;
            });
        }
    });
    addr
}

#[test]
fn a_server_behind_a_ca_in_the_machine_store_is_reached_and_another_is_refused() {
    // As `main` does: a workspace build also compiles ring, and rustls then needs the choice.
    rubato_companion::kernel::tls::install_provider();
    let trusted = ca("rubato test trusted CA");
    let other = ca("rubato test other CA");

    let dir = tempfile::tempdir().unwrap();
    let file = dir.path().join("ca.pem");
    std::fs::write(&file, &trusted.pem).unwrap();
    // SAFETY: set before the runtime starts and before any TLS client loads its roots; this
    // binary holds this one test, so no other thread reads the environment meanwhile.
    unsafe {
        std::env::set_var("SSL_CERT_FILE", &file);
        std::env::remove_var("SSL_CERT_DIR");
    }

    let rt = tokio::runtime::Runtime::new().unwrap();
    rt.block_on(async {
        let ok_ws = wss_server(acceptor(&trusted)).await;
        let bad_ws = wss_server(acceptor(&other)).await;
        let ok_http = https_server(acceptor(&trusted)).await;
        let bad_http = https_server(acceptor(&other)).await;

        let mut checked = 0;

        let ws = tokio_tungstenite::connect_async(format!("wss://{ok_ws}/")).await;
        assert!(
            ws.is_ok(),
            "websocket to the trusted CA's server: {:?}",
            ws.err()
        );
        checked += 1;

        let ws = tokio_tungstenite::connect_async(format!("wss://{bad_ws}/")).await;
        assert!(
            ws.is_err(),
            "websocket to a server whose CA is not trusted connected"
        );
        checked += 1;

        // As the companion builds its HTTP clients (pairing, graph fetch): no extra roots.
        let client = reqwest::Client::builder().build().unwrap();
        let res = client.get(format!("https://{ok_http}/")).send().await;
        match res {
            Ok(r) => assert_eq!(r.status(), 200),
            Err(e) => panic!("https to the trusted CA's server: {e:?}"),
        }
        checked += 1;

        let res = client.get(format!("https://{bad_http}/")).send().await;
        assert!(
            res.is_err(),
            "https to a server whose CA is not trusted answered"
        );
        checked += 1;

        println!("native roots: {checked} connections checked (2 websocket, 2 https)");
    });
}
