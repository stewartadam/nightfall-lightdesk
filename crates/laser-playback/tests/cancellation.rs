// SPDX-License-Identifier: MPL-2.0

/*
 * This Source Code Form is subject to the terms of the Mozilla Public
 * License, v. 2.0. If a copy of the MPL was not distributed with this
 * file, You can obtain one at https://mozilla.org/MPL/2.0/.
 */

//! Loopback-only fault injection for the TCP transport used by Ether Dream.
//! The peer never decodes commands. All traffic consists of inert filler bytes.
#![cfg(not(target_arch = "wasm32"))]

use std::{
    io::{self, Read, Write},
    net::{Ipv4Addr, TcpListener, TcpStream},
    sync::mpsc,
    thread,
    time::{Duration, Instant},
};

use nightfall_laser_playback::native::cancellation::TcpWatchdog;

const LIMIT: Duration = Duration::from_secs(3);
static FILLER: [u8; 32 * 1024] = [0; 32 * 1024];

/// Bind only to the kernel's ephemeral loopback port. Keep the unread peer
/// alive throughout cancellation to exclude a peer-initiated disconnect.
fn pair() -> (TcpStream, TcpStream) {
    let listener = TcpListener::bind((Ipv4Addr::LOCALHOST, 0)).unwrap();
    let writer = TcpStream::connect_timeout(&listener.local_addr().unwrap(), LIMIT).unwrap();
    (writer, listener.accept().unwrap().0)
}

/// Fill the outgoing queue until the kernel reports actual backpressure, then
/// restore blocking mode. The write timeout is a test failure backstop.
fn saturate(writer: &mut TcpStream) {
    writer.set_nonblocking(true).unwrap();
    let end = Instant::now() + LIMIT;
    loop {
        assert!(Instant::now() < end, "failed to saturate loopback");
        match writer.write(&FILLER) {
            Ok(count) => assert!(count > 0),
            Err(error) if error.kind() == io::ErrorKind::WouldBlock => break,
            Err(error) => panic!("loopback write failed: {error}"),
        }
    }
    writer.set_nonblocking(false).unwrap();
    writer.set_write_timeout(Some(LIMIT * 2)).unwrap();
}

/// Reproduce a stuck transport write independently of the publication thread.
/// The deadline must terminate it before the socket's own fallback timeout.
#[test]
fn watchdog_interrupts_blocked_write_without_publisher_activity() {
    let (mut writer, _peer) = pair();
    saturate(&mut writer);
    let interrupt = writer.try_clone().unwrap();
    let (started, ready) = mpsc::sync_channel(0);
    let (done, completion) = mpsc::channel();
    let worker = thread::spawn(move || {
        started.send(()).unwrap();
        let result = loop {
            if let Err(error) = writer.write_all(&FILLER) {
                break error.kind();
            }
        };
        done.send((Instant::now(), result)).unwrap();
    });
    ready.recv_timeout(LIMIT).unwrap();
    let deadline = Instant::now() + Duration::from_millis(250);
    let watchdog = TcpWatchdog::new(&interrupt, deadline).unwrap();
    let (finished, kind) = completion
        .recv_timeout(LIMIT)
        .expect("write did not unblock");
    assert!(finished >= deadline, "writer failed before expiry");
    assert!(!matches!(
        kind,
        io::ErrorKind::TimedOut | io::ErrorKind::WouldBlock
    ));
    watchdog.cancel().unwrap();
    worker.join().unwrap();
}

/// Manual cancellation must also wake a worker waiting on an absent reply
/// without waiting for the watchdog's automatic deadline.
#[test]
fn cancel_interrupts_waiting_for_feedback() {
    let (mut reader, _peer) = pair();
    reader.set_read_timeout(Some(LIMIT * 2)).unwrap();
    let watchdog = TcpWatchdog::new(&reader, Instant::now() + LIMIT * 3).unwrap();
    let (started, ready) = mpsc::sync_channel(0);
    let (done, completion) = mpsc::channel();
    let worker = thread::spawn(move || {
        started.send(()).unwrap();
        done.send(reader.read(&mut [0])).unwrap();
    });
    ready.recv_timeout(LIMIT).unwrap();
    assert!(matches!(
        completion.recv_timeout(Duration::from_millis(20)),
        Err(mpsc::RecvTimeoutError::Timeout)
    ));
    let start = Instant::now();
    watchdog.cancel().unwrap();
    let result = completion.recv_timeout(LIMIT).unwrap();
    assert!(start.elapsed() < LIMIT);
    match result {
        Ok(bytes) => assert_eq!(bytes, 0),
        Err(error) => assert!(!matches!(
            error.kind(),
            io::ErrorKind::TimedOut | io::ErrorKind::WouldBlock
        )),
    }
    worker.join().unwrap();
}

/// Replacing a session revokes every old handle, without shutting down a new
/// connection even if the operating system later reuses a file descriptor.
#[test]
fn superseded_session_cannot_resume() {
    let (mut old, _peer) = pair();
    let mut clone = old.try_clone().unwrap();
    let prior = TcpWatchdog::new(&old, Instant::now() + LIMIT).unwrap();
    let (mut replacement, _other_peer) = pair();
    let current = TcpWatchdog::new(&replacement, Instant::now() + LIMIT).unwrap();
    prior.cancel().unwrap();
    assert!(old.write_all(&[0]).is_err());
    assert!(clone.write_all(&[0]).is_err());
    replacement.write_all(&[0]).unwrap();
    drop(current);
    assert!(replacement.write_all(&[0]).is_err());
}

/// Never return an initially live socket to the worker for an expired lease.
#[test]
fn expired_setup_revokes_socket() {
    let (mut writer, _peer) = pair();
    assert!(
        matches!(TcpWatchdog::new(&writer, Instant::now()), Err(e) if e.kind() == io::ErrorKind::TimedOut)
    );
    assert!(writer.write_all(&[0]).is_err());
}
