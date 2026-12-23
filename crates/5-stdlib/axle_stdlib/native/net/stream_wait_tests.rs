//! A parked read or write, attempted by hand: what one attempt answers in every
//! state the socket can be in, against what the blocking verb answers there.

use std::sync::Arc;
use std::thread;
use std::time::Duration;

use axle_runtime::coro::IoPollable;

use super::*;
use crate::native::net::loopback::{self, fill, raised, ARRIVAL};
use crate::native::net::sys::Shutdown;

const FAILED: i32 = -1;
/// What a write leaves to send once the pipe is full.
const WRITTEN: usize = 4 * 1024 * 1024;

/// The two ends of a loopback connection, the first one non-blocking.
fn pair() -> (Arc<Sock>, Sock) {
    let ends = loopback::connect();
    ends.near.set_nonblocking(true).expect("non-blocking");
    (Arc::new(ends.near), ends.far)
}

fn reading(sock: &Arc<Sock>, room: &mut [u8]) -> ParkedRead {
    ParkedRead {
        sock: Arc::clone(sock),
        // SAFETY: each test keeps `room` until it drops the read.
        into: unsafe { Destination::new(room.as_mut_ptr(), room.len()) },
        failed: FAILED,
    }
}

fn writing(sock: &Arc<Sock>, bytes: &[u8]) -> ParkedWrite {
    ParkedWrite {
        sock: Arc::clone(sock),
        // SAFETY: each test keeps `bytes` until it drops the write.
        from: unsafe { Source::new(bytes.as_ptr(), bytes.len()) },
    }
}

/// Attempt `wait` until it ends, for as long as bytes may take to arrive.
fn ended(wait: &mut dyn IoPollable) -> Option<i64> {
    const ATTEMPTS: u32 = 50;
    (0..ATTEMPTS).find_map(|_| {
        let answer = wait.try_complete();
        if answer.is_none() {
            thread::sleep(ARRIVAL / 10);
        }
        answer
    })
}

#[test]
fn test_parked_read_fills_the_callers_buffer_once_bytes_arrive() {
    let (near, far) = pair();
    let mut room = [0u8; 8];
    let mut read = reading(&near, &mut room);
    assert_eq!(read.try_complete(), None, "nothing has arrived");
    assert!(!read.interest().write);

    far.send_all(b"hello").expect("the peer writes");
    assert_eq!(ended(&mut read), Some(5));
    drop(read);
    assert_eq!(&room, b"hello\0\0\0");
    assert!(!raised());
}

#[test]
fn test_parked_read_takes_no_more_than_its_room_and_leaves_the_rest() {
    let (near, far) = pair();
    far.send_all(b"abcdef").expect("the peer writes");
    let mut room = [0u8; 4];
    assert_eq!(ended(&mut reading(&near, &mut room)), Some(4));
    assert_eq!(&room, b"abcd");
    assert_eq!(ended(&mut reading(&near, &mut room)), Some(2));
    assert_eq!(&room, b"efcd", "the bytes past the count are left alone");
}

#[test]
fn test_parked_read_answers_zero_at_each_end_of_stream() {
    let (near, far) = pair();
    let mut room = [0u8; 4];
    far.shutdown(Shutdown::Write)
        .expect("the peer ends its side");
    assert_eq!(ended(&mut reading(&near, &mut room)), Some(0), "the peer's");

    let (near, _far) = pair();
    let mut read = reading(&near, &mut room);
    assert_eq!(read.try_complete(), None);
    near.mark_read_closed();
    let _ = near.shutdown(Shutdown::Read);
    assert_eq!(ended(&mut read), Some(0), "the owner's");
    assert!(!raised(), "an end of stream raises nothing");
}

