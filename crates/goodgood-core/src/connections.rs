//! TCP and UDP endpoints with their owning process (what `netstat -ano` shows).

use std::collections::HashSet;
use std::net::{IpAddr, Ipv4Addr, Ipv6Addr};

use serde::Serialize;
use windows::Win32::Foundation::{ERROR_INSUFFICIENT_BUFFER, NO_ERROR};
use windows::Win32::NetworkManagement::IpHelper::{
    GetExtendedTcpTable, GetExtendedUdpTable, MIB_TCP_STATE_DELETE_TCB, MIB_TCP6ROW_OWNER_PID,
    MIB_TCPROW_LH, MIB_TCPROW_LH_0, MIB_TCPROW_OWNER_PID, MIB_UDP6ROW_OWNER_PID,
    MIB_UDPROW_OWNER_PID, SetTcpEntry, TCP_TABLE_OWNER_PID_ALL, UDP_TABLE_OWNER_PID,
};
use windows::Win32::Networking::WinSock::{AF_INET, AF_INET6};

use crate::actions::ActionError;
use crate::tr;
use crate::util::AlignedBuf;

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Connection {
    /// `tcp` | `udp`
    pub protocol: &'static str,
    pub ipv6: bool,
    pub local_address: String,
    pub local_port: u16,
    /// None for listening TCP sockets and for UDP.
    pub remote_address: Option<String>,
    pub remote_port: Option<u16>,
    /// TCP only: `listen` | `established` | `synSent` | `synReceived` | `finWait1` |
    /// `finWait2` | `closeWait` | `closing` | `lastAck` | `timeWait` | `closed`
    pub state: Option<&'static str>,
    pub pid: u32,
    /// `listen` | `inbound` | `outbound` | `loopback` | `bound`
    pub direction: &'static str,
    /// `any` | `loopback` | `private` | `public`
    pub scope: &'static str,
    /// A well-known service at the endpoint's port, when one is known.
    pub service: Option<&'static str>,
}

impl Connection {
    /// The connections the close action can reset: IPv4 TCP connections that
    /// are established. Windows offers no close for IPv6 or UDP sockets.
    pub fn closable_tcp(&self) -> bool {
        self.protocol == "tcp" && !self.ipv6 && self.state == Some("established")
    }
}

/// One socket a process listens on: a listening TCP socket or a bound UDP
/// endpoint.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ListeningPort {
    /// `tcp` | `udp`
    pub protocol: &'static str,
    pub ipv6: bool,
    pub address: String,
    pub port: u16,
}

pub fn list() -> Vec<Connection> {
    read().0
}

/// Listening TCP and bound UDP endpoints by owning process, deduplicated by
/// protocol, address and port. Reading each table once is cheap enough to run
/// only while the listening-ports column is shown.
pub fn listening_ports() -> std::collections::HashMap<u32, Vec<ListeningPort>> {
    summarize_listening(&read().0)
}

/// The listening endpoints of each process in `connections`, keeping their
/// order and dropping exact duplicates (such as a wildcard and a loopback
/// listener on the same address family).
pub fn summarize_listening(
    connections: &[Connection],
) -> std::collections::HashMap<u32, Vec<ListeningPort>> {
    let mut by_pid: std::collections::HashMap<u32, Vec<ListeningPort>> =
        std::collections::HashMap::new();
    for connection in connections {
        let listening = match connection.protocol {
            "tcp" => connection.state == Some("listen"),
            "udp" => true,
            _ => false,
        };
        if !listening {
            continue;
        }
        let entry = ListeningPort {
            protocol: connection.protocol,
            ipv6: connection.ipv6,
            address: connection.local_address.clone(),
            port: connection.local_port,
        };
        let list = by_pid.entry(connection.pid).or_default();
        if !list.contains(&entry) {
            list.push(entry);
        }
    }
    by_pid
}

/// `list` for callers that must not mistake a missing table for no endpoints:
/// `None` when any of the four could not be read.
pub fn list_all_tables() -> Option<Vec<Connection>> {
    let (out, tables) = read();
    complete(out, tables)
}

