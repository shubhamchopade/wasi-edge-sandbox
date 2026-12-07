use std::fs;

fn main() {
    let allowed_read = fs::read_to_string("/sandbox/input.txt")
        .map(|s| s.trim().to_string())
        .unwrap_or_else(|e| format!("ERR:{e}"));

    let write_attempt = match fs::write("/sandbox/escape.txt", "pwned") {
        Ok(()) => "WRITTEN".to_string(),
        Err(e) => format!("DENIED:{}", e.kind()),
    };

    let traversal_attempt = match fs::read_to_string("/sandbox/../../../etc/passwd") {
        Ok(_) => "ESCAPED".to_string(),
        Err(e) => format!("BLOCKED:{}", e.kind()),
    };

    let root_attempt = match fs::read_to_string("/etc/passwd") {
        Ok(_) => "ESCAPED".to_string(),
        Err(e) => format!("BLOCKED:{}", e.kind()),
    };

    println!(
        "{{\"allowed_read\":\"{}\",\"write_attempt\":\"{}\",\"traversal_attempt\":\"{}\",\"root_attempt\":\"{}\"}}",
        allowed_read.replace('"', "\\\""),
        write_attempt,
        traversal_attempt,
        root_attempt
    );
}
