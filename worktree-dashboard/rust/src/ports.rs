// SPDX-License-Identifier: MPL-2.0

//! Observes service ports: whether something answers on them, which process
//! listens there, and clearing a port by terminating its listeners.

use std::collections::HashMap;
use std::net::{Ipv4Addr, Ipv6Addr, SocketAddr};
use std::sync::Mutex;
use std::time::{Duration, Instant};

use listeners::{Protocol, SocketState};
use serde::Serialize;
use tokio::net::TcpStream;

/// How long a connection probe waits before calling a port closed.
const PROBE_TIMEOUT: Duration = Duration::from_millis(300);

/// Reports whether anything accepts TCP connections on `port` on the IPv4 or IPv6 loopback.
pub async fn is_open(port: u16) -> bool {
    for ip in [Ipv4Addr::LOCALHOST.into(), Ipv6Addr::LOCALHOST.into()] {
        let connect = TcpStream::connect(SocketAddr::new(ip, port));
        if matches!(
            tokio::time::timeout(PROBE_TIMEOUT, connect).await,
            Ok(Ok(_))
        ) {
            return true;
        }
    }
    false
}

/// Returns the PIDs listening on TCP `port` (IPv4 and IPv6), excluding the
/// dashboard itself. The lookup asks the OS directly through `listeners`, so
/// it spawns no `lsof`, `ss` or `netstat` and parses no tool output.
pub async fn listening_pids(port: u16) -> Result<Vec<u32>, String> {
    let own = std::process::id();
    let all = tokio::task::spawn_blocking(|| {
        listeners::get_all().map_err(|error| format!("listing listening sockets failed: {error}"))
    })
    .await
    .map_err(|error| error.to_string())??;
    let mut pids: Vec<u32> = all
        .into_iter()
        .filter(|listener| {
            listener.protocol == Protocol::TCP
                && listener.state == SocketState::Listen
                && listener.socket.port() == port
                && listener.process.pid != own
        })
        .map(|listener| listener.process.pid)
        .collect();
    pids.sort_unstable();
    pids.dedup();
    Ok(pids)
}

/// Listener PIDs by port, reused while that process lives so snapshots don't
/// list every socket on the machine each time.
#[derive(Default)]
pub struct ListenerCache {
    pids: Mutex<HashMap<u16, u32>>,
}

impl ListenerCache {
    /// Returns the listener PID on an open port, looking it up only when the
    /// port has no cached PID or the cached process has exited.
    pub async fn pid(&self, port: u16) -> Option<u32> {
        let cached = self.pids.lock().unwrap().get(&port).copied();
        if let Some(pid) = cached
            && process_alive(pid)
        {
            return Some(pid);
        }
        let pid = listening_pids(port)
            .await
            .ok()
            .and_then(|pids| pids.first().copied());
        let mut pids = self.pids.lock().unwrap();
        match pid {
            Some(pid) => pids.insert(port, pid),
            None => pids.remove(&port),
        };
        pid
    }

    /// Drops a port whose listener went away.
    pub fn forget(&self, port: u16) {
        self.pids.lock().unwrap().remove(&port);
    }
}

/// The processes terminated to clear a port.
#[derive(Debug, Clone, Default, Serialize)]
pub struct Evicted {
    /// Listeners sent a polite termination request.
    pub terminated: Vec<u32>,
    /// Listeners that had to be killed after ignoring it.
    pub forced: Vec<u32>,
}

/// Clears `port` by asking each listener to exit, then killing the ones that
/// don't within 4 seconds. Fails when the port stays busy or answers without a
/// listener the OS will name.
pub async fn evict(port: u16) -> Result<Evicted, String> {
    let pids = listening_pids(port).await?;
    if pids.is_empty() {
        if wait_until_free(port, Duration::from_secs(1)).await {
            return Ok(Evicted::default());
        }
        return Err(format!(
            "Port {port} is busy, but no listener PID was found"
        ));
    }
    for &pid in &pids {
        terminate(pid, false);
    }
    let mut forced = Vec::new();
    let mut freed = wait_until_free(port, Duration::from_secs(4)).await;
    if !freed {
        for &pid in &pids {
            terminate(pid, true);
            forced.push(pid);
        }
        freed = wait_until_free(port, Duration::from_secs(2)).await;
    }
    if !freed {
        return Err(format!("Port {port} is still busy after recycle eviction"));
    }
    Ok(Evicted {
        terminated: pids,
        forced,
    })
}

