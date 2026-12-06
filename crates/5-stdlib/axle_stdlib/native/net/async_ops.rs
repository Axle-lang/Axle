//! The parked `IoPollable` operations the socket futures register.
//!
//! # Pipeline role
//!
//! One type per async verb — accept, read, write — so the event loop can
//! attempt each in-flight operation once per round and park on its readiness.
//! The step functions they share with the eager paths stay in [`super::async_io`],
//! so the parked and eager halves cannot diverge on what a read or a write
//! attempt means.
//!
//! # Entry / exit invariants
//!
//! Entry: the operation owns its share of the descriptor and of the table it
//! was read from. Exit: `try_complete` answers `Some` exactly when the future
//! settles, and every terminal failure has already raised through the
//! exception slot.

use core::sync::atomic::Ordering;

use axle_runtime::coro::{IoPollable, PollInterest};
use axle_runtime::marshal::AxleString;

use super::async_io::{read_step, write_step, ReadStep, StreamShare, WriteStep};
use super::refusal::{self, Refusal, Subject};
use super::server_socket::AcceptTarget;
use super::socket::Socket;
use crate::native::handles;

/// Pending accept on a non-blocking listener.
pub(super) struct AcceptOp {
    pub(super) target: AcceptTarget,
}

impl IoPollable for AcceptOp {
    fn interest(&self) -> PollInterest {
        PollInterest {
            socket: self.target.listener.raw(),
            write: false,
        }
    }

    fn try_complete(&mut self) -> Option<i64> {
        if self.target.closed.load(Ordering::Acquire) {
            refusal::raise(Subject::AcceptAsync, Refusal::ServerSocketClosed);
            return Some(0);
        }
        match self.target.listener.accept() {
            Ok((sock, addr)) => {
                let socket = Socket::from_accepted(sock, addr);
                Some(handles::register_locked(socket))
            }
            Err(e) if e.is_would_block() => None,
            Err(e) => {
                refusal::raise(Subject::AcceptAsync, Refusal::Failed(&e));
                Some(0)
            }
        }
    }
}

/// Pending read: resolves to an AxleString of the next chunk.
pub(super) struct ReadOp {
    pub(super) on: StreamShare,
    /// Read buffer pre-allocated at `readAsync` time and reused across
    /// retries — no extra allocation per retry round.
    pub(super) buf: Vec<u8>,
}

impl IoPollable for ReadOp {
    fn interest(&self) -> PollInterest {
        self.on.interest(false)
    }

    fn try_complete(&mut self) -> Option<i64> {
        match read_step(&self.on, &mut self.buf) {
            ReadStep::Read(n) => {
                let read = self.buf.get(..n).unwrap_or(&[]);
                Some(AxleString::from_bytes(read).into_raw_i64())
            }
            ReadStep::Blocked => None,
            ReadStep::Failed => Some(0),
        }
    }
}

/// Pending write-all: keeps flushing until every byte landed.
pub(super) struct WriteOp {
    pub(super) on: StreamShare,
    pub(super) data: Vec<u8>,
    pub(super) written: usize,
}

impl IoPollable for WriteOp {
    fn interest(&self) -> PollInterest {
        self.on.interest(true)
    }

    fn try_complete(&mut self) -> Option<i64> {
        while self.written < self.data.len() {
            let chunk = self.data.get(self.written..).unwrap_or(&[]);
            match write_step(&self.on, chunk) {
                WriteStep::Wrote(0) => {
                    refusal::raise(Subject::WriteAsync, Refusal::PeerClosed);
                    return Some(0);
                }
                WriteStep::Wrote(n) => self.written += n,
                WriteStep::Failed => return Some(0),
                WriteStep::Blocked => return None,
            }
        }
        Some(0)
    }
}