fn read() -> (Vec<Connection>, [bool; 4]) {
    let mut out = Vec::new();
    let tables = [
        tcp4(&mut out),
        tcp6(&mut out),
        udp4(&mut out),
        udp6(&mut out),
    ];
    classify(&mut out);
    (out, tables)
}

fn complete(out: Vec<Connection>, tables: [bool; 4]) -> Option<Vec<Connection>> {
    tables.iter().all(|&read| read).then_some(out)
}

/// Fills the derived fields once every table has been read: an accepted
/// connection is told apart from an outgoing one by the process's listeners.
fn classify(out: &mut [Connection]) {
    let listening: HashSet<(u32, u16)> = out
        .iter()
        .filter(|connection| connection.protocol == "tcp" && connection.state == Some("listen"))
        .map(|connection| (connection.pid, connection.local_port))
        .collect();
    for connection in out {
        let direction = if connection.protocol == "udp" {
            "bound"
        } else if connection.state == Some("listen") {
            "listen"
        } else if listening.contains(&(connection.pid, connection.local_port)) {
            "inbound"
        } else if connection
            .remote_address
            .as_deref()
            .is_some_and(|address| address_scope(address) == "loopback")
        {
            "loopback"
        } else {
            "outbound"
        };
        let address = if matches!(direction, "listen" | "bound") {
            connection.local_address.as_str()
        } else {
            connection
                .remote_address
                .as_deref()
                .unwrap_or(connection.local_address.as_str())
        };
        let port = if matches!(direction, "listen" | "inbound" | "bound") {
            connection.local_port
        } else {
            connection.remote_port.unwrap_or(connection.local_port)
        };
        connection.direction = direction;
        connection.scope = address_scope(address);
        connection.service = service_name(connection.protocol, port);
    }
}

fn address_scope(address: &str) -> &'static str {
    let Ok(address) = address.parse::<IpAddr>() else {
        return "public";
    };
    let address = match address {
        IpAddr::V6(v6) => v6.to_ipv4_mapped().map_or(IpAddr::V6(v6), IpAddr::V4),
        other => other,
    };
    if address.is_unspecified() {
        "any"
    } else if address.is_loopback() {
        "loopback"
    } else if is_private(address) {
        "private"
    } else {
        "public"
    }
}

fn is_private(address: IpAddr) -> bool {
    match address {
        IpAddr::V4(v4) => {
            let octets = v4.octets();
            v4.is_private()
                || v4.is_link_local()
                // Carrier-grade NAT, 100.64.0.0/10.
                || (octets[0] == 100 && octets[1] & 0xc0 == 64)
        }
        IpAddr::V6(v6) => {
            let first = v6.segments()[0];
            // Unique local (fc00::/7) and link-local (fe80::/10).
            first & 0xfe00 == 0xfc00 || first & 0xffc0 == 0xfe80
        }
    }
}

