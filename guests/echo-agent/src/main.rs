use std::io::{self, Read};

#[link(wasm_import_module = "agent_host")]
extern "C" {
    fn kv_set(key_ptr: *const u8, key_len: u32, val_ptr: *const u8, val_len: u32) -> i32;
    fn kv_get(key_ptr: *const u8, key_len: u32, out_ptr: *mut u8, out_cap: u32) -> i32;
    fn egress_check(url_ptr: *const u8, url_len: u32) -> i32;
}

fn fnv1a_64(bytes: &[u8]) -> u64 {
    let mut hash: u64 = 0xcbf29ce484222325;
    for &b in bytes {
        hash ^= b as u64;
        hash = hash.wrapping_mul(0x100000001b3);
    }
    hash
}

fn main() {
    let mut input = String::new();
    let _ = io::stdin().read_to_string(&mut input);
    let trimmed = input.trim();

    let checksum = format!("{:016x}", fnv1a_64(trimmed.as_bytes()));
    let key = b"checksum";
    let status_set = unsafe {
        kv_set(
            key.as_ptr(),
            key.len() as u32,
            checksum.as_ptr(),
            checksum.len() as u32,
        )
    };

    let mut readback = [0u8; 64];
    let n = unsafe {
        kv_get(
            key.as_ptr(),
            key.len() as u32,
            readback.as_mut_ptr(),
            readback.len() as u32,
        )
    };
    let kv_readback = if n > 0 {
        std::str::from_utf8(&readback[..n as usize]).unwrap_or("")
    } else {
        ""
    };

    let url = b"https://api.openai.com/v1/responses";
    let egress_rc = unsafe { egress_check(url.as_ptr(), url.len() as u32) };

    println!(
        "{{\"ok\":true,\"bytes_in\":{},\"checksum\":\"{}\",\"kv_set_rc\":{},\"kv_readback\":\"{}\",\"egress_rc\":{}}}",
        trimmed.len(),
        checksum,
        status_set,
        kv_readback,
        egress_rc
    );
}
