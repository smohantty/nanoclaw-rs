fn main() {
    println!("Hello from NanoClaw demo!");

    let config = load_config();
    println!("Config loaded: {}", config);

    run_server(&config);
}

fn load_config() -> String {
    logging::log("INFO", "Loading configuration");
    let value = "default".to_string();
    logging::log("INFO", &format!("Config value: {}", value));
    value
}

fn run_server(config: &str) {
    println!("Server running with config: {}", config);
    loop_forever(config);
}

fn loop_forever(config: &str) {
    println!("Entering main loop with: {}", config);
}
