use axum_server::tls_rustls::RustlsConfig;
use std::{
    io::{self, Write},
    net::{IpAddr, SocketAddr},
    path::Path,
    time::Duration,
};

pub const PORT: u16 = 52521;
const NAME: &str = "macdrop.invalid";

// Keep the key and certificate together so a crash cannot leave a mismatched pair.
fn identity(dir: &Path) -> io::Result<(String, String)> {
    std::fs::create_dir_all(dir)?;
    let path = dir.join("transfer-identity.json");
    if !path.try_exists()? {
        let pair =
            rcgen::generate_simple_self_signed(vec![NAME.into()]).map_err(io::Error::other)?;
        let mut temp = tempfile::NamedTempFile::new_in(dir)?;
        serde_json::to_writer(&mut temp, &(pair.cert.pem(), pair.key_pair.serialize_pem()))?;
        temp.flush()?;
        temp.persist_noclobber(&path).map_err(|e| e.error)?;
    }
    Ok(serde_json::from_slice(&std::fs::read(path)?)?)
}

pub async fn listen(
    dir: &Path,
    addr: SocketAddr,
    router: axum::Router,
) -> io::Result<(String, SocketAddr)> {
    let (cert, key) = identity(dir)?;
    let _ = rustls::crypto::ring::default_provider().install_default();
    let tls = RustlsConfig::from_pem(cert.as_bytes().to_vec(), key.into_bytes()).await?;
    let socket = std::net::TcpListener::bind(addr)?;
    socket.set_nonblocking(true)?;
    let bound = socket.local_addr()?;
    let server = axum_server::from_tcp_rustls(socket, tls)?;
    tokio::spawn(async move {
        if let Err(e) = server
            .serve(router.into_make_service_with_connect_info::<SocketAddr>())
            .await
        {
            log::error!("HTTPS stopped: {e}");
        }
    });
    Ok((cert, bound))
}

pub fn client(ip: &str, certificate: &str) -> Result<reqwest::Client, String> {
    let addr = ip.parse::<IpAddr>().map_err(|e| e.to_string())?;
    let cert = reqwest::Certificate::from_pem(certificate.as_bytes()).map_err(|e| e.to_string())?;
    reqwest::Client::builder()
        .no_proxy()
        .https_only(true)
        .use_rustls_tls()
        .tls_built_in_root_certs(false)
        .add_root_certificate(cert)
        .resolve(NAME, SocketAddr::new(addr, PORT))
        .redirect(reqwest::redirect::Policy::none())
        .connect_timeout(Duration::from_secs(5))
        .build()
        .map_err(|e| e.to_string())
}

pub fn endpoint(path: &str) -> String {
    format!("https://{NAME}:{PORT}/api/{path}")
}

#[cfg(test)]
mod tests {
    use super::*;
    #[tokio::test]
    async fn trust_only_the_saved_identity() {
        let dir = tempfile::tempdir().unwrap();
        let app = axum::Router::new().route("/", axum::routing::get(|| async { "ok" }));
        let (cert, addr) = listen(dir.path(), "127.0.0.1:0".parse().unwrap(), app)
            .await
            .unwrap();
        assert_eq!(identity(dir.path()).unwrap().0, cert);
        let url = format!("https://{NAME}:{}/", addr.port());
        assert_eq!(
            client("127.0.0.1", &cert)
                .unwrap()
                .get(&url)
                .send()
                .await
                .unwrap()
                .text()
                .await
                .unwrap(),
            "ok"
        );
        let other = identity(tempfile::tempdir().unwrap().path()).unwrap().0;
        assert!(
            client("127.0.0.1", &other)
                .unwrap()
                .get(url)
                .send()
                .await
                .is_err()
        );
    }
}