/// Names of common services, enough to make the endpoint list readable
/// without a reverse lookup on every sample.
fn service_name(protocol: &str, port: u16) -> Option<&'static str> {
    match (protocol, port) {
        ("tcp", 20) => Some("FTP-Data"),
        ("tcp", 21) => Some("FTP"),
        ("tcp", 22) => Some("SSH"),
        ("tcp", 23) => Some("Telnet"),
        ("tcp", 25 | 587) => Some("SMTP"),
        ("tcp", 53) => Some("DNS"),
        ("tcp", 80) => Some("HTTP"),
        ("tcp", 110) => Some("POP3"),
        ("tcp", 135) => Some("RPC"),
        ("tcp", 139) => Some("NetBIOS"),
        ("tcp", 143) => Some("IMAP"),
        ("tcp", 389) => Some("LDAP"),
        ("tcp", 443 | 8443) => Some("HTTPS"),
        ("tcp", 445) => Some("SMB"),
        ("tcp", 465) => Some("SMTPS"),
        ("tcp", 636) => Some("LDAPS"),
        ("tcp", 853) => Some("DNS-over-TLS"),
        ("tcp", 993) => Some("IMAPS"),
        ("tcp", 995) => Some("POP3S"),
        ("tcp", 1080) => Some("SOCKS"),
        ("tcp", 1194) => Some("OpenVPN"),
        ("tcp", 1433) => Some("MSSQL"),
        ("tcp", 1521) => Some("Oracle"),
        ("tcp", 1723) => Some("PPTP"),
        ("tcp", 2049) => Some("NFS"),
        ("tcp", 3128) => Some("HTTP-Proxy"),
        ("tcp", 3306) => Some("MySQL"),
        ("tcp", 3389) => Some("RDP"),
        ("tcp", 5222) => Some("XMPP"),
        ("tcp", 5432) => Some("PostgreSQL"),
        ("tcp", 5672) => Some("AMQP"),
        ("tcp", 5985 | 5986) => Some("WinRM"),
        ("tcp", 6379) => Some("Redis"),
        ("tcp", 8080) => Some("HTTP-alt"),
        ("tcp", 27017) => Some("MongoDB"),
        ("udp", 53) => Some("DNS"),
        ("udp", 67 | 68) => Some("DHCP"),
        ("udp", 69) => Some("TFTP"),
        ("udp", 123) => Some("NTP"),
        ("udp", 137 | 138) => Some("NetBIOS"),
        ("udp", 161 | 162) => Some("SNMP"),
        ("udp", 443) => Some("HTTP/3"),
        ("udp", 500 | 4500) => Some("IKE"),
        ("udp", 1194) => Some("OpenVPN"),
        ("udp", 1900) => Some("SSDP"),
        ("udp", 3478) => Some("STUN"),
        ("udp", 51820) => Some("WireGuard"),
        ("udp", 5353) => Some("mDNS"),
        ("udp", 5355) => Some("LLMNR"),
        _ => None,
    }
}

/// Ports are stored in network byte order in the low 16 bits.
fn port(raw: u32) -> u16 {
    u16::from_be(raw as u16)
}

fn table(fill: impl Fn(Option<*mut core::ffi::c_void>, &mut u32) -> u32) -> Option<AlignedBuf> {
    let mut size = 0u32;
    let mut buf = AlignedBuf::with_capacity(64 * 1024);
    for _ in 0..4 {
        size = size.max(buf.len() as u32);
        match fill(Some(buf.as_mut_ptr()), &mut size) {
            r if r == NO_ERROR.0 => return Some(buf),
            r if r == ERROR_INSUFFICIENT_BUFFER.0 => buf.grow_to(size as usize + 4096),
            _ => return None,
        }
    }
    None
}

/// Rows of a `MIB_*TABLE_OWNER_PID`: a u32 count followed by the rows.
fn rows<T>(buf: &AlignedBuf) -> &[T] {
    let count = unsafe { *(buf.as_ptr() as *const u32) } as usize;
    // Rows start at the first offset aligned for T after the count.
    let offset = std::mem::align_of::<T>().max(4);
    let max = (buf.len() - offset) / std::mem::size_of::<T>();
    unsafe { std::slice::from_raw_parts(buf.as_ptr().add(offset) as *const T, count.min(max)) }
}

fn tcp_state(state: u32) -> &'static str {
    match state {
        1 => "closed",
        2 => "listen",
        3 => "synSent",
        4 => "synReceived",
        5 => "established",
        6 => "finWait1",
        7 => "finWait2",
        8 => "closeWait",
        9 => "closing",
        10 => "lastAck",
        11 => "timeWait",
        _ => "closed",
    }
}

fn tcp4(out: &mut Vec<Connection>) -> bool {
    let Some(buf) = table(|p, size| unsafe {
        GetExtendedTcpTable(p, size, false, AF_INET.0 as u32, TCP_TABLE_OWNER_PID_ALL, 0)
    }) else {
        return false;
    };
    for r in rows::<MIB_TCPROW_OWNER_PID>(&buf) {
        let listening = r.dwState == 2;
        out.push(Connection {
            protocol: "tcp",
            ipv6: false,
            local_address: Ipv4Addr::from(r.dwLocalAddr.to_ne_bytes()).to_string(),
            local_port: port(r.dwLocalPort),
            remote_address: (!listening)
                .then(|| Ipv4Addr::from(r.dwRemoteAddr.to_ne_bytes()).to_string()),
            remote_port: (!listening).then(|| port(r.dwRemotePort)),
            state: Some(tcp_state(r.dwState)),
            pid: r.dwOwningPid,
            direction: "",
            scope: "",
            service: None,
        });
    }
    true
}

