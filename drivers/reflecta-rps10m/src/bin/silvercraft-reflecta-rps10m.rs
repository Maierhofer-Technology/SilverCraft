use reflecta_rps10m::{controls, worker};
use std::io;

fn main() -> io::Result<()> {
    match std::env::args().nth(1).as_deref() {
        Some("--capture-controls") => {
            println!(
                "{}",
                serde_json::to_string(&controls::capabilities()).map_err(io::Error::other)?
            );
        }
        Some("--infrared-controls") => {
            println!(
                "{}",
                serde_json::to_string(&controls::infrared_capabilities())
                    .map_err(io::Error::other)?
            );
        }
        Some("--high-resolution-strip-controls") => {
            println!(
                "{}",
                serde_json::to_string(&controls::high_resolution_strip_capabilities())
                    .map_err(io::Error::other)?
            );
        }
        Some("--protocol") => println!("{}", worker::PROTOCOL),
        Some("--version") => println!("{}", env!("CARGO_PKG_VERSION")),
        None => worker::run(io::stdin().lock(), io::BufWriter::new(io::stdout().lock()))?,
        _ => {
            return Err(io::Error::other(
                "Use --protocol, --version, --capture-controls, --infrared-controls, --high-resolution-strip-controls, or send one driver request over stdin.",
            ));
        }
    }
    Ok(())
}
