#[cfg(windows)]
mod cache;
#[cfg(windows)]
mod rank;
#[cfg(windows)]
mod server;

#[cfg(windows)]
#[tokio::main(flavor = "current_thread")]
async fn main() -> Result<(), Box<dyn std::error::Error>> {
    server::run().await
}

#[cfg(not(windows))]
fn main() {
    eprintln!("Memory collection requires Windows.");
    std::process::exit(1);
}
