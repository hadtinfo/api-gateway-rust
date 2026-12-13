use rustls::pki_types::{pem::PemObject, CertificateDer};
use std::io::{Read, Write};
use std::sync::Arc;
fn main() {
    let pem = std::fs::read("ca.crt").unwrap();
    let mut roots = rustls::RootCertStore::empty();
    for c in CertificateDer::pem_slice_iter(&pem) { roots.add(c.unwrap()).unwrap(); }
    let cfg = rustls::ClientConfig::builder().with_root_certificates(roots).with_no_client_auth();
    let name = "localhost".try_into().unwrap();
    let mut conn = rustls::ClientConnection::new(Arc::new(cfg), name).unwrap();
    let mut s = std::net::TcpStream::connect("127.0.0.1:8443").unwrap();
    let mut tls = rustls::Stream::new(&mut conn, &mut s);
    tls.write_all(b"GET /x HTTP/1.1\r\nhost: localhost\r\nconnection: close\r\n\r\n").unwrap();
    let mut b = Vec::new(); let _ = tls.read_to_end(&mut b);
    println!("version={:?} suite={:?}", conn.protocol_version(), conn.negotiated_cipher_suite().map(|c| c.suite()));
    println!("kx_group={:?}", conn.negotiated_key_exchange_group().map(|g| g.name()));
    println!("response_head={}", String::from_utf8_lossy(&b).lines().next().unwrap_or(""));
}
