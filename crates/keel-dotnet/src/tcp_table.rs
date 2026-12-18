//! Who listens on which TCP port, from the tables of Windows.

use std::io;

use windows_sys::Win32::Foundation::{ERROR_INSUFFICIENT_BUFFER, NO_ERROR};
use windows_sys::Win32::NetworkManagement::IpHelper::{
    GetExtendedTcpTable, MIB_TCP6ROW_OWNER_PID, MIB_TCP6TABLE_OWNER_PID, MIB_TCPROW_OWNER_PID,
    MIB_TCPTABLE_OWNER_PID, TCP_TABLE_OWNER_PID_LISTENER,
};
use windows_sys::Win32::Networking::WinSock::{AF_INET, AF_INET6};

/// The process and port of every listening socket, IPv4 and IPv6.
pub fn listeners() -> io::Result<Vec<(u32, u16)>> {
    // The port is in network order in the low half of the field.
    let port = |field: u32| u16::from_be(field as u16);
    let mut found = Vec::new();

    let buffer = table(AF_INET.into())?;
    let v4 = buffer.as_ptr().cast::<MIB_TCPTABLE_OWNER_PID>();
    // SAFETY: Windows filled the buffer with a count and that many rows.
    let rows = unsafe {
        std::slice::from_raw_parts(
            (&raw const (*v4).table).cast::<MIB_TCPROW_OWNER_PID>(),
            (*v4).dwNumEntries as usize,
        )
    };
    found.extend(
        rows.iter()
            .map(|row| (row.dwOwningPid, port(row.dwLocalPort))),
    );

    let buffer = table(AF_INET6.into())?;
    let v6 = buffer.as_ptr().cast::<MIB_TCP6TABLE_OWNER_PID>();
    // SAFETY: as above.
    let rows = unsafe {
        std::slice::from_raw_parts(
            (&raw const (*v6).table).cast::<MIB_TCP6ROW_OWNER_PID>(),
            (*v6).dwNumEntries as usize,
        )
    };
    found.extend(
        rows.iter()
            .map(|row| (row.dwOwningPid, port(row.dwLocalPort))),
    );
    Ok(found)
}

/// `u32` elements for the alignment of the tables.
fn table(family: u32) -> io::Result<Vec<u32>> {
    let mut size = 0;
    let mut buffer: Vec<u32> = vec![0];
    loop {
        // SAFETY: `size` is what the buffer holds, or zero on the first call,
        // and nothing is written beyond it.
        let result = unsafe {
            GetExtendedTcpTable(
                buffer.as_mut_ptr().cast(),
                &mut size,
                0,
                family,
                TCP_TABLE_OWNER_PID_LISTENER,
                0,
            )
        };
        match result {
            NO_ERROR => return Ok(buffer),
            // Also when sockets were opened since the last call.
            ERROR_INSUFFICIENT_BUFFER => buffer.resize((size as usize).div_ceil(4), 0),
            error => return Err(io::Error::from_raw_os_error(error as i32)),
        }
    }
}

#[cfg(all(test, windows))]
mod tests {
    #[test]
    fn finds_an_own_socket() {
        for address in ["127.0.0.1:0", "[::1]:0"] {
            let socket = std::net::TcpListener::bind(address).unwrap();
            let port = socket.local_addr().unwrap().port();
            let found = super::listeners().unwrap();
            assert!(found.contains(&(std::process::id(), port)), "{address}");
        }
    }
}
