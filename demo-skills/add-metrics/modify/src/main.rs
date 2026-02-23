fn main() {
    println!("Hello from NanoClaw demo!");

    let config = load_config();
    println!("Config loaded: {}", config);

    run_server(&config);
}

fn load_config() -> String {
    let value = "default".to_string();
    value
}

fn run_server(config: &str) {
    println!("Server running with config: {}", config);
    loop_forever(config);
}

fn loop_forever(config: &str) {
    metrics::increment_requests();
    println!("Entering main loop with: {}", config);
    metrics::time_operation("loop_iteration", || {
        println!("Processing...");
    });
}
