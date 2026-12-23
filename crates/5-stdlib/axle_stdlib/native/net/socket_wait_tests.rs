//! `read` and `write` through both of their waits: the one on a stack and the
//! one a machine parks, attempted here by hand. Each answers the other's words.

use std::thread;

use super::*;
use crate::native::net::loopback::{self, fill, raised, ARRIVAL};
use crate::native::net::sys::Shutdown;

/// More than any platform's socket buffers hold together.
const MORE_THAN_THE_KERNEL_TAKES: usize = 64 * 1024 * 1024;
/// Room enough for every payload these reads are sent.
const ROOM: i32 = 16;

/// The two waits a verb has.
#[derive(Clone, Copy, Debug)]
enum Door {
    Stack,
    Machine,
}

const DOORS: [Door; 2] = [Door::Stack, Door::Machine];

/// A connected `Socket` and the far end of its connection.
fn pair() -> (Socket, Sock) {
    let ends = loopback::connect();
    (Socket::from_accepted(ends.near, ends.far_addr), ends.far)
}

fn asked(socket: &Socket, max: i32) -> TextRead {
    let connection = Connection::of(socket, Subject::Read).expect("a connected socket");
    TextRead::new(connection, max)
}

/// The read as a machine parks it.
fn parked(mut asked: TextRead) -> ParkedText {
    stream_wait::make_nonblocking(&asked.connection.sock).expect("non-blocking");
    let into = asked.destination();
    ParkedText { asked, into }
}

/// The text a parked read settled with, or `None` when it raised.
fn settled(read: &mut ParkedText) -> Option<String> {
    const ATTEMPTS: u32 = 50;
    let word = (0..ATTEMPTS)
        .find_map(|_| {
            let answer = read.try_complete();
            if answer.is_none() {
                thread::sleep(ARRIVAL / 10);
            }
            answer
        })
        .expect("the read ends");
    if raised() {
        return None;
    }
    // SAFETY: a parked read that raised nothing answers the string it built.
    let text = unsafe { core::mem::transmute::<i64, AxleString>(word) };
    Some(text.as_str().to_string())
}

/// What `door` answers for a read of `max`, `None` for a refusal.
fn read_through(door: Door, socket: &Socket, max: i32) -> Option<String> {
    match door {
        Door::Stack => {
            let answer = asked(socket, max).wait();
            let text = answer.ok().map(|text| text.as_str().to_string());
            match raised() {
                true => None,
                false => text,
            }
        }
        Door::Machine => settled(&mut parked(asked(socket, max))),
    }
}

#[test]
fn test_read_data_already_there_answers_it_through_both_waits() {
    for door in DOORS {
        let (socket, far) = pair();
        far.send_all(b"hello").expect("the peer writes");
        thread::sleep(ARRIVAL);
        let text = read_through(door, &socket, ROOM);
        assert_eq!(text.as_deref(), Some("hello"), "{door:?}");
    }
}

#[test]
fn test_read_data_arriving_later_is_waited_for() {
    for door in DOORS {
        let (socket, far) = pair();
        let peer = thread::spawn(move || {
            thread::sleep(ARRIVAL);
            far.send_all(b"late").expect("the peer writes");
            far
        });
        let text = read_through(door, &socket, ROOM);
        assert_eq!(text.as_deref(), Some("late"), "{door:?}");
        drop(peer.join().expect("the peer ends"));
    }
}

#[test]
fn test_read_after_the_peer_closed_is_the_empty_string() {
    for door in DOORS {
        let (socket, far) = pair();
        far.shutdown(Shutdown::Write)
            .expect("the peer ends its side");
        let text = read_through(door, &socket, ROOM);
        assert_eq!(text.as_deref(), Some(""), "{door:?}");
    }
}

#[test]
fn test_read_max_zero_or_negative_reads_one_byte() {
    for door in DOORS {
        for max in [0, -7, i32::MIN] {
            let (socket, far) = pair();
            far.send_all(b"xy").expect("the peer writes");
            thread::sleep(ARRIVAL);
            let text = read_through(door, &socket, max);
            assert_eq!(text.as_deref(), Some("x"), "{door:?} {max}");
        }
    }
}

#[test]
fn test_read_huge_max_is_clamped_to_the_ceiling() {
    let (socket, _far) = pair();
    assert_eq!(
        asked(&socket, i32::MAX).room.len(),
        SOCKET_READ_MAX_BYTES as usize
    );
}