/// A failure is a raise beside the failure value; the raise a worker already
/// armed is kept, not replaced.
#[test]
fn test_a_failed_read_raises_beside_its_failure_value() {
    assert_eq!(count_or_raise(Ok(3), FAILED), 3);
    assert!(!raised());
    let failure = AxleError::Network("reset".into());
    assert_eq!(count_or_raise(Err(failure), FAILED), FAILED);
    assert!(raised());
    assert_eq!(
        count_or_raise(Err(AxleError::AlreadyRaised), FAILED),
        FAILED
    );
    assert!(!raised(), "the worker's raise is the only one");
}

/// The write stops where the kernel does and resumes at that byte: what the peer
/// reads is the source, whole and in order.
#[test]
fn test_parked_write_resumes_where_the_kernel_stopped() {
    let (near, far) = pair();
    let ahead = fill(&near);
    let bytes: Vec<u8> = (0..WRITTEN).map(|at| (at % 251) as u8).collect();

    let mut write = writing(&near, &bytes);
    assert!(write.interest().write);
    assert_eq!(write.try_complete(), None, "the pipe is full");

    let peer = thread::spawn(move || {
        let mut got = Vec::with_capacity(ahead + WRITTEN);
        let mut chunk = vec![0u8; 1024 * 1024];
        while got.len() < ahead + WRITTEN {
            match far.recv(&mut chunk).expect("the peer reads") {
                0 => break,
                read => got.extend_from_slice(&chunk[..read]),
            }
        }
        got
    });
    while write.try_complete().is_none() {
        thread::sleep(Duration::from_millis(1));
    }
    let got = peer.join().expect("the peer ends");
    assert!(got[ahead..] == bytes, "bytes were lost or moved");
    assert!(!raised());
}

#[test]
fn test_parked_write_on_a_side_its_owner_closed_raises() {
    let (near, _far) = pair();
    fill(&near);
    let bytes = vec![7u8; WRITTEN];
    let mut write = writing(&near, &bytes);
    assert_eq!(write.try_complete(), None, "the pipe is full");

    near.mark_write_closed();
    let _ = near.shutdown(Shutdown::Write);
    assert_eq!(ended(&mut write), Some(0), "the wait is over");
    assert!(raised(), "and the write did not land");
}

#[test]
fn test_an_empty_write_is_over_at_once() {
    let (near, _far) = pair();
    assert_eq!(writing(&near, &[]).try_complete(), Some(0));
    assert!(!raised());
}

/// Both doors answer the same count and leave the same bytes, for every size
/// around the room's.
#[test]
fn test_blocking_and_parked_reads_agree_on_every_size() {
    const ROOM: usize = 6;
    for sent in 1..=2 * ROOM {
        let payload: Vec<u8> = (1..=sent as u8).collect();
        let answers = [true, false].map(|parked| {
            let (near, far) = pair();
            far.send_all(&payload).expect("the peer writes");
            thread::sleep(ARRIVAL);
            let mut room = [0u8; ROOM];
            let count = match parked {
                true => ended(&mut reading(&near, &mut room)),
                false => {
                    // SAFETY: `room` outlives the call.
                    let into = unsafe { Destination::new(room.as_mut_ptr(), ROOM) };
                    read(&near, into).ok().map(|count| count as i64)
                }
            };
            (count, room)
        });
        assert_eq!(answers[0], answers[1], "{sent} bytes sent");
        assert_eq!(answers[0].0, Some(sent.min(ROOM) as i64));
    }
}

/// A limit is counted by a worker, so the socket says it has one, and stops
/// saying so once it is lifted.
#[test]
fn test_a_wait_limit_is_seen_until_it_is_lifted() {
    let (near, _far) = pair();
    assert!(!near.has_wait_limit());
    near.set_timeouts(Some(Duration::from_millis(20)))
        .expect("a limit");
    assert!(near.has_wait_limit());

    let mut room = [0u8; 4];
    // SAFETY: `room` outlives the call.
    let into = unsafe { Destination::new(room.as_mut_ptr(), room.len()) };
    assert!(
        read(&near, into).is_err(),
        "nothing arrives before the limit"
    );

    near.set_timeouts(None).expect("no limit");
    assert!(!near.has_wait_limit());
}
