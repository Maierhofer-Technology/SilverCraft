use reflecta_rps10m::worker;
use std::io;

fn main() -> io::Result<()> {
    match std::env::args().nth(1).as_deref() {
        Some("--protocol") => println!("{}", worker::PROTOCOL),
        Some("--version") => println!("{}", env!("CARGO_PKG_VERSION")),
        None => worker::run(io::stdin().lock(), io::BufWriter::new(io::stdout().lock()))?,
        _ => {
            return Err(io::Error::other(
                "Use --protocol or send one driver request over stdin.",
            ));
        }
    }
    Ok(())
}
