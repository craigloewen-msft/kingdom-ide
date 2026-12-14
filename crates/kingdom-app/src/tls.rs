//! Serving over HTTPS.
//!
//! Off unless the user points the server at a certificate and key
//! (`FACTORY_TLS_CERT`, `FACTORY_TLS_KEY`, PEM files). With them, the same
//! socket speaks TLS, so the browser sees `https://` and the page is a secure
//! context -- which is what lets it be installed as a web app under its own
//! name. `mkcert factory.localhost` makes a pair the browser already trusts.

use std::{net::SocketAddr, path::PathBuf, sync::Arc};

use rustls_pki_types::{pem::PemObject, CertificateDer, PrivateKeyDer};
use tokio::net::{TcpListener, TcpStream};
use tokio::sync::mpsc;
use tokio_rustls::{rustls, server::TlsStream, TlsAcceptor};

/// Where the certificate and key live, when HTTPS is wanted.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TlsPaths {
    pub cert: PathBuf,
    pub key: PathBuf,
}

/// Reads the setting from any source, so it is testable without the process
/// environment. Both or neither: one without the other is a mistake worth
/// stopping on, not a quiet fall back to plain HTTP.
pub fn paths_from(read: impl Fn(&str) -> Option<String>) -> Result<Option<TlsPaths>, String> {
    let get = |n: &str| read(n).filter(|v| !v.trim().is_empty());
    match (get("TLS_CERT"), get("TLS_KEY")) {
        (None, None) => Ok(None),
        (Some(cert), Some(key)) => Ok(Some(TlsPaths {
            cert: cert.into(),
            key: key.into(),
        })),
        (Some(_), None) => Err("FACTORY_TLS_CERT is set but FACTORY_TLS_KEY is not".into()),
        (None, Some(_)) => Err("FACTORY_TLS_KEY is set but FACTORY_TLS_CERT is not".into()),
    }
}

/// The paths from the environment (`FACTORY_TLS_*`, or the older names).
pub fn configured() -> Result<Option<TlsPaths>, String> {
    paths_from(crate::profile::env)
}

/// Loads the pair into a server configuration that offers HTTP/1.1.
pub fn server_config(paths: &TlsPaths) -> Result<Arc<rustls::ServerConfig>, String> {
    let certs = CertificateDer::pem_file_iter(&paths.cert)
        .and_then(|it| it.collect::<Result<Vec<_>, _>>())
        .map_err(|e| format!("could not read certificate {}: {e}", paths.cert.display()))?;
    if certs.is_empty() {
        return Err(format!("no certificate in {}", paths.cert.display()));
    }
    let key = PrivateKeyDer::from_pem_file(&paths.key)
        .map_err(|e| format!("could not read key {}: {e}", paths.key.display()))?;
    let provider = Arc::new(rustls::crypto::ring::default_provider());
    let mut config = rustls::ServerConfig::builder_with_provider(provider)
        .with_safe_default_protocol_versions()
        .map_err(|e| e.to_string())?
        .with_no_client_auth()
        .with_single_cert(certs, key)
        .map_err(|e| format!("certificate and key do not form a usable pair: {e}"))?;
    // HTTP/1.1 only: axum is built without its `http2` feature.
    config.alpn_protocols = vec![b"http/1.1".to_vec()];
    Ok(Arc::new(config))
}

/// A listener that hands axum connections already through the handshake.
///
/// Handshakes run on their own tasks, so one slow or broken client never holds
/// up the next; a failed one is dropped.
pub struct TlsListener {
    local: SocketAddr,
    ready: mpsc::Receiver<(TlsStream<TcpStream>, SocketAddr)>,
}

impl TlsListener {
    pub fn new(listener: TcpListener, config: Arc<rustls::ServerConfig>) -> Self {
        let local = listener
            .local_addr()
            .expect("a bound listener has an address");
        let acceptor = TlsAcceptor::from(config);
        let (tx, ready) = mpsc::channel(64);
        tokio::spawn(async move {
            loop {
                let (stream, peer) = match listener.accept().await {
                    Ok(pair) => pair,
                    Err(_) => {
                        tokio::time::sleep(std::time::Duration::from_millis(50)).await;
                        continue;
                    }
                };
                let acceptor = acceptor.clone();
                let tx = tx.clone();
                tokio::spawn(async move {
                    let handshake = tokio::time::timeout(
                        std::time::Duration::from_secs(10),
                        acceptor.accept(stream),
                    );
                    if let Ok(Ok(tls)) = handshake.await {
                        let _ = tx.send((tls, peer)).await;
                    }
                });
            }
        });
        Self { local, ready }
    }
}

impl axum::serve::Listener for TlsListener {
    type Io = TlsStream<TcpStream>;
    type Addr = SocketAddr;

    async fn accept(&mut self) -> (Self::Io, Self::Addr) {
        match self.ready.recv().await {
            Some(pair) => pair,
            // The accept loop never ends while the listener lives.
            None => std::future::pending().await,
        }
    }

    fn local_addr(&self) -> std::io::Result<Self::Addr> {
        Ok(self.local)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn from(pairs: &'static [(&'static str, &'static str)]) -> impl Fn(&str) -> Option<String> {
        move |k| {
            pairs
                .iter()
                .find(|(n, _)| *n == k)
                .map(|(_, v)| v.to_string())
        }
    }

    #[test]
    fn off_unless_both_are_set() {
        assert_eq!(paths_from(from(&[])), Ok(None));
        assert_eq!(paths_from(from(&[("TLS_CERT", " ")])), Ok(None));
        assert!(paths_from(from(&[("TLS_CERT", "c.pem")])).is_err());
        assert!(paths_from(from(&[("TLS_KEY", "k.pem")])).is_err());
        assert_eq!(
            paths_from(from(&[("TLS_CERT", "c.pem"), ("TLS_KEY", "k.pem")])),
            Ok(Some(TlsPaths {
                cert: "c.pem".into(),
                key: "k.pem".into()
            }))
        );
    }

    #[test]
    fn a_missing_file_is_named() {
        let err = server_config(&TlsPaths {
            cert: "/nonexistent/cert.pem".into(),
            key: "/nonexistent/key.pem".into(),
        })
        .unwrap_err();
        assert!(err.contains("/nonexistent/cert.pem"), "{err}");
    }

    #[test]
    fn the_manifest_names_the_app_and_is_valid_json() {
        let text = include_str!("../../../public/manifest.webmanifest");
        let v: serde_json::Value = serde_json::from_str(text).unwrap();
        assert_eq!(v["name"], "Factory");
        assert_eq!(v["display"], "standalone");
        assert_eq!(v["start_url"], "/");
    }
}
