//! Automated TLS test (ADR 0001): TLS 1.3, X25519MLKEM768, legacy TLS rejected.
//! Needs `--features tls-rustls`. The CA and leaf certificate are generated at run time
//! into a temp dir; no private key is committed.
#![cfg(feature = "tls-rustls")]

use rcgen::{BasicConstraints, CertificateParams, IsCa, KeyPair};
use rustls::crypto::{aws_lc_rs, CryptoProvider};
use rustls::pki_types::{CertificateDer, ServerName};
use std::io::{Read, Write};
use std::net::{TcpListener, TcpStream};
use std::sync::Arc;
use std::time::{Duration, Instant};

fn free_port() -> u16 {
    TcpListener::bind("127.0.0.1:0")
        .unwrap()
        .local_addr()
        .unwrap()
        .port()
}

fn upstream() -> String {
    let l = TcpListener::bind("127.0.0.1:0").unwrap();
    let addr = l.local_addr().unwrap().to_string();
    std::thread::spawn(move || {
        for s in l.incoming().flatten() {
            std::thread::spawn(move || {
                let mut s = s;
                let mut buf = [0u8; 2048];
                let _ = s.read(&mut buf);
                let _ = s.write_all(
                    b"HTTP/1.1 200 OK\r\ncontent-length: 2\r\nconnection: close\r\n\r\nok",
                );
            });
        }
    });
    addr
}