fn tcp6(out: &mut Vec<Connection>) -> bool {
    let Some(buf) = table(|p, size| unsafe {
        GetExtendedTcpTable(
            p,
            size,
            false,
            AF_INET6.0 as u32,
            TCP_TABLE_OWNER_PID_ALL,
            0,
        )
    }) else {
        return false;
    };
    for r in rows::<MIB_TCP6ROW_OWNER_PID>(&buf) {
        let listening = r.dwState == 2;
        out.push(Connection {
            protocol: "tcp",
            ipv6: true,
            local_address: Ipv6Addr::from(r.ucLocalAddr).to_string(),
            local_port: port(r.dwLocalPort),
            remote_address: (!listening).then(|| Ipv6Addr::from(r.ucRemoteAddr).to_string()),
            remote_port: (!listening).then(|| port(r.dwRemotePort)),
            state: Some(tcp_state(r.dwState)),
            pid: r.dwOwningPid,
            direction: "",
            scope: "",
            service: None,
        });
    }
    true
}

fn udp4(out: &mut Vec<Connection>) -> bool {
    let Some(buf) = table(|p, size| unsafe {
        GetExtendedUdpTable(p, size, false, AF_INET.0 as u32, UDP_TABLE_OWNER_PID, 0)
    }) else {
        return false;
    };
    for r in rows::<MIB_UDPROW_OWNER_PID>(&buf) {
        out.push(Connection {
            protocol: "udp",
            ipv6: false,
            local_address: Ipv4Addr::from(r.dwLocalAddr.to_ne_bytes()).to_string(),
            local_port: port(r.dwLocalPort),
            remote_address: None,
            remote_port: None,
            state: None,
            pid: r.dwOwningPid,
            direction: "",
            scope: "",
            service: None,
        });
    }
    true
}

fn udp6(out: &mut Vec<Connection>) -> bool {
    let Some(buf) = table(|p, size| unsafe {
        GetExtendedUdpTable(p, size, false, AF_INET6.0 as u32, UDP_TABLE_OWNER_PID, 0)
    }) else {
        return false;
    };
    for r in rows::<MIB_UDP6ROW_OWNER_PID>(&buf) {
        out.push(Connection {
            protocol: "udp",
            ipv6: true,
            local_address: Ipv6Addr::from(r.ucLocalAddr).to_string(),
            local_port: port(r.dwLocalPort),
            remote_address: None,
            remote_port: None,
            state: None,
            pid: r.dwOwningPid,
            direction: "",
            scope: "",
            service: None,
        });
    }
    true
}

/// Resets an IPv4 TCP connection (needs administrator rights; Windows offers
/// no equivalent for IPv6).
pub fn close_tcp(
    local: &str,
    local_port: u16,
    remote: &str,
    remote_port: u16,
) -> Result<(), ActionError> {
    let parse = |s: &str| {
        s.parse::<Ipv4Addr>()
            .map_err(|_| ActionError::Os(tr!("core.connections.ipv4Only")))
    };
    let row = MIB_TCPROW_LH {
        Anonymous: MIB_TCPROW_LH_0 {
            State: MIB_TCP_STATE_DELETE_TCB,
        },
        dwLocalAddr: u32::from_ne_bytes(parse(local)?.octets()),
        dwLocalPort: local_port.to_be() as u32,
        dwRemoteAddr: u32::from_ne_bytes(parse(remote)?.octets()),
        dwRemotePort: remote_port.to_be() as u32,
    };
    match unsafe { SetTcpEntry(&row) } {
        0 => Ok(()),
        // 317 is what SetTcpEntry returns without elevation.
        5 | 317 => Err(ActionError::AccessDenied),
        code => Err(windows::core::Error::from(windows::core::HRESULT::from_win32(code)).into()),
    }
}

#[cfg(test)]
mod tests {
    use super::{Connection, classify, complete, service_name};

