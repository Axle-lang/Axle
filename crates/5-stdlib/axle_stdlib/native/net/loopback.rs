//! A connection held by both ends, for the tests that attempt a wait by hand.

use std::thread;
use std::time::Duration;

use axle_runtime::exception;

use super::addr::{IpAddr, SocketAddr};
use super::sys::Sock;

/// How long bytes sent over the loopback may take to arrive.
pub(super) const ARRIVAL: Duration = Duration::from_millis(50);

/// The two ends of one connection, both blocking.
pub(super) struct Loopback {
    pub(super) near: Sock,
    pub(super) far: Sock,
    pub(super) far_addr: SocketAddr,
}

pub(super) fn connect() -> Loopback {
    const BACKLOG: i32 = 4;

    let any = SocketAddr::new(IpAddr::V4([127, 0, 0, 1]), 0);
    let listener = Sock::bind_listen(&any, BACKLOG).expect("bind a loopback listener");
    let bound = listener.local_addr().expect("the bound address");
    let near = Sock::connect_timeout(&bound, Duration::from_secs(5)).expect("connect");
    let (far, far_addr) = listener.accept().expect("accept");
    Loopback {
        near,
        far,
        far_addr,
    }
}

/// Send zeros until the kernel refuses more, and answer how many it took.
///
/// Winsock takes a buffer of any size whole while its own is empty, so only a
/// pipe filled first makes a write park. What the peer's side was still pulling
/// in is waited for before the refusal is believed.
pub(super) fn fill(sock: &Sock) -> usize {
    let chunk = [0u8; 64 * 1024];
    let mut taken = 0;
    loop {
        let mut progressed = false;
        while let Some(sent) = taken_by_the_kernel(sock, &chunk) {
            taken += sent;
            progressed = true;
        }
        if !progressed {
            return taken;
        }
        thread::sleep(ARRIVAL);
    }
}

/// How much of `chunk` the kernel took, `None` when it has no room.
fn taken_by_the_kernel(sock: &Sock, chunk: &[u8]) -> Option<usize> {
    match sock.send(chunk) {
        Ok(sent) => Some(sent),
        Err(refused) => {
            assert!(refused.is_would_block(), "{refused}");
            None
        }
    }
}

/// Whether a raise was armed on this thread; it is taken and freed.
pub(super) fn raised() -> bool {
    // SAFETY: the take hands this thread's armed exception, or null, to this
    // frame, and the free releases it once.
    unsafe {
        let armed = exception::axle_has_exception();
        exception::axle_exception_free(exception::axle_take_exception());
        armed
    }
}
