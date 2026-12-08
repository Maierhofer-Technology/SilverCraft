use std::{
    ffi::OsStr,
    io,
    path::{Path, PathBuf},
};
mod desktop;

const USAGE: &str = "SilverCraft
  silvercraft                              Open the scan workspace
  silvercraft view <frame.tif>…             Open RGB16 TIFFs in the scan workspace
  silvercraft project <folder>             Inspect a SilverCraft project folder
  silvercraft install-rps-driver          Install or update the reflecta RPS 10M driver
  silvercraft install-epson-driver        Install or update the Epson V850 planning driver
  silvercraft scan-epson-v850 <new.tif> [--ppi 150|300]
                                           Scan the verified Epson film-holder crop
  silvercraft scan-rps10m <new.tif> [--focus 1..30]  Scan the current film gate at 1250 ppi
  silvercraft move-rps10m <next|previous>  Request one relative film-frame step
  silvercraft focus-rps10m [1..30]         Read or set manual focus
  silvercraft nudge-rps10m <next|previous> [steps]   Adjust film registration
  silvercraft film-status-rps10m           Read the scanner state without moving film
  silvercraft inspect-scanner <location>   Identify one source and report capabilities
  silvercraft --device <location> <scanner command>  Address one listed USB device
  silvercraft list-devices                 List USB scanner family candidates as JSON
  silvercraft export-replay <new.tif>      Save and verify a synthetic 16-bit RGB frame
  silvercraft export-rgb16le <width> <height> <input.raw> <new.tif>
                                           Save and verify an externally supplied packed RGB16LE plane
  silvercraft export-rgbi16le <width> <height> <rgb.raw> <ir.raw> <new.tif>
                                           Archive aligned RGB16LE and Gray16LE infrared planes
  silvercraft export-dng <archive.tiff> <new.dng>
                                           Export the archive's RGB samples as a linear DNG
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

fn direction(value: &OsStr) -> io::Result<silvercraft::FilmDirection> {
    match value.to_str() {
        Some("next") => Ok(silvercraft::FilmDirection::Next),
        Some("previous") => Ok(silvercraft::FilmDirection::Previous),
        _ => Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            "Choose next or previous.",
        )),
    }
}

fn number(value: &OsStr, maximum: u8) -> io::Result<u8> {
    value
        .to_str()
        .and_then(|s| s.parse().ok())
        .filter(|n| (1..=maximum).contains(n))
        .ok_or_else(|| {
            io::Error::new(
                io::ErrorKind::InvalidInput,
                format!("Choose an integer from 1 to {maximum}."),
            )
        })
}

fn usb_location(value: &OsStr) -> io::Result<&str> {
    let location = value
        .to_str()
        .ok_or_else(|| io::Error::new(io::ErrorKind::InvalidInput, "Invalid USB location."))?;
    reflecta_rps10m::transport::validate_usb_location(location)?;
    Ok(location)
}

fn run() -> Result<(), Box<dyn std::error::Error>> {
    let args: Vec<_> = std::env::args_os().skip(1).collect();
    let (location, command_args) = match args.as_slice() {
        [flag, location, rest @ ..] if flag == OsStr::new("--device") => {
            if !matches!(
                rest.first().and_then(|a| a.to_str()),
                Some(
                    "scan-rps10m"
                        | "scan-epson-v850"
                        | "move-rps10m"
                        | "focus-rps10m"
                        | "nudge-rps10m"
                        | "film-status-rps10m"
                )
            ) {
                return Err(io::Error::new(
                    io::ErrorKind::InvalidInput,
                    "--device needs a scanner command.",
                )
                .into());
            }
            (Some(usb_location(location)?), rest)
        }
        rest => (None, rest),
    };
    match command_args {
        [command, location] if command == OsStr::new("inspect-scanner") => {
            println!(
                "{}",
                serde_json::to_string_pretty(&silvercraft::inspect_scanner(usb_location(
                    location
                )?)?)?
            );
        }
        [] => desktop::launch(Vec::new(), None)?,
        [command] if command == OsStr::new("install-rps-driver") => {
            println!("{}", desktop::install_rps_driver()?);
        }
        [command] if command == OsStr::new("install-epson-driver") => {
            println!("{}", desktop::install_epson_driver()?);
        }
        [command, folder] if command == OsStr::new("project") => {
            desktop::launch(Vec::new(), Some(PathBuf::from(folder)))?
        }
        [command, paths @ ..] if command == OsStr::new("view") && !paths.is_empty() => {
            desktop::launch(paths.iter().map(PathBuf::from).collect(), None)?
        }
        [command, path] if command == OsStr::new("scan-epson-v850") => println!(
            "{}",
            serde_json::to_string_pretty(&silvercraft::scan_epson_v850_at(
                location,
                Path::new(path),
                300
            )?)?
        ),
        [command, path, flag, resolution]
            if command == OsStr::new("scan-epson-v850") && flag == OsStr::new("--ppi") =>
        {
            println!(
                "{}",
                serde_json::to_string_pretty(&silvercraft::scan_epson_v850_at(
                    location,
                    Path::new(path),
                    dimension(resolution)?
                )?)?
            )
        }
        [command, path] if command == OsStr::new("scan-rps10m") => println!(
            "{}",
            serde_json::to_string_pretty(&silvercraft::scan_rps_at(
                location,
                Path::new(path),
                None
            )?)?
        ),
        [command, step] if command == OsStr::new("move-rps10m") => {
            println!(
                "{}",
                serde_json::to_string_pretty(&silvercraft::move_rps_at(
                    location,
                    direction(step)?
                )?)?
            );
        }
        [command, path, flag, position]
            if command == OsStr::new("scan-rps10m") && flag == OsStr::new("--focus") =>
        {
            println!(
                "{}",
                serde_json::to_string_pretty(&silvercraft::scan_rps_at(
                    location,
                    Path::new(path),
                    Some(number(position, 30)?)
                )?)?
            );
        }
        [command, value @ ..] if command == OsStr::new("focus-rps10m") && value.len() <= 1 => {
            let position = value.first().map(|value| number(value, 30)).transpose()?;
            println!(
                "{}",
                serde_json::to_string_pretty(&silvercraft::focus_rps_at(location, position)?)?
            );
        }
        [command, step, count @ ..]
            if command == OsStr::new("nudge-rps10m") && count.len() <= 1 =>
        {
            let count = count
                .first()
                .map(|n| number(n, u8::MAX))
                .transpose()?
                .unwrap_or(1);
            println!(
                "{}",
                serde_json::to_string_pretty(&silvercraft::nudge_rps_at(
                    location,
                    direction(step)?,
                    count
                )?)?
            );
        }
        [command] if command == OsStr::new("film-status-rps10m") => {
            println!("{:02x?}", silvercraft::film_status_at(location)?);
        }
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
        [command, width, height, rgb, infrared, output]
            if command == OsStr::new("export-rgbi16le") =>
        {
            println!(
                "{}",
                serde_json::to_string_pretty(&silvercraft::export_rgb16le_with_infrared(
                    dimension(width)?,
                    dimension(height)?,
                    Path::new(rgb),
                    Path::new(infrared),
                    Path::new(output)
                )?)?
            )
        }
        [command, input, output] if command == OsStr::new("export-dng") => {
            println!(
                "{}",
                serde_json::to_string_pretty(&silvercraft::dng::export_tiff(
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
