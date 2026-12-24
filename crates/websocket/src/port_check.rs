// SPDX-License-Identifier: MPL-2.0

/*
 * This Source Code Form is subject to the terms of the Mozilla Public
 * License, v. 2.0. If a copy of the MPL was not distributed with this
 * file, You can obtain one at https://mozilla.org/MPL/2.0/.
 */

//! Reserves the backend port, unless another program answers on it, before the engine starts.
//!
//! Binding alone can't tell. macOS lets one program listen on `127.0.0.1` while another listens on
//! every interface at the same port, and clients on this computer then reach either of them.

use std::{
    io::{Error, ErrorKind, Result},
    net::{Ipv4Addr, Ipv6Addr, SocketAddr, TcpListener, TcpStream},
    time::Duration,
};

/// How often a taken port is tried again, so a Nightfall that is still quitting can release it.
pub(crate) const PORT_RETRIES: u32 = 3;
/// Wait before each retry of a taken port.
pub(crate) const PORT_RETRY_INTERVAL: Duration = Duration::from_secs(1);
/// How often the port of a copy that agreed to quit is tried again; it saves and stops first.
const QUIT_RETRIES: u32 = 10;
const CONNECT_TIMEOUT: Duration = Duration::from_millis(250);

/// The backend port, held from the first check until the server listens on it.
///
/// Two copies that start together both find the port free if they only look. Holding it means the
/// second one learns that it is taken before it starts an engine.
#[derive(Debug)]
pub struct PortReservation(TcpListener);

impl PortReservation {
    /// Holds `port` on the loopback address without checking for programs on other addresses.
    pub(crate) fn loopback(port: u16) -> Result<Self> {
        TcpListener::bind((Ipv4Addr::LOCALHOST, port)).map(Self)
    }

    /// Turns the reservation into the server's loopback listener, without releasing the port.
    pub(crate) fn into_listener(self) -> Result<tokio::net::TcpListener> {
        self.0.set_nonblocking(true)?;
        tokio::net::TcpListener::from_std(self.0)
    }
}

/// Reserves `port` when no other program uses it on this computer.
///
/// Retries a taken port, so restarting Nightfall doesn't fail while the old one quits. A port that
/// stays taken returns [`ErrorKind::AddrInUse`], and other errors mean this computer refuses the
/// port. Port 0 reserves any free port.
pub fn reserve_port(port: u16) -> Result<PortReservation> {
    reserve_with_retries(port, PORT_RETRIES)
}

/// Reserves `port` like [`reserve_port`], but waits longer for a Nightfall that agreed to quit.
pub fn reserve_port_after_quit(port: u16) -> Result<PortReservation> {
    reserve_with_retries(port, QUIT_RETRIES)
}

/// Tries `port` once, and then up to `retries` more times while another program holds it.
fn reserve_with_retries(port: u16, retries: u32) -> Result<PortReservation> {
    for retry in 1..=retries {
        match try_reserve(port) {
            Err(error) if error.kind() == ErrorKind::AddrInUse => {
                tracing::warn!(%error, "Waiting for port {port}; retry {retry} of {retries}");
                std::thread::sleep(PORT_RETRY_INTERVAL);
            }
            result => return result,
        }
    }
    try_reserve(port)
}

/// Tries the port once: nothing may accept a connection at the addresses `localhost` stands for,
/// and the address every engine listens on must be free to bind.
fn try_reserve(port: u16) -> Result<PortReservation> {
    let loopback = [
        SocketAddr::from((Ipv4Addr::LOCALHOST, port)),
        SocketAddr::from((Ipv6Addr::LOCALHOST, port)),
    ];
    if port != 0
        && loopback
            .iter()
            .any(|address| TcpStream::connect_timeout(address, CONNECT_TIMEOUT).is_ok())
    {
        return Err(Error::new(
            ErrorKind::AddrInUse,
            format!("another program is already using port {port}"),
        ));
    }
    PortReservation::loopback(port)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A listener on every interface makes the port unavailable, although some systems would still
    /// let a second program bind the loopback address.
    #[test]
    fn port_held_on_every_interface_is_unavailable() {
        let holder = TcpListener::bind((Ipv4Addr::UNSPECIFIED, 0)).unwrap();
        let port = holder.local_addr().unwrap().port();

        let error = reserve_port(port).unwrap_err();

        assert_eq!(error.kind(), ErrorKind::AddrInUse);
    }

    /// A port released between retries is available, as when Nightfall restarts itself.
    #[test]
    fn port_released_between_retries_is_available() {
        let holder = TcpListener::bind((Ipv4Addr::LOCALHOST, 0)).unwrap();
        let port = holder.local_addr().unwrap().port();
        let release = std::thread::spawn(move || {
            std::thread::sleep(Duration::from_millis(300));
            drop(holder);
        });

        assert!(reserve_port(port).is_ok());
        release.join().unwrap();
    }

    /// A reserved port is unavailable to a second copy that starts before the first one serves it.
    #[test]
    fn reserved_port_is_unavailable_to_another_copy() {
        let reservation = reserve_port(0).unwrap();
        let port = reservation.0.local_addr().unwrap().port();

        let error = try_reserve(port).unwrap_err();

        assert_eq!(error.kind(), ErrorKind::AddrInUse);
    }
}
