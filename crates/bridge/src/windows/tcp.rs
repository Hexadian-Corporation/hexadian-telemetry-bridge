use std::{
    io,
    net::{Ipv4Addr, SocketAddrV4},
    os::windows::io::AsRawSocket,
};

use tokio::net::{TcpListener, TcpSocket};
use windows_sys::Win32::{
    Foundation::{ERROR_INSUFFICIENT_BUFFER, NO_ERROR},
    NetworkManagement::IpHelper::{
        GetExtendedTcpTable, MIB_TCP_STATE_ESTAB, MIB_TCP_STATE_LISTEN, MIB_TCPROW_OWNER_PID,
        TCP_TABLE_OWNER_PID_ALL,
    },
    Networking::WinSock::{AF_INET, SO_EXCLUSIVEADDRUSE, SOCKET_ERROR, SOL_SOCKET, setsockopt},
};

/// Listens on this port of `127.0.0.1`, which no other program can share.
pub fn bind_exclusive(port: u16) -> io::Result<TcpListener> {
    let socket = TcpSocket::new_v4()?;
    let on = 1_i32;
    // SAFETY: the socket is open and the option is a 4-byte integer that lives through the call.
    let set = unsafe {
        setsockopt(
            socket.as_raw_socket() as usize,
            SOL_SOCKET,
            SO_EXCLUSIVEADDRUSE,
            (&raw const on).cast(),
            4,
        )
    };
    if set == SOCKET_ERROR {
        return Err(io::Error::last_os_error());
    }
    socket.bind(SocketAddrV4::new(Ipv4Addr::LOCALHOST, port).into())?;
    socket.listen(64)
}

/// Windows does not give the number of a process to another while a socket that it made is open, even if
/// it ended and another process holds the socket.
struct Row {
    state: u32,
    local: SocketAddrV4,
    remote: SocketAddrV4,
    process: u32,
}

/// The process that made the socket that listens on this port and would receive a connection to `127.0.0.1`.
pub fn listener(port: u16) -> Option<u32> {
    let listening = |address: Ipv4Addr| {
        rows()
            .find(|row| {
                row.state == MIB_TCP_STATE_LISTEN as u32
                    && row.local == SocketAddrV4::new(address, port)
            })
            .map(|row| row.process)
    };
    listening(Ipv4Addr::LOCALHOST).or_else(|| listening(Ipv4Addr::UNSPECIFIED))
}

/// The process that holds the end `local` of an open connection with `remote`.
pub fn connected(local: SocketAddrV4, remote: SocketAddrV4) -> Option<u32> {
    rows()
        .find(|row| {
            row.state == MIB_TCP_STATE_ESTAB as u32 && row.local == local && row.remote == remote
        })
        .map(|row| row.process)
}

/// The addresses where a process listens or is connected.
pub fn tcp_ends(process: u32) -> Vec<SocketAddrV4> {
    rows()
        .filter(|row| row.process == process)
        .map(|row| row.local)
        .collect()
}

/// The table of IPv4 connections; empty if Windows does not give it, so every check fails closed.
fn rows() -> impl Iterator<Item = Row> {
    table().unwrap_or_default().into_iter().map(|row| Row {
        state: row.dwState,
        local: address(row.dwLocalAddr, row.dwLocalPort),
        remote: address(row.dwRemoteAddr, row.dwRemotePort),
        process: row.dwOwningPid,
    })
}

fn address(ip: u32, port: u32) -> SocketAddrV4 {
    // Both are in network order inside a little-endian integer; the port uses its low half.
    let [high, low, ..] = port.to_le_bytes();
    SocketAddrV4::new(
        Ipv4Addr::from(ip.to_le_bytes()),
        u16::from_be_bytes([high, low]),
    )
}

fn table() -> Option<Vec<MIB_TCPROW_OWNER_PID>> {
    let mut size = 64 * 1024_u32;
    // The table can grow between two calls.
    for _ in 0..8 {
        let mut buffer = vec![0_u32; (size as usize).div_ceil(4)];
        // SAFETY: the buffer is writable for `size` bytes.
        let result = unsafe {
            GetExtendedTcpTable(
                buffer.as_mut_ptr().cast(),
                &raw mut size,
                0,
                u32::from(AF_INET),
                TCP_TABLE_OWNER_PID_ALL,
                0,
            )
        };
        match result {
            NO_ERROR => {
                let count = *buffer.first()? as usize;
                let rows = buffer.get(1..)?;
                if count * size_of::<MIB_TCPROW_OWNER_PID>() > size_of_val(rows) {
                    return None;
                }
                // SAFETY: after the count there are `count` rows, checked to be inside the buffer;
                // a row holds only 32-bit integers, so any bytes are valid and aligned.
                let rows = unsafe { std::slice::from_raw_parts(rows.as_ptr().cast(), count) };
                return Some(rows.to_vec());
            }
            ERROR_INSUFFICIENT_BUFFER => size += 16 * 1024,
            _ => return None,
        }
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn the_port_is_not_shared() {
        let first = bind_exclusive(0).unwrap();
        let address = first.local_addr().unwrap();
        assert!(address.ip().is_loopback());
        assert!(bind_exclusive(address.port()).is_err());
        let sharing = TcpSocket::new_v4().unwrap();
        sharing.set_reuseaddr(true).unwrap();
        assert!(sharing.bind(address).is_err());
    }
}