fn client_config(
    ca: &CertificateDer<'static>,
    kx: Vec<&'static dyn rustls::crypto::SupportedKxGroup>,
    versions: &[&'static rustls::SupportedProtocolVersion],
) -> Arc<rustls::ClientConfig> {
    let mut provider: CryptoProvider = aws_lc_rs::default_provider();
    provider.kx_groups = kx;
    let mut roots = rustls::RootCertStore::empty();
    roots.add(ca.clone()).unwrap();
    Arc::new(
        rustls::ClientConfig::builder_with_provider(Arc::new(provider))
            .with_protocol_versions(versions)
            .unwrap()
            .with_root_certificates(roots)
            .with_no_client_auth(),
    )
}

/// Returns (protocol version, kx group name, response head).
fn https_get(
    port: u16,
    cfg: Arc<rustls::ClientConfig>,
) -> Result<(String, String, String), String> {
    let name = ServerName::try_from("localhost").unwrap();
    let mut conn = rustls::ClientConnection::new(cfg, name).map_err(|e| e.to_string())?;
    let mut s = TcpStream::connect(("127.0.0.1", port)).map_err(|e| e.to_string())?;
    s.set_read_timeout(Some(Duration::from_secs(10))).unwrap();
    let mut tls = rustls::Stream::new(&mut conn, &mut s);
    tls.write_all(b"GET /x HTTP/1.1\r\nhost: localhost\r\nconnection: close\r\n\r\n")
        .map_err(|e| e.to_string())?;
    let mut body = Vec::new();
    let _ = tls.read_to_end(&mut body);
    let version = format!("{:?}", conn.protocol_version().ok_or("no version")?);
    let group = conn
        .negotiated_key_exchange_group()
        .map(|g| format!("{:?}", g.name()))
        .unwrap_or_default();
    let head = String::from_utf8_lossy(&body)
        .lines()
        .next()
        .unwrap_or("")
        .to_string();
    if head.is_empty() {
        return Err("empty response".into());
    }
    Ok((version, group, head))
}

/// Minimal ClientHello offering only `legacy` (0x0301 = TLS 1.0, 0x0302 = TLS 1.1).
fn legacy_client_hello(legacy: u16) -> Vec<u8> {
    let mut hello = Vec::new();
    hello.extend_from_slice(&legacy.to_be_bytes()); // client_version
    hello.extend_from_slice(&[7u8; 32]); // random
    hello.push(0); // session id
    hello.extend_from_slice(&[0, 4, 0x00, 0x2f, 0x00, 0x35]); // AES128/256-SHA (TLS 1.0 suites)
    hello.extend_from_slice(&[1, 0]); // compression: null
    hello.extend_from_slice(&[0, 0]); // no extensions
    let mut hs = vec![0x01, 0, (hello.len() >> 8) as u8, hello.len() as u8];
    hs.extend(hello);
    let mut rec = vec![0x16];
    rec.extend_from_slice(&legacy.to_be_bytes());
    rec.extend_from_slice(&(hs.len() as u16).to_be_bytes());
    rec.extend(hs);
    rec
}

/// True if the server answered with an alert / closed instead of a ServerHello.
fn legacy_rejected(port: u16, legacy: u16) -> bool {
    let mut s = TcpStream::connect(("127.0.0.1", port)).unwrap();
    s.set_read_timeout(Some(Duration::from_secs(5))).unwrap();
    s.write_all(&legacy_client_hello(legacy)).unwrap();
    let mut buf = [0u8; 16];
    match s.read(&mut buf) {
        Ok(0) | Err(_) => true,  // closed / reset
        Ok(_) => buf[0] == 0x15, // TLS alert record; 0x16 would be a ServerHello
    }
}

#[test]
fn tls13_pq_hybrid_and_legacy_rejection() {
    // --- runtime-generated PKI ---
    let dir = tempfile::tempdir().unwrap();
    let ca_key = KeyPair::generate().unwrap();
    let mut ca_params = CertificateParams::new(Vec::<String>::new()).unwrap();
    ca_params.is_ca = IsCa::Ca(BasicConstraints::Unconstrained);
    let ca = ca_params.self_signed(&ca_key).unwrap();
    let ca_der = ca.der().clone();
    let leaf_key = KeyPair::generate().unwrap();
    let leaf = CertificateParams::new(vec!["localhost".to_string()])
        .unwrap()
        .signed_by(&leaf_key, &rcgen::Issuer::new(ca_params, ca_key))
        .unwrap();
    let cert_path = dir.path().join("leaf.crt");
    let key_path = dir.path().join("leaf.key");
    std::fs::write(&cert_path, leaf.pem()).unwrap();
    std::fs::write(&key_path, leaf_key.serialize_pem()).unwrap();

    // --- gateway with listen.tls ---
    let (port, admin) = (free_port(), free_port());
    let up = upstream();
    let cfg = dir.path().join("gw.yaml");
    std::fs::write(
        &cfg,
        format!(
            "listen: {{http: \"127.0.0.1:{port}\", tls: {{cert: {}, key: {}}}}}\n\
             admin: {{listen: \"127.0.0.1:{admin}\"}}\n\
             upstreams: [{{name: u, endpoints: [\"{up}\"]}}]\n\
             routes: [{{name: r, match: {{path_prefix: /}}, upstream: u}}]\n",
            cert_path.display(),
            key_path.display()
        ),
    )
    .unwrap();
    let p = cfg.to_str().unwrap().to_string();
    std::thread::spawn(move || gateway_core::build_server(&p).expect("build").run_forever());
    let t = Instant::now();
    while TcpStream::connect(("127.0.0.1", port)).is_err()
        || TcpStream::connect(("127.0.0.1", admin)).is_err()
    {
        assert!(
            t.elapsed() < Duration::from_secs(20),
            "gateway did not start"
        );
        std::thread::sleep(Duration::from_millis(100));
    }

    // 1+2: TLS 1.3, hybrid PQ group offered -> negotiated, proxied request is 200
    let hybrid = client_config(
        &ca_der,
        vec![aws_lc_rs::kx_group::X25519MLKEM768],
        &[&rustls::version::TLS13],
    );
    let (ver, group, head) = https_get(port, hybrid).expect("hybrid handshake");
    assert_eq!(ver, "TLSv1_3");
    assert_eq!(group, "X25519MLKEM768");
    assert!(head.contains(" 200"), "proxied response: {head}");

    // default client (offers PQ hybrid first) also gets it
    let dflt = client_config(
        &ca_der,
        aws_lc_rs::default_provider().kx_groups,
        &[&rustls::version::TLS13],
    );
    assert_eq!(https_get(port, dflt).unwrap().1, "X25519MLKEM768");

    // classical-only client still works (server does not force PQ)
    let classic = client_config(
        &ca_der,
        vec![aws_lc_rs::kx_group::X25519],
        &[&rustls::version::TLS13],
    );
    let (_, g, head) = https_get(port, classic).unwrap();
    assert_eq!(g, "X25519");
    assert!(head.contains(" 200"));

    // TLS 1.2 client: informational (server config allows 1.2 or not); must not crash
    let tls12 = client_config(
        &ca_der,
        vec![aws_lc_rs::kx_group::SECP256R1],
        &[&rustls::version::TLS12],
    );
    let r12 = https_get(port, tls12);
    eprintln!("tls1.2 client result: {r12:?}");

    // 3: TLS 1.0 / 1.1 rejected (raw ClientHello; rustls cannot build such clients)
    assert!(legacy_rejected(port, 0x0301), "TLS 1.0 accepted");
    assert!(legacy_rejected(port, 0x0302), "TLS 1.1 accepted");

    // gateway still healthy afterwards
    let again = client_config(
        &ca_der,
        vec![aws_lc_rs::kx_group::X25519MLKEM768],
        &[&rustls::version::TLS13],
    );
    assert!(https_get(port, again).unwrap().2.contains(" 200"));
}
