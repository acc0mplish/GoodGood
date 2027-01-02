//! Launch plan and copyable environment guidance for running one chosen
//! application through the capture proxy. No system proxy, WinHTTP or registry
//! setting is read or changed.
use std::path::Path;

use goodgood_core::connections::Connection;
use serde::Serialize;

/// The certificate environment variables set for OpenSSL, Node, Python and
/// curl family tools.
pub const CA_ENV_KEYS: [&str; 4] = [
    "SSL_CERT_FILE",
    "NODE_EXTRA_CA_CERTS",
    "REQUESTS_CA_BUNDLE",
    "CURL_CA_BUNDLE",
];

/// Chromium/Electron layouts carry these markers beside the executable.
pub fn is_chromium_layout(folder: &Path) -> bool {
    [
        "icudtl.dat",
        "v8_context_snapshot.bin",
        "chrome_elf.dll",
        "resources.pak",
    ]
    .iter()
    .any(|name| folder.join(name).is_file())
}

/// Keeps the existing `NO_PROXY` entries and adds the loopback names once.
pub fn merged_no_proxy(existing: Option<&str>) -> String {
    let mut value = existing.unwrap_or_default().trim().to_owned();
    for entry in ["localhost", "127.0.0.1", "::1"] {
        if !value
            .split(',')
            .any(|part| part.trim().eq_ignore_ascii_case(entry))
        {
            if !value.is_empty() {
                value.push(',');
            }
            value.push_str(entry);
        }
    }
    value
}

/// The proxy URL of the capture address.
pub fn proxy_url(address: &str) -> String {
    format!("http://{address}")
}

/// Environment variables for one chosen process. CA variables are included
/// only when the CA file exists.
pub fn proxy_environment(
    address: &str,
    ca_path: &str,
    existing_no_proxy: Option<&str>,
) -> Vec<(String, String)> {
    let proxy = proxy_url(address);
    let mut env = vec![
        ("HTTP_PROXY".to_owned(), proxy.clone()),
        ("HTTPS_PROXY".to_owned(), proxy.clone()),
        ("ALL_PROXY".to_owned(), proxy),
        ("NO_PROXY".to_owned(), merged_no_proxy(existing_no_proxy)),
    ];
    if !ca_path.is_empty() && Path::new(ca_path).is_file() {
        for key in CA_ENV_KEYS {
            env.push((key.to_owned(), ca_path.to_owned()));
        }
    }
    env
}

/// Extra arguments for Chromium/Electron applications.
pub fn chromium_args(address: &str) -> Vec<String> {
    vec![format!("--proxy-server={}", proxy_url(address))]
}

/// A PowerShell command setting the proxy and CA environment variables for
/// the current shell.
pub fn powershell_environment(
    address: &str,
    ca_path: &str,
    existing_no_proxy: Option<&str>,
) -> String {
    proxy_environment(address, ca_path, existing_no_proxy)
        .into_iter()
        .map(|(key, value)| format!("$env:{key} = '{}'", value.replace('\'', "''")))
        .collect::<Vec<_>>()
        .join("; ")
}

/// A cmd.exe command setting the same environment variables for the current
/// shell.
pub fn cmd_environment(address: &str, ca_path: &str, existing_no_proxy: Option<&str>) -> String {
    proxy_environment(address, ca_path, existing_no_proxy)
        .into_iter()
        .map(|(key, value)| format!("set \"{key}={}\"", value.replace('%', "%%")))
        .collect::<Vec<_>>()
        .join(" & ")
}

/// A process connected to the capture proxy, as the interface shows it.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ClientProcess {
    pub pid: u32,
    pub name: String,
    pub description: String,
    pub connections: usize,
}

/// Resolves the client ports seen by the proxy to their owning processes,
/// using the existing TCP table and the latest process sample. Ports that
/// cannot be matched are left out.
pub fn client_processes(
    ports: &[u16],
    proxy_port: u16,
    connections: &[Connection],
    processes: &[(u32, String, String)],
) -> Vec<ClientProcess> {
    let mut counts: std::collections::BTreeMap<u32, usize> = std::collections::BTreeMap::new();
    for port in ports {
        if let Some(connection) = connections.iter().find(|connection| {
            connection.protocol == "tcp"
                && !connection.ipv6
                && connection.local_port == *port
                && connection.remote_port == Some(proxy_port)
        }) {
            *counts.entry(connection.pid).or_default() += 1;
        }
    }
    let mut list: Vec<ClientProcess> = counts
        .into_iter()
        .map(|(pid, connections)| {
            let (name, description) = processes
                .iter()
                .find(|(process, _, _)| *process == pid)
                .map(|(_, name, description)| (name.clone(), description.clone()))
                .unwrap_or_default();
            ClientProcess {
                pid,
                name,
                description,
                connections,
            }
        })
        .collect();
    list.sort_by(|a, b| {
        a.name
            .to_lowercase()
            .cmp(&b.name.to_lowercase())
            .then_with(|| a.pid.cmp(&b.pid))
    });
    list
}

