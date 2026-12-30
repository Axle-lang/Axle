//! One TLS connection: the TCP socket, the rustls session, and the pump
//! between them.
//!
//! `rustls::StreamOwned` drives the handshake lazily on the first read or
//! write, which is the shape the HTTP client wants — `connect` returns as
//! soon as the socket is up, and a certificate that does not verify
//! surfaces at the first write, with the reason.
//!
//! Trust comes from `webpki-roots`, compiled in. Not the OS store, on
//! purpose: the same roots on every platform means a program that
//! connects on one host connects on all of them, which is the property a
//! cross-platform language owes its users.

use std::io::{self, ErrorKind, Read, Write};
use std::net::{TcpStream, ToSocketAddrs};
use std::sync::{Arc, OnceLock};
use std::time::Duration;

use rustls::crypto::ring;
use rustls::{ClientConfig, ClientConnection, RootCertStore, StreamOwned};
use rustls_pki_types::ServerName;

/// A connected, encrypted stream.
pub(crate) struct TlsStream {
    inner: StreamOwned<ClientConnection, TcpStream>,
}

/// The verified root set, built once, with the `ring` provider named: asking
/// rustls for "the" default would fail whenever another crate in the build
/// enables a second provider. Building the set walks every bundled
/// certificate, and a program that opens many connections would otherwise
/// pay for that on each one.
///
/// Newer `rustls` releases deprecate `ring::default_provider` in favour of
/// `aws-lc-rs`, whose post-quantum key exchange is the reason given. The
/// workspace excludes `aws-lc-rs` on purpose (it needs CMake and a C
/// toolchain), so the `ring` provider stays and the deprecation is allowed
/// here, at its only use.
#[allow(deprecated)]
fn client_config() -> Arc<ClientConfig> {
    static CONFIG: OnceLock<Arc<ClientConfig>> = OnceLock::new();
    CONFIG
        .get_or_init(|| {
            let roots = RootCertStore {
                roots: webpki_roots::TLS_SERVER_ROOTS.to_vec(),
            };
            Arc::new(
                ClientConfig::builder_with_provider(Arc::new(ring::default_provider()))
                    .with_safe_default_protocol_versions()
                    .expect("the ring provider supports the default protocol versions")
                    .with_root_certificates(roots)
                    .with_no_client_auth(),
            )
        })
        .clone()
}

/// The largest TCP port.
const PORT_MAX: i32 = 65535;

/// The `u16` a connect may act on.
///
/// Twin of `native/net/addr.rs::checked_port`: this crate is a leaf over
/// `rustls` and takes no workspace edge, so the three-line predicate repeats.
fn checked_port(port: i32) -> Result<u16, String> {
    if (0..=PORT_MAX).contains(&port) {
        Ok(port as u16)
    } else {
        Err(format!(
            "tls connect: port {port} is outside 0..={PORT_MAX}"
        ))
    }
}

impl TlsStream {
    /// Resolve, connect, and arm the session. The handshake itself runs on
    /// the first read or write.
    pub(crate) fn connect(host: &str, port: i32, timeout_millis: i32) -> Result<Self, String> {
        // Before the name is parsed or a socket exists: an unaddressable port
        // is a caller error, and reporting it costs neither.
        let port = checked_port(port)?;
        // Owned before the socket exists: a name rustls will not accept is
        // a caller error, and answering it without having opened a
        // connection is both faster and easier to read.
        let server_name = ServerName::try_from(host.to_string())
            .map_err(|_| format!("tls connect: `{host}` is not a valid server name"))?;

        let deadline = (timeout_millis > 0).then(|| Duration::from_millis(timeout_millis as u64));
        let socket = open_socket(host, port, deadline)?;
        if let Some(d) = deadline {
            socket
                .set_read_timeout(Some(d))
                .and_then(|()| socket.set_write_timeout(Some(d)))
                .map_err(|e| format!("tls connect: deadline refused: {e}"))?;
        }

        let session = ClientConnection::new(client_config(), server_name)
            .map_err(|e| format!("tls connect {host}: {e}"))?;
        Ok(Self {
            inner: StreamOwned::new(session, socket),
        })
    }

    /// Decrypted bytes, or `0` once the peer has said it is done.
    ///
    /// Only the close-notify alert says so. A TCP close is not authenticated:
    /// anybody on the path can send one, so a connection that ends without the
    /// alert is a failure, or a body cut short would look complete to a reader
    /// that has no declared length to check it against.
    pub(crate) fn read(&mut self, out: &mut [u8]) -> Result<usize, String> {
        self.inner.read(out).map_err(|e| describe_read_failure(&e))
    }

    /// Encrypt and send. Answers what was taken; the caller loops.
    ///
    /// Once the plaintext is taken, the count is the answer even if the flush
    /// fails: a `-1` would read as "nothing taken" and the caller would send the
    /// bytes again. The unsent records stay queued, so the next call retries the
    /// flush and reports the failure itself.
    pub(crate) fn write(&mut self, data: &[u8]) -> Result<usize, String> {
        let taken = self
            .inner
            .write(data)
            .map_err(|e| format!("tls write: {e}"))?;
        match self.inner.flush() {
            Err(e) if taken == 0 => Err(format!("tls write: {e}")),
            _ => Ok(taken),
        }
    }

