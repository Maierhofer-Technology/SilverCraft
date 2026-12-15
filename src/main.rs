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
  silvercraft install-epson-driver        Install or update the Epson V850 capture driver
  silvercraft scan-epson-v850 <new.tif> [--ppi 150|300|600|1200|2400|3200|4800|6400]
                                           Scan the Epson holder (center crop at 3200 ppi and above)
  silvercraft scan-epson-overview <new.tif> --ppi 150|300
                                           Archive the full measured dry-holder area
  silvercraft inspect-slides <overview.tif>
  silvercraft inspect-negatives <overview.tif>
  silvercraft export-negatives <overview.tif> <folder> <prefix> <first> <auto|1,2,3>
  silvercraft export-slides <overview.tif> <folder> <prefix> <first> <auto|3,5,8,10>
                                           Split a 12-slide overview into numbered RGB16 TIFFs
  silvercraft scan-epson-print <new.tif>   Scan a print at 300 ppi as a verified RGB16 TIFF
                                           Remove the film holder and fit the white document mat.
                                           Place the print face down in portrait orientation
                                           at the marked corner of the glass.
                                           The field is fixed at 113.79 × 165.27 mm.
  silvercraft scan-rps10m <new.tif> [--focus 1..30] [--infrared]
                                           Scan a strip frame at 1250 ppi. Infrared adds a
                                           second TIFF image and requires focus 1.
  silvercraft scan-rps10m <new.tif> --ppi 5000 --focus 1|8
                                           Single RGB strip frame at the verified starting gate
  silvercraft scan-rps10m <new.tif> --mounted-slide [--ppi <ppi>] [--exposure-percent 100|125]
                                           Scan a mounted slide without strip controls
  silvercraft measure-frame <frame.tif>    Report original RGB16 levels and endpoint counts
  silvercraft --device <location> scan-strip <folder> <prefix> <count|until-stop> [--infrared]
                                           With --infrared, each 1250 ppi frame at focus 1
                                           must include its infrared image or the run stops.
                                           Supervise the 35 mm strip as it advances between scans.
                                           At index 0, optical scans locate the first image
                                           from the leader, using up to two extra full steps
                                           and limited fine adjustments. Unclear alignment
                                           stops the run. The film can leave the rollers.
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
  silvercraft pair-infrared <rgb.tiff> <ir.tiff> <new.tiff>
                                           Pair RGB16 with registered Gray8 or Gray16 infrared
                                           Repeat the RGB path to confirm its second image as IR
  silvercraft export-repaired <source.tiff> <new.tiff> [--auto-ir <1..100>]
                                           Export saved edits to a derived RGB16 TIFF
                                           --auto-ir uses only the registered infrared plane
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

fn reflecta_options(
    mut args: &[std::ffi::OsString],
) -> io::Result<(bool, Option<u8>, silvercraft::ScanOptions)> {
    let mut slide = false;
    let mut infrared = false;
    let mut focus = None;
    let mut ppi = None;
    let mut exposure = None;
    while !args.is_empty() {
        args = match args {
            [flag, rest @ ..] if flag == "--mounted-slide" && !slide => {
                slide = true;
                rest
            }
            [flag, rest @ ..] if flag == "--infrared" && !infrared => {
                infrared = true;
                rest
            }
            [flag, value, rest @ ..] if flag == "--focus" && focus.is_none() => {
                focus = Some(number(value, 30)?);
                rest
            }
            [flag, value, rest @ ..] if flag == "--ppi" && ppi.is_none() => {
                ppi = Some(dimension(value)?);
                rest
            }
            [flag, value, rest @ ..] if flag == "--exposure-percent" && exposure.is_none() => {
                exposure = Some(number(value, u8::MAX)?);
                rest
            }
            _ => {
                return Err(io::Error::new(
                    io::ErrorKind::InvalidInput,
                    "Missing, repeated or unknown reflecta option.",
                ));
            }
        };
    }
    Ok((
        slide,
        focus.or(infrared.then_some(1)),
        silvercraft::ScanOptions {
            resolution_ppi: ppi.unwrap_or(1250),
            area: None,
            slide_exposure_percent: exposure,
            infrared,
        },
    ))
}