#[cfg(test)]
mod tests {
    use super::*;
    use goodgood_core::connections::Connection;

    fn app_file(dir: &Path, name: &str) -> std::path::PathBuf {
        let path = dir.join(name);
        std::fs::write(&path, b"").unwrap();
        path
    }

    fn temp_dir(label: &str) -> std::path::PathBuf {
        let dir = std::env::temp_dir().join(format!(
            "goodgood-proxy-app-{label}-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap_or_default()
                .as_nanos()
        ));
        std::fs::create_dir_all(&dir).unwrap();
        dir
    }

    #[test]
    fn environment_keeps_existing_no_proxy_and_adds_ca_only_when_present() {
        let dir = temp_dir("env");
        let app = app_file(&dir, "tool.exe");
        assert!(!is_chromium_layout(app.parent().unwrap()));
        let ca = app_file(&dir, "ca.crt");
        let env = proxy_environment(
            "127.0.0.1:4663",
            ca.to_str().unwrap(),
            Some("corp.local,localhost"),
        );
        let value = |key: &str| {
            env.iter()
                .find(|(name, _)| name == key)
                .map(|(_, value)| value.as_str())
        };
        assert_eq!(value("HTTP_PROXY"), Some("http://127.0.0.1:4663"));
        assert_eq!(value("HTTPS_PROXY"), Some("http://127.0.0.1:4663"));
        assert_eq!(value("ALL_PROXY"), Some("http://127.0.0.1:4663"));
        assert_eq!(
            value("NO_PROXY"),
            Some("corp.local,localhost,127.0.0.1,::1")
        );
        for key in CA_ENV_KEYS {
            assert_eq!(value(key), ca.to_str(), "{key}");
        }
        // An existing NO_PROXY with loopback names keeps its spelling.
        assert_eq!(
            merged_no_proxy(Some("corp.local,LOCALHOST")),
            "corp.local,LOCALHOST,127.0.0.1,::1"
        );
        assert_eq!(merged_no_proxy(None), "localhost,127.0.0.1,::1");
        let without_ca = proxy_environment("127.0.0.1:4663", "", None);
        assert!(
            without_ca
                .iter()
                .all(|(key, _)| !CA_ENV_KEYS.contains(&key.as_str()))
        );
        assert!(without_ca.iter().all(|(key, _)| !key.contains("CA")));
        std::fs::write(dir.join("icudtl.dat"), b"").unwrap();
        assert!(is_chromium_layout(app.parent().unwrap()));
        assert_eq!(
            chromium_args("127.0.0.1:4663"),
            vec!["--proxy-server=http://127.0.0.1:4663".to_owned()]
        );
        let ps = powershell_environment("127.0.0.1:4663", ca.to_str().unwrap(), Some("it's"));
        assert!(ps.contains("$env:HTTP_PROXY = 'http://127.0.0.1:4663'"));
        assert!(ps.contains("$env:NO_PROXY = 'it''s,localhost,127.0.0.1,::1'"));
        assert!(ps.contains("$env:SSL_CERT_FILE ="));
        let cmd = cmd_environment("127.0.0.1:4663", "", None);
        assert!(cmd.contains("set \"HTTP_PROXY=http://127.0.0.1:4663\""));
        assert!(!cmd.contains("SSL_CERT_FILE"));
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn client_ports_resolve_to_owning_processes() {
        let connection = |protocol, ipv6, local_port, remote_port, pid| Connection {
            protocol,
            ipv6,
            local_address: "127.0.0.1".into(),
            local_port,
            remote_address: Some("127.0.0.1".into()),
            remote_port: Some(remote_port),
            state: Some("established"),
            pid,
            direction: "loopback",
            scope: "loopback",
            service: None,
        };
        let connections = vec![
            connection("tcp", false, 50000, 4663, 20),
            connection("tcp", false, 50001, 4663, 20),
            connection("tcp", false, 4663, 50000, 99),
            connection("tcp", true, 50002, 4663, 30),
            connection("udp", false, 50003, 4663, 40),
        ];
        let processes = vec![
            (20, "chrome.exe".into(), "Google Chrome".into()),
            (30, "node.exe".into(), "Node.js".into()),
        ];
        let clients = client_processes(
            &[50000, 50001, 50002, 50003],
            4663,
            &connections,
            &processes,
        );
        assert_eq!(clients.len(), 1);
        assert_eq!(clients[0].pid, 20);
        assert_eq!(clients[0].name, "chrome.exe");
        assert_eq!(clients[0].description, "Google Chrome");
        assert_eq!(clients[0].connections, 2);
    }
}
