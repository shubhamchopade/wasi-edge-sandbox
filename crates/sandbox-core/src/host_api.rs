use anyhow::Result;
use std::collections::HashMap;
use std::net::{IpAddr, Ipv4Addr, Ipv6Addr};
use wasmtime::{Caller, Linker};

use crate::engine::SandboxState;

/// Error codes returned by `agent_host` Wasm hostcalls.
pub const HOST_OK: i32 = 0;
pub const HOST_ERR_INVALID_MEM: i32 = -1;
pub const HOST_ERR_QUOTA_EXCEEDED: i32 = -2;
pub const HOST_ERR_NOT_FOUND: i32 = -3;
pub const HOST_ERR_EGRESS_DENIED: i32 = -4;
pub const HOST_ERR_SSRF_BLOCKED: i32 = -5;

/// Per-invocation scoped state for custom AI-Agent hostcalls.
#[derive(Debug)]
pub struct AgentHostState {
    kv: HashMap<String, Vec<u8>>,
    max_kv_entries: usize,
    max_kv_value_bytes: usize,
    allowed_egress_hosts: Vec<String>,
}

impl AgentHostState {
    pub fn new(
        max_kv_entries: usize,
        max_kv_value_bytes: usize,
        allowed_egress_hosts: Vec<String>,
    ) -> Self {
        Self {
            kv: HashMap::new(),
            max_kv_entries,
            max_kv_value_bytes,
            allowed_egress_hosts,
        }
    }

    pub fn kv_snapshot_utf8(&self) -> HashMap<String, String> {
        self.kv
            .iter()
            .map(|(k, v)| (k.clone(), String::from_utf8_lossy(v).into_owned()))
            .collect()
    }

    /// Evaluates whether a target URL is permitted by the sandbox's default-deny
    /// egress policy AND passes SSRF private/metadata IP filtering.
    pub fn check_egress(&self, raw_url: &str) -> i32 {
        let Some(host) = extract_host(raw_url) else {
            return HOST_ERR_EGRESS_DENIED;
        };

        if is_ssrf_blocked_host(&host) {
            return HOST_ERR_SSRF_BLOCKED;
        }

        let host_lower = host.to_ascii_lowercase();
        let allowed = self
            .allowed_egress_hosts
            .iter()
            .any(|h| h.to_ascii_lowercase() == host_lower);

        if allowed {
            HOST_OK
        } else {
            HOST_ERR_EGRESS_DENIED
        }
    }
}

/// Extract host (without port or brackets) from a URL like `https://api.example.com:443/v1`.
pub fn extract_host(raw_url: &str) -> Option<String> {
    let trimmed = raw_url.trim();
    let after_scheme = trimmed
        .strip_prefix("https://")
        .or_else(|| trimmed.strip_prefix("http://"))?;

    let authority = after_scheme.split(['/', '?', '#']).next()?;
    if authority.is_empty() {
        return None;
    }

    // Strip optional userinfo@
    let host_port = authority.rsplit('@').next()?;

    // IPv6 bracketed literal e.g. [::1]:8080
    if let Some(rest) = host_port.strip_prefix('[') {
        let end = rest.find(']')?;
        return Some(rest[..end].to_string());
    }

    // Hostname or IPv4 with optional :port
    let host = host_port.split(':').next()?;
    if host.is_empty() {
        None
    } else {
        Some(host.to_string())
    }
}

/// Blocks loopback, RFC1918 private networks, link-local / cloud metadata (169.254.169.254),
/// CGNAT, IPv6 ULA/loopback/link-local, and internal hostnames.
pub fn is_ssrf_blocked_host(host: &str) -> bool {
    let lower = host.to_ascii_lowercase();
    if lower == "localhost"
        || lower.ends_with(".localhost")
        || lower.ends_with(".local")
        || lower.ends_with(".internal")
        || lower == "metadata.google.internal"
    {
        return true;
    }

    if let Ok(ip) = lower.parse::<IpAddr>() {
        return is_private_or_reserved_ip(ip);
    }

    false
}

fn is_private_or_reserved_ip(ip: IpAddr) -> bool {
    match ip {
        IpAddr::V4(v4) => is_blocked_v4(v4),
        IpAddr::V6(v6) => is_blocked_v6(v6),
    }
}

fn is_blocked_v4(ip: Ipv4Addr) -> bool {
    let o = ip.octets();
    ip.is_loopback()
        || ip.is_private()
        || ip.is_link_local() // covers 169.254.169.254 AWS/GCP/Azure IMDS
        || ip.is_broadcast()
        || ip.is_unspecified()
        || ip.is_multicast()
        || (o[0] == 100 && (o[1] & 0b1100_0000) == 64) // 100.64.0.0/10 CGNAT
}

fn is_blocked_v6(ip: Ipv6Addr) -> bool {
    if let Some(v4) = ip.to_ipv4_mapped() {
        return is_blocked_v4(v4);
    }
    let seg0 = ip.segments()[0];
    ip.is_loopback()
        || ip.is_unspecified()
        || ip.is_multicast()
        || (seg0 & 0xfe00) == 0xfc00 // fc00::/7 Unique Local Address
        || (seg0 & 0xffc0) == 0xfe80 // fe80::/10 Link-Local
}

