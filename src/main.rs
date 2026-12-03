use std::{ffi::OsStr, io, path::Path};
mod desktop;

const USAGE: &str = "SilverCraft
  silvercraft                              Open the scan workspace
  silvercraft list-devices                 List USB scanner family candidates as JSON
  silvercraft export-replay <new.tif>      Save and verify a synthetic 16-bit RGB frame
  silvercraft export-rgb16le <width> <height> <input.raw> <new.tif>
                                           Save and verify an externally supplied packed RGB16LE plane
  silvercraft mcp --output-dir <folder>    Start the native stdio MCP server";

fn dimension(value: &OsStr) -> io::Result<u32> {
    value
        .to_str()
        .and_then(|s| s.parse().ok())
        .filter(|&n| n > 0)
        .ok_or_else(|| {
            io::Error::new(
                io::ErrorKind::InvalidInput,
                "Width and height must be positive 32-bit integers.",
            )
        })
}

fn run() -> Result<(), Box<dyn std::error::Error>> {
    let args: Vec<_> = std::env::args_os().skip(1).collect();
    match args.as_slice() {
        [] => desktop::launch()?,
        [command] if command == OsStr::new("--help") || command == OsStr::new("-h") => {
            println!("{USAGE}")
        }
        [command] if command == OsStr::new("--version") => {
            println!("SilverCraft {}", env!("CARGO_PKG_VERSION"))
        }
        [command] if command == OsStr::new("list-devices") => println!(
            "{}",
            serde_json::to_string_pretty(&silvercraft::scanner_candidates()?)?
        ),
        [command, path] if command == OsStr::new("export-replay") => println!(
            "{}",
            serde_json::to_string_pretty(&silvercraft::export_replay(Path::new(path))?)?
        ),
        [command, width, height, input, output] if command == OsStr::new("export-rgb16le") => {
            println!(
                "{}",
                serde_json::to_string_pretty(&silvercraft::export_rgb16le(
                    dimension(width)?,
                    dimension(height)?,
                    Path::new(input),
                    Path::new(output)
                )?)?
            )
        }
        [command, flag, path]
            if command == OsStr::new("mcp") && flag == OsStr::new("--output-dir") =>
        {
            silvercraft::mcp::serve(Path::new(path))?
        }
        _ => return Err(io::Error::new(io::ErrorKind::InvalidInput, USAGE).into()),
    }
    Ok(())
}

fn main() -> std::process::ExitCode {
    match run() {
        Ok(()) => std::process::ExitCode::SUCCESS,
        Err(error) => {
            eprintln!("{error}");
            std::process::ExitCode::FAILURE
        }
    }
}