fn run() -> Result<(), Box<dyn std::error::Error>> {
    let args: Vec<_> = std::env::args_os().skip(1).collect();
    let (location, command_args) = match args.as_slice() {
        [flag, location, rest @ ..] if flag == OsStr::new("--device") => {
            if !matches!(
                rest.first().and_then(|a| a.to_str()),
                Some(
                    "scan-rps10m"
                        | "scan-strip"
                        | "scan-epson-v850"
                        | "scan-epson-overview"
                        | "scan-epson-print"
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
        [command, folder, prefix, count, options @ ..] if command == OsStr::new("scan-strip") => {
            let infrared = match options {
                [] => false,
                [flag] if flag == "--infrared" => true,
                _ => return Err(io::Error::new(io::ErrorKind::InvalidInput, USAGE).into()),
            };
            let address = location.ok_or("Choose a scanner with --device for a strip run.")?;
            let total = if count == "until-stop" {
                None
            } else {
                Some(
                    count
                        .to_str()
                        .and_then(|n| n.parse::<u32>().ok())
                        .filter(|n| *n > 0)
                        .ok_or("Choose a positive frame count or until-stop.")?,
                )
            };
            let plan = silvercraft::series::Plan {
                folder: Path::new(folder),
                prefix: prefix.to_str().ok_or("Choose a valid filename prefix.")?,
                first_number: 1,
                focus: infrared.then_some(1),
                options: silvercraft::ScanOptions {
                    infrared,
                    ..Default::default()
                },
            };
            silvercraft::naming::filename(plan.prefix, plan.first_number)?;
            let control = silvercraft::series::Control::new(total);
            let scanner = silvercraft::inspect_scanner(address)?;
            let outcome = silvercraft::series::scan_strip(&scanner, plan, &control, || {
                let activity = control.activity();
                if activity.is_empty() {
                    eprintln!("Verified {} frame(s).", control.completed());
                } else {
                    eprintln!("{activity}");
                }
            })?;
            println!(
                "{}",
                serde_json::json!({"completed":control.completed(), "outcome":outcome})
            );
            if let Some(silvercraft::series::Stop::CheckFilm(check)) = outcome.stop {
                return Err(check.to_string().into());
            }
            if outcome.stop.is_some() {
                return Err("Series stopped. Inspect the film position before continuing.".into());
            }
        }
        [command, path] if command == OsStr::new("measure-frame") => {
            let frame = silvercraft::open_rgb16_tiff(Path::new(path))?;
            println!(
                "{}",
                serde_json::to_string_pretty(&silvercraft::measurements::measure(&frame))?
            );
        }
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
        [command, path, flag, ppi]
            if command == OsStr::new("scan-epson-overview") && flag == OsStr::new("--ppi") =>
        {
            println!(
                "{}",
                serde_json::to_string_pretty(&silvercraft::scan_epson_overview_at(
                    location,
                    Path::new(path),
                    dimension(ppi)?
                )?)?
            );
        }
        [command, path] if command == OsStr::new("inspect-slides") => {
            println!(
                "{}",
                serde_json::to_string_pretty(&silvercraft::holder::inspect_slides(Path::new(
                    path
                ))?)?
            );
        }
        [command, path] if command == OsStr::new("inspect-negatives") => {
            println!(
                "{}",
                serde_json::to_string_pretty(&silvercraft::holder::inspect_negatives(Path::new(
                    path
                ))?)?
            );
        }
        [command, path, folder, prefix, first, selection]
            if command == OsStr::new("export-slides")
                || command == OsStr::new("export-negatives") =>
        {
            let numbers = match selection.to_str() {
                Some("auto") => None,
                Some(list) => Some(
                    list.split(',')
                        .map(str::parse::<u32>)
                        .collect::<Result<Vec<_>, _>>()?,
                ),
                None => return Err("Supply auto or a list of slide numbers.".into()),
            };
            use silvercraft::holder::templates::Layout;
            let layout = if command == OsStr::new("export-slides") {
                Layout::Slides
            } else {
                Layout::Negatives
            };
            let outcome = silvercraft::holder::export_layout(
                Path::new(path),
                Path::new(folder),
                prefix.to_str().ok_or("Supply a valid filename prefix.")?,
                dimension(first)?,
                layout,
                numbers.as_deref(),
            )?;
            println!("{}", serde_json::to_string_pretty(&outcome)?);
            if let Some(error) = outcome.stop {
                return Err(error.into());
            }
        }
        [command, path] if command == OsStr::new("scan-epson-print") => println!(
            "{}",
            serde_json::to_string_pretty(&silvercraft::scan_epson_print_at(
                location,
                Path::new(path)
            )?)?
        ),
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
        [command, path, options @ ..] if command == OsStr::new("scan-rps10m") => {
            let (mounted, focus, settings) = reflecta_options(options)?;
            println!(
                "{}",
                serde_json::to_string_pretty(&silvercraft::scan_reflecta(
                    location,
                    Path::new(path),
                    mounted,
                    focus,
                    settings
                )?)?
            );
        }
        [command, step] if command == OsStr::new("move-rps10m") => {
            println!(
                "{}",
                serde_json::to_string_pretty(&silvercraft::move_rps_at(
                    location,
                    direction(step)?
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
        [command, rgb, infrared, output] if command == OsStr::new("pair-infrared") => {
            let report = silvercraft::repair_io::pair_infrared(
                Path::new(rgb),
                Path::new(infrared),
                Path::new(output),
            )?;
            println!("{}", serde_json::to_string_pretty(&report)?);
        }
        [command, input, output, options @ ..] if command == OsStr::new("export-repaired") => {
            let (source, output) = (Path::new(input), Path::new(output));
            let report = match options {
                [] => silvercraft::repair_io::export_repaired(source, output)?,
                [flag, sensitivity] if flag == OsStr::new("--auto-ir") => {
                    silvercraft::repair_io::export_auto(source, output, number(sensitivity, 100)?)?
                }
                _ => return Err(io::Error::new(io::ErrorKind::InvalidInput, USAGE).into()),
            };
            println!("{}", serde_json::to_string_pretty(&report)?);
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

#[cfg(test)]
mod tests {
    use super::*;
    use std::ffi::OsString;

    #[test]
    fn infrared_is_explicit_and_never_replaces_a_requested_focus() {
        let (_, focus, options) = reflecta_options(&[]).unwrap();
        assert!(!options.infrared);
        assert_eq!(focus, None);
        let (slide, focus, options) = reflecta_options(&["--infrared".into()]).unwrap();
        assert!(!slide && options.infrared);
        assert_eq!(focus, Some(1));
        assert_eq!(options.resolution_ppi, 1250);
        assert!(options.area.is_none() && options.slide_exposure_percent.is_none());
        // The core must see conflicting values so it can reject them before USB.
        let args = ["--focus", "2", "--infrared"].map(OsString::from);
        assert_eq!(reflecta_options(&args).unwrap().1, Some(2));
        assert!(reflecta_options(&["--infrared".into(), "--infrared".into()]).is_err());
    }
}