/// Polls until nothing answers on `port` or `timeout` elapses, returning whether it is free.
pub async fn wait_until_free(port: u16, timeout: Duration) -> bool {
    let deadline = Instant::now() + timeout;
    while Instant::now() < deadline {
        if !is_open(port).await {
            return true;
        }
        tokio::time::sleep(Duration::from_millis(150)).await;
    }
    !is_open(port).await
}

/// Reports whether a process with `pid` exists.
#[cfg(unix)]
pub fn process_alive(pid: u32) -> bool {
    use nix::errno::Errno;
    use nix::sys::signal::kill;
    use nix::unistd::Pid;
    let Ok(raw) = i32::try_from(pid) else {
        return false;
    };
    !matches!(kill(Pid::from_raw(raw), None), Err(Errno::ESRCH))
}

/// Reports whether a process with `pid` exists.
#[cfg(windows)]
pub fn process_alive(pid: u32) -> bool {
    std::process::Command::new("tasklist")
        .args(["/FI", &format!("PID eq {pid}"), "/NH"])
        .output()
        .is_ok_and(|output| String::from_utf8_lossy(&output.stdout).contains(&pid.to_string()))
}

/// Sends a process a termination request, or kills it with `force`. A process
/// that already exited is not an error.
#[cfg(unix)]
pub fn terminate(pid: u32, force: bool) {
    use nix::sys::signal::{Signal, kill};
    use nix::unistd::Pid;
    let Ok(raw) = i32::try_from(pid) else { return };
    let _ = kill(
        Pid::from_raw(raw),
        if force {
            Signal::SIGKILL
        } else {
            Signal::SIGTERM
        },
    );
}

/// Ends a process and its children, forcibly with `force`.
#[cfg(windows)]
pub fn terminate(pid: u32, force: bool) {
    let pid = pid.to_string();
    let mut args = vec!["/PID", pid.as_str(), "/T"];
    if force {
        args.push("/F");
    }
    let _ = std::process::Command::new("taskkill").args(args).output();
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Checks that a socket this test binds is reported open, but its PID is
    /// excluded because it is the dashboard's own process.
    #[tokio::test]
    async fn finds_listeners_but_not_itself() {
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let port = listener.local_addr().unwrap().port();
        assert!(is_open(port).await);
        assert_eq!(listening_pids(port).await.unwrap(), Vec::<u32>::new());
        drop(listener);
        assert!(wait_until_free(port, Duration::from_secs(1)).await);
    }

    /// Checks that a listener in another process is found by PID and evicted.
    #[cfg(unix)]
    #[tokio::test]
    async fn evicts_external_listener() {
        let port = {
            let probe = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
            probe.local_addr().unwrap().port()
        };
        let mut child = tokio::process::Command::new("python3")
            .args([
                "-c",
                &format!("import socket,time;s=socket.socket();s.bind(('127.0.0.1',{port}));s.listen();time.sleep(60)"),
            ])
            .kill_on_drop(true)
            .spawn()
            .expect("python3 is available");
        let pid = child.id().unwrap();
        let deadline = Instant::now() + Duration::from_secs(5);
        while !is_open(port).await && Instant::now() < deadline {
            tokio::time::sleep(Duration::from_millis(50)).await;
        }
        assert_eq!(listening_pids(port).await.unwrap(), vec![pid]);
        let evicted = evict(port).await.unwrap();
        assert_eq!(evicted.terminated, vec![pid]);
        assert!(child.wait().await.is_ok());
    }
}
