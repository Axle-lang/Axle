//! The in-flight connect — `connectAsync`'s pending half.
//!
//! # Pipeline role
//!
//! One strategy on every platform: the connect is started non-blocking and
//! becomes a reactor future watched for writability, so the event loop's
//! thread parks on it alongside every other pending operation and never
//! blocks on a handshake. That is the same readiness protocol accept, read
//! and write already ride, and it needs no operating system named here —
//! starting the connect and reading its verdict are both [`super::sys`]'s.
//!
//! # Entry / exit invariants
//!
//! Entry: `addr` is numeric. The caller has already established that no name
//! lookup is owed, because a lookup may not run on the event-loop thread.
//!
//! Exit: the future settles exactly once, and the socket is owned by the
//! pending operation until it lands — an abandoned connect closes its own
//! descriptor. Writability alone is never read as success: a refused
//! connection reports through the same readiness, so the verdict is always
//! the socket's own pending error.

use axle_runtime::coro::{register_io_eager, IoPollable, PollInterest};
use axle_runtime::marshal::AxleException;

use super::addr::SocketAddr;
use super::async_io::install_connected_stream;
use super::sys::{Sock, SysError};

/// Start the connect and register the reactor future.
pub(in crate::native::net) fn register_connect(socket_handle: i64, addr: SocketAddr) -> i64 {
    match Sock::begin_connect(&addr) {
        Ok(pending) => register_io_eager(Box::new(ConnectOp {
            socket_handle,
            pending: Some(pending),
        })),
        Err(e) => {
            AxleException::io_exception(&failure(&e));
            0
        }
    }
}

/// One wording for a connect that did not land, so the three sites below
/// cannot describe the same failure two ways.
fn failure(e: &SysError) -> String {
    format!("connectAsync: {}", e)
}

/// In-flight non-blocking connect: watched writable, then the socket's own
/// pending error decides whether the handshake landed.
struct ConnectOp {
    socket_handle: i64,
    pending: Option<Sock>,
}

impl IoPollable for ConnectOp {
    fn interest(&self) -> PollInterest {
        PollInterest {
            socket: self.pending.as_ref().map(|s| s.raw()).unwrap_or_default(),
            write: true,
        }
    }

    fn try_complete(&mut self) -> Option<i64> {
        let sock = self.pending.as_ref()?;
        match sock.take_error() {
            Ok(None) => {}
            Ok(Some(code)) => {
                AxleException::io_exception(&failure(&SysError::Os(code)));
                self.pending = None;
                return Some(0);
            }
            Err(e) => {
                AxleException::io_exception(&failure(&e));
                self.pending = None;
                return Some(0);
            }
        }
        match sock.is_connected() {
            // Still in flight — come back on the next readiness.
            Ok(false) => None,
            Ok(true) => {
                let sock = self.pending.take()?;
                if !install_connected_stream(self.socket_handle, sock) {
                    AxleException::io_exception("connectAsync: socket handle vanished");
                }
                Some(0)
            }
            Err(e) => {
                AxleException::io_exception(&failure(&e));
                self.pending = None;
                Some(0)
            }
        }
    }
}