    #[test]
    fn one_unread_table_fails_the_whole_read() {
        assert!(complete(Vec::new(), [true; 4]).is_some());
        for failed in 0..4 {
            let mut tables = [true; 4];
            tables[failed] = false;
            assert!(complete(Vec::new(), tables).is_none());
        }
    }

    fn connection(
        protocol: &'static str,
        ipv6: bool,
        local: &str,
        local_port: u16,
        remote: Option<(&str, u16)>,
        state: Option<&'static str>,
        pid: u32,
    ) -> Connection {
        Connection {
            protocol,
            ipv6,
            local_address: local.to_owned(),
            local_port,
            remote_address: remote.map(|(address, _)| address.to_owned()),
            remote_port: remote.map(|(_, port)| port),
            state,
            pid,
            direction: "",
            scope: "",
            service: None,
        }
    }

    #[test]
    fn connections_are_classified_by_listener_direction_scope_and_service() {
        let mut rows = vec![
            connection("tcp", false, "0.0.0.0", 80, None, Some("listen"), 10),
            connection(
                "tcp",
                false,
                "10.0.0.2",
                50000,
                Some(("1.1.1.1", 443)),
                Some("established"),
                20,
            ),
            connection(
                "tcp",
                false,
                "10.0.0.2",
                80,
                Some(("10.0.0.3", 51000)),
                Some("established"),
                10,
            ),
            connection(
                "tcp",
                false,
                "127.0.0.1",
                50001,
                Some(("127.0.0.1", 8080)),
                Some("established"),
                20,
            ),
            connection("udp", false, "0.0.0.0", 53, None, None, 30),
            connection("tcp", true, "::", 443, None, Some("listen"), 40),
        ];
        classify(&mut rows);
        assert_eq!(
            rows.iter()
                .map(|row| (row.direction, row.scope, row.service))
                .collect::<Vec<_>>(),
            [
                ("listen", "any", Some("HTTP")),
                ("outbound", "public", Some("HTTPS")),
                ("inbound", "private", Some("HTTP")),
                ("loopback", "loopback", Some("HTTP-alt")),
                ("bound", "any", Some("DNS")),
                ("listen", "any", Some("HTTPS")),
            ]
        );
        assert_eq!(service_name("udp", 443), Some("HTTP/3"));
        assert_eq!(service_name("tcp", 12345), None);
    }

    #[test]
    fn only_ipv4_established_tcp_connections_are_closable() {
        let established = connection(
            "tcp",
            false,
            "10.0.0.2",
            50000,
            Some(("1.1.1.1", 443)),
            Some("established"),
            20,
        );
        assert!(established.closable_tcp());
        let mut other = established.clone();
        other.ipv6 = true;
        assert!(!other.closable_tcp());
        let mut other = established.clone();
        other.state = Some("timeWait");
        assert!(!other.closable_tcp());
        let mut other = established.clone();
        other.protocol = "udp";
        assert!(!other.closable_tcp());
    }

    #[test]
    fn listening_ports_join_tcp_listeners_and_udp_bindings_by_process() {
        let rows = vec![
            connection("tcp", false, "0.0.0.0", 3000, None, Some("listen"), 10),
            connection("tcp", true, "::", 3000, None, Some("listen"), 10),
            connection("tcp", false, "0.0.0.0", 3000, None, Some("listen"), 10),
            connection("udp", false, "0.0.0.0", 5353, None, None, 10),
            connection(
                "tcp",
                false,
                "10.0.0.2",
                8080,
                Some(("10.0.0.3", 51000)),
                Some("established"),
                10,
            ),
            connection("tcp", false, "127.0.0.1", 8080, None, Some("listen"), 20),
        ];
        let ports = super::summarize_listening(&rows);
        assert_eq!(ports[&10].len(), 3);
        assert_eq!(
            ports[&10]
                .iter()
                .map(|p| (p.protocol, p.ipv6, p.port))
                .collect::<Vec<_>>(),
            [
                ("tcp", false, 3000),
                ("tcp", true, 3000),
                ("udp", false, 5353)
            ]
        );
        assert_eq!(ports[&20].len(), 1);
        assert_eq!(ports[&20][0].port, 8080);
        assert!(!ports.contains_key(&99));
    }
}