#[test]
fn test_read_refuses_a_nul_in_the_payload() {
    for door in DOORS {
        let (socket, far) = pair();
        far.send_all(b"a\0b").expect("the peer writes");
        thread::sleep(ARRIVAL);
        assert_eq!(read_through(door, &socket, ROOM), None, "{door:?}");
    }
}

#[test]
fn test_read_and_write_on_an_unconnected_socket_are_refused() {
    let socket = Socket::new("127.0.0.1", 9);
    for verb in [Subject::Read, Subject::Write] {
        let refused = Connection::of(&socket, verb).err().map(|e| e.to_string());
        assert_eq!(refused, Some(not_connected(verb).to_string()));
    }
}

#[test]
fn test_read_of_a_socket_closed_before_the_wait_raises() {
    for door in DOORS {
        let (mut socket, _far) = pair();
        let read = asked(&socket, ROOM);
        socket.close().expect("close is infallible");
        let answered = match door {
            Door::Stack => read.wait().is_ok(),
            Door::Machine => settled(&mut parked(read)).is_some(),
        };
        assert!(!answered, "{door:?}: a local close is not an end of stream");
    }
}

#[test]
fn test_close_during_a_read_on_a_stack_raises() {
    let (mut socket, _far) = pair();
    let read = asked(&socket, ROOM);
    let waiting = thread::spawn(move || read.wait().map(|_| ()).map_err(|e| e.to_string()));
    thread::sleep(ARRIVAL);
    socket.close().expect("close is infallible");
    let answer = waiting.join().expect("the reader ends");
    let closed = network_refusal(Subject::Read, Refusal::SocketClosed);
    assert_eq!(answer, Err(closed.to_string()));
}

#[test]
fn test_close_during_a_parked_read_raises() {
    let (mut socket, _far) = pair();
    let mut read = parked(asked(&socket, ROOM));
    assert_eq!(read.try_complete(), None, "nothing has arrived");
    socket.close().expect("close is infallible");
    assert_eq!(settled(&mut read), None);
}

#[test]
fn test_read_time_limit_that_expires_is_refused() {
    let (mut socket, _far) = pair();
    socket
        .set_timeout_millis(20)
        .expect("a connected socket accepts a limit");
    assert!(asked(&socket, ROOM).wait().is_err());
}

#[test]
fn test_write_of_nothing_is_over_at_once_through_both_waits() {
    let (socket, _far) = pair();
    let connection = Connection::of(&socket, Subject::Write).expect("connected");
    assert!(write_all(connection, &[]).is_ok());
    let connection = Connection::of(&socket, Subject::Write).expect("connected");
    assert!(start_write(connection, &[]).is_ok());
    assert!(!raised());
}

#[test]
fn test_write_larger_than_the_kernel_takes_arrives_whole() {
    let (socket, far) = pair();
    let bytes = vec![5u8; MORE_THAN_THE_KERNEL_TAKES];
    let peer = thread::spawn(move || {
        thread::sleep(ARRIVAL);
        let mut got = 0;
        let mut chunk = vec![0u8; 1024 * 1024];
        while got < MORE_THAN_THE_KERNEL_TAKES {
            match far.recv(&mut chunk).expect("the peer reads") {
                0 => break,
                read => got += read,
            }
        }
        got
    });
    let connection = Connection::of(&socket, Subject::Write).expect("connected");
    write_all(connection, &bytes).expect("the write lands");
    assert_eq!(
        peer.join().expect("the peer ends"),
        MORE_THAN_THE_KERNEL_TAKES
    );
}

#[test]
fn test_write_after_close_is_refused() {
    let (mut socket, _far) = pair();
    let connection = Connection::of(&socket, Subject::Write).expect("connected");
    socket.close().expect("close is infallible");
    let refused = network_refusal(Subject::Write, Refusal::AlreadyClosed);
    assert_eq!(
        write_all(connection, b"late").err().map(|e| e.to_string()),
        Some(refused.to_string())
    );
}

#[test]
fn test_close_during_a_write_on_a_stack_raises() {
    let (mut socket, _far) = pair();
    let connection = Connection::of(&socket, Subject::Write).expect("connected");
    stream_wait::make_nonblocking(&connection.sock).expect("non-blocking");
    fill(&connection.sock);
    let waiting = thread::spawn(move || {
        let bytes = vec![7u8; MORE_THAN_THE_KERNEL_TAKES];
        write_all(connection, &bytes).is_err()
    });
    thread::sleep(ARRIVAL);
    socket.close().expect("close is infallible");
    assert!(waiting.join().expect("the writer ends"));
}
