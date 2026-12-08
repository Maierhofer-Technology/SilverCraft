use epson_v850::{
    BedRect, FilmMount, FilmPolarity, ScanChannels, ScanPlan, ScanRequest, ScanSource,
    WORKER_PROTOCOL,
};
use std::{io, process::ExitCode};

const USAGE: &str = "Usage: silvercraft-epson-v850 [--version | --protocol | --capabilities | --plan SOURCE POLARITY X_UM Y_UM WIDTH_UM HEIGHT_UM PPI CHANNELS]\nSOURCE: reflective, 35mm-strip, 35mm-slide, 120, 4x5, film-guide, fluid-mount\nPOLARITY: positive, negative (use positive for reflective)\nCHANNELS: rgb16, rgb-ir16";

fn describe_plan(args: &[String]) -> Result<(), Box<dyn std::error::Error>> {
    let [source, polarity, x, y, width, height, ppi, channels] = args else {
        return Err(io::Error::other(USAGE).into());
    };
    let polarity = match polarity.as_str() {
        "positive" => FilmPolarity::Positive,
        "negative" => FilmPolarity::Negative,
        _ => return Err(io::Error::other("Use positive or negative for polarity.").into()),
    };
    let source = if source == "reflective" {
        if polarity == FilmPolarity::Negative {
            return Err(io::Error::other("Negative polarity requires a film source.").into());
        }
        ScanSource::Reflective
    } else {
        let mount = match source.as_str() {
            "35mm-strip" => FilmMount::Holder35MmStrip,
            "35mm-slide" => FilmMount::Holder35MmSlide,
            "120" => FilmMount::Holder120,
            "4x5" => FilmMount::Holder4x5,
            "film-guide" => FilmMount::FilmAreaGuide,
            "fluid-mount" => FilmMount::FluidMount,
            _ => return Err(io::Error::other("Unknown Epson scan source.").into()),
        };
        ScanSource::Transparency { mount, polarity }
    };
    let channels = match channels.as_str() {
        "rgb16" => ScanChannels::Rgb16,
        "rgb-ir16" => ScanChannels::RgbIr16,
        _ => return Err(io::Error::other("Use rgb16 or rgb-ir16 for channels.").into()),
    };
    let plan = ScanPlan::new(ScanRequest {
        source,
        crop: BedRect {
            x_um: x.parse()?,
            y_um: y.parse()?,
            width_um: width.parse()?,
            height_um: height.parse()?,
        },
        resolution_ppi: ppi.parse()?,
        channels,
    })?;
    let crop = plan.pixel_crop();
    println!(
        "{{\"x\":{},\"y\":{},\"width\":{},\"height\":{},\"unpacked_bytes\":{},\"capture_verified\":false}}",
        crop.x,
        crop.y,
        crop.width,
        crop.height,
        plan.byte_count(),
    );
    Ok(())
}

fn run() -> Result<(), Box<dyn std::error::Error>> {
    let args: Vec<_> = std::env::args().skip(1).collect();
    let Some((command, parameters)) = args.split_first() else {
        println!("{USAGE}");
        return Ok(());
    };
    if command == "--plan" {
        return describe_plan(parameters);
    }
    if !parameters.is_empty() {
        return Err(io::Error::other(USAGE).into());
    }
    match command.as_str() {
        "--version" => println!("{}", env!("CARGO_PKG_VERSION")),
        "--protocol" => println!("{WORKER_PROTOCOL}"),
        "--capabilities" => println!(
            "{}",
            r#"{"driver":"epson-v850","offline_planning":true,"capture_verified":false,"infrared_verified":false}"#
        ),
        "--help" => println!("{USAGE}"),
        _ => return Err(io::Error::other(USAGE).into()),
    }
    Ok(())
}

fn main() -> ExitCode {
    match run() {
        Ok(()) => ExitCode::SUCCESS,
        Err(error) => {
            eprintln!("{error}");
            ExitCode::FAILURE
        }
    }
}
