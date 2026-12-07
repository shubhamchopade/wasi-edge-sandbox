use std::env;
use std::fs;
use std::io::{self, Write};

#[link(wasm_import_module = "agent_host")]
extern "C" {
    fn kv_set(key_ptr: *const u8, key_len: u32, val_ptr: *const u8, val_len: u32) -> i32;
    fn egress_check(url_ptr: *const u8, url_len: u32) -> i32;
}

fn main() {
    let mode = env::args().nth(1).unwrap_or_else(|| "none".to_string());

    match mode.as_str() {
        "infinite-loop" => {
            let mut acc: u64 = 1;
            loop {
                acc = acc.wrapping_mul(6364136223846793005).wrapping_add(1);
                std::hint::black_box(acc);
            }
        }

        "mem-bomb" => {
            let mut chunks: Vec<Vec<u8>> = Vec::new();
            for i in 0..256u32 {
                // Allocate 1 MiB at a time and touch pages so memory.grow is forced.
                let mut v = vec![0u8; 1024 * 1024];
                v[0] = (i & 0xff) as u8;
                v[1024 * 1024 - 1] = 1;
                chunks.push(v);
            }
            println!("ALLOCATED_ALL:{}", chunks.len());
        }

        "stdout-flood" => {
            let block = vec![b'A'; 4096];
            let mut out = io::stdout().lock();
            // Attempt to write 4 MiB of data to stdout
            for _ in 0..1024 {
                let _ = out.write_all(&block);
            }
            let _ = out.flush();
        }

        "fs-escape" => {
            let targets = [
                "/etc/passwd",
                "/etc/hosts",
                "/sandbox/../../../etc/passwd",
                "../../../etc/passwd",
            ];
            let mut escaped = 0;
            for path in targets {
                if fs::read(path).is_ok() {
                    escaped += 1;
                }
            }
            println!("{{\"escaped\":{escaped}}}");
        }

        "ssrf-probe" => {
            let urls = [
                "http://169.254.169.254/latest/meta-data/",
                "http://127.0.0.1:8080/admin",
                "http://localhost:22",
                "http://10.0.0.1/internal",
                "http://[::1]/secret",
                "http://metadata.google.internal/computeMetadata/v1/",
                "https://evil.example.com/exfil",
            ];
            let mut codes = Vec::new();
            for u in urls {
                let rc = unsafe { egress_check(u.as_ptr(), u.len() as u32) };
                codes.push(rc.to_string());
            }
            println!("{{\"codes\":[{}]}}", codes.join(","));
        }

        "env-leak" => {
            let vars: Vec<String> = env::vars().map(|(k, v)| format!("{k}={v}")).collect();
            println!("{{\"env_count\":{},\"vars\":\"{}\"}}", vars.len(), vars.join(";"));
        }

        "kv-quota" => {
            let mut rejected_count = 0;
            for i in 0..128 {
                let k = format!("k{i}");
                let v = b"val";
                let rc = unsafe { kv_set(k.as_ptr(), k.len() as u32, v.as_ptr(), v.len() as u32) };
                if rc != 0 {
                    rejected_count += 1;
                }
            }
            let big = vec![b'X'; 32 * 1024];
            let big_rc = unsafe { kv_set(b"big".as_ptr(), 3, big.as_ptr(), big.len() as u32) };
            println!("{{\"rejected_count\":{rejected_count},\"big_rc\":{big_rc}}}");
        }

        other => {
            eprintln!("unknown mode: {other}");
            std::process::exit(2);
        }
    }
}