    /// Send close-notify. A failure here is not reported: the caller is
    /// closing, and there is nothing left to do about it.
    pub(crate) fn shutdown(&mut self) {
        self.inner.conn.send_close_notify();
        let _ = self.inner.flush();
    }
}

/// The reason a read failed, in the caller's words. rustls answers
/// `UnexpectedEof` for a connection closed without the close-notify alert.
fn describe_read_failure(e: &io::Error) -> String {
    match e.kind() == ErrorKind::UnexpectedEof {
        true => "tls read: the connection was cut before the peer ended it".to_string(),
        false => format!("tls read: {e}"),
    }
}

/// Resolve `host:port` and connect to the first address that answers.
fn open_socket(host: &str, port: u16, deadline: Option<Duration>) -> Result<TcpStream, String> {
    let target = format!("{host}:{port}");
    let addrs = target
        .to_socket_addrs()
        .map_err(|e| format!("tls connect: resolve {target}: {e}"))?;
    let mut last: Option<io::Error> = None;
    for addr in addrs {
        let attempt = match deadline {
            Some(d) => TcpStream::connect_timeout(&addr, d),
            None => TcpStream::connect(addr),
        };
        match attempt {
            Ok(s) => return Ok(s),
            Err(e) => last = Some(e),
        }
    }
    Err(match last {
        Some(e) => format!("tls connect {target}: {e}"),
        None => format!("tls connect {target}: no address resolved"),
    })
}

#[cfg(test)]
mod tests {
    use std::net::TcpListener;
    use std::thread;

    use super::*;

    #[test]
    fn test_client_config_never_installs_a_process_default_provider() {
        let _config = client_config();
        assert!(
            rustls::crypto::CryptoProvider::get_default().is_none(),
            "building the client config must not depend on, or install, the process default"
        );
    }

    #[test]
    fn test_a_host_that_is_not_a_server_name_is_refused_before_connecting() {
        // No socket is opened, so this answers instantly even though the
        // name could never resolve either.
        let Err(err) = TlsStream::connect("not a host name", 443, 100) else {
            panic!("a name with spaces is not a server name");
        };
        assert!(err.contains("not a valid server name"), "{err}");
    }

    #[test]
    fn test_connecting_to_a_closed_port_names_the_target() {
        // A port that was just bound and released refuses, where a fixed
        // well-known one may have a listener on the host running the test.
        let closed = TcpListener::bind("127.0.0.1:0")
            .and_then(|listener| listener.local_addr())
            .expect("the loopback interface binds an ephemeral port")
            .port();
        let Err(err) = TlsStream::connect("127.0.0.1", i32::from(closed), 500) else {
            panic!("a released port refuses a connection");
        };
        assert!(err.contains(&format!("127.0.0.1:{closed}")), "{err}");
    }

    /// The two values a bare `as u16` would turn into a different endpoint
    /// are refused before any socket is opened.
    #[test]
    fn test_connecting_with_an_unaddressable_port_is_refused() {
        for port in [-1, 65536] {
            let Err(err) = TlsStream::connect("127.0.0.1", port, 500) else {
                panic!("port {port} is not addressable");
            };
            assert!(
                err.contains(&format!("port {port} is outside 0..=65535")),
                "{err}"
            );
        }
    }

    /// A peer that takes the first bytes of the session and closes the socket
    /// has not ended the stream: no alert said so.
    #[test]
    fn test_a_read_cut_off_by_a_tcp_close_is_a_failure_and_not_an_end() {
        let listener = TcpListener::bind("127.0.0.1:0").expect("the loopback interface binds");
        let port = listener.local_addr().expect("a bound address").port();
        let peer = thread::spawn(move || {
            let (mut socket, _) = listener.accept().expect("the client connects");
            let mut hello = [0u8; 4096];
            socket.read(&mut hello).expect("the client speaks first")
        });

        let mut stream = TlsStream::connect("127.0.0.1", i32::from(port), 5000)
            .unwrap_or_else(|e| panic!("the peer accepts: {e}"));
        let answer = stream.read(&mut [0u8; 16]);

        assert!(peer.join().expect("the peer closes") > 0);
        let reason = answer.expect_err("a cut connection is not an end of stream");
        assert!(
            reason.contains("was cut before the peer ended it"),
            "{reason}"
        );
    }

    #[test]
    fn test_every_other_read_failure_keeps_its_own_reason() {
        for kind in [ErrorKind::ConnectionReset, ErrorKind::ConnectionAborted] {
            let reason = describe_read_failure(&io::Error::from(kind));
            assert!(!reason.contains("was cut before"), "{kind:?}: {reason}");
        }
    }

    #[test]
    fn test_the_root_store_is_not_empty() {
        // An empty store verifies nothing and would refuse every server,
        // which reads at the call site exactly like a network failure.
        assert!(!webpki_roots::TLS_SERVER_ROOTS.is_empty());
        assert!(Arc::ptr_eq(&client_config(), &client_config()));
    }
}