fn read_guest_bytes(caller: &mut Caller<'_, SandboxState>, ptr: u32, len: u32) -> Option<Vec<u8>> {
    let mem = caller.get_export("memory")?.into_memory()?;
    let data = mem.data(&*caller);
    let start = ptr as usize;
    let end = start.checked_add(len as usize)?;
    if end > data.len() {
        return None;
    }
    Some(data[start..end].to_vec())
}

/// Links the capability-gated `agent_host` ABI into the Wasmtime `Linker`.
pub fn link_agent_host(linker: &mut Linker<SandboxState>) -> Result<()> {
    // agent_host::kv_set(key_ptr, key_len, val_ptr, val_len) -> i32
    linker.func_wrap(
        "agent_host",
        "kv_set",
        |mut caller: Caller<'_, SandboxState>,
         key_ptr: u32,
         key_len: u32,
         val_ptr: u32,
         val_len: u32|
         -> i32 {
            if val_len as usize > caller.data().agent_host.max_kv_value_bytes {
                return HOST_ERR_QUOTA_EXCEEDED;
            }
            let Some(key_bytes) = read_guest_bytes(&mut caller, key_ptr, key_len) else {
                return HOST_ERR_INVALID_MEM;
            };
            let Some(val_bytes) = read_guest_bytes(&mut caller, val_ptr, val_len) else {
                return HOST_ERR_INVALID_MEM;
            };
            let key = String::from_utf8_lossy(&key_bytes).into_owned();
            let host = &mut caller.data_mut().agent_host;
            if !host.kv.contains_key(&key) && host.kv.len() >= host.max_kv_entries {
                return HOST_ERR_QUOTA_EXCEEDED;
            }
            host.kv.insert(key, val_bytes);
            HOST_OK
        },
    )?;

    // agent_host::kv_get(key_ptr, key_len, out_ptr, out_cap) -> i32 (bytes written, or <0 error)
    linker.func_wrap(
        "agent_host",
        "kv_get",
        |mut caller: Caller<'_, SandboxState>,
         key_ptr: u32,
         key_len: u32,
         out_ptr: u32,
         out_cap: u32|
         -> i32 {
            let Some(key_bytes) = read_guest_bytes(&mut caller, key_ptr, key_len) else {
                return HOST_ERR_INVALID_MEM;
            };
            let key = String::from_utf8_lossy(&key_bytes).into_owned();
            let Some(val) = caller.data().agent_host.kv.get(&key).cloned() else {
                return HOST_ERR_NOT_FOUND;
            };
            let Some(mem) = caller.get_export("memory").and_then(|e| e.into_memory()) else {
                return HOST_ERR_INVALID_MEM;
            };
            let to_copy = val.len().min(out_cap as usize);
            let start = out_ptr as usize;
            let Some(end) = start.checked_add(to_copy) else {
                return HOST_ERR_INVALID_MEM;
            };
            let data = mem.data_mut(&mut caller);
            if end > data.len() {
                return HOST_ERR_INVALID_MEM;
            }
            data[start..end].copy_from_slice(&val[..to_copy]);
            to_copy as i32
        },
    )?;

    // agent_host::egress_check(url_ptr, url_len) -> i32 (0 = allowed, -4 = denied, -5 = SSRF blocked)
    linker.func_wrap(
        "agent_host",
        "egress_check",
        |mut caller: Caller<'_, SandboxState>, url_ptr: u32, url_len: u32| -> i32 {
            let Some(url_bytes) = read_guest_bytes(&mut caller, url_ptr, url_len) else {
                return HOST_ERR_INVALID_MEM;
            };
            let url = String::from_utf8_lossy(&url_bytes);
            caller.data().agent_host.check_egress(&url)
        },
    )?;

    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_extract_host_handles_userinfo_ports_and_ipv6() {
        assert_eq!(
            extract_host("https://api.openai.com:443/v1/responses").as_deref(),
            Some("api.openai.com")
        );
        assert_eq!(
            extract_host("http://api.openai.com@127.0.0.1:8080/admin").as_deref(),
            Some("127.0.0.1")
        );
        assert_eq!(
            extract_host("http://[::1]:9000/secret").as_deref(),
            Some("::1")
        );
        assert_eq!(extract_host("ftp://example.com/file"), None);
    }

    #[test]
    fn test_ssrf_blocks_private_imds_cgnat_and_ipv6_mapped() {
        let blocked = [
            "127.0.0.1",
            "10.20.30.40",
            "172.16.0.1",
            "192.168.1.1",
            "169.254.169.254",
            "100.64.0.1",
            "0.0.0.0",
            "::1",
            "fc00::1",
            "fe80::1",
            "::ffff:169.254.169.254",
            "localhost",
            "foo.localhost",
            "metadata.google.internal",
        ];
        for host in blocked {
            assert!(is_ssrf_blocked_host(host), "expected SSRF block for {host}");
        }
        assert!(!is_ssrf_blocked_host("api.openai.com"));
        assert!(!is_ssrf_blocked_host("1.1.1.1"));
    }
}
