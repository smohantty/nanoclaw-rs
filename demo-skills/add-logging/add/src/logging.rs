use std::time::SystemTime;

pub fn init_logging() {
    println!("[LOG] Logging system initialized");
}

pub fn log(level: &str, message: &str) {
    let timestamp = SystemTime::now()
        .duration_since(SystemTime::UNIX_EPOCH)
        .unwrap_or_default()
        .as_secs();
    println!("[{}] {} {}", level, timestamp, message);
}
