use epson_v850::{
    BedRect, FilmMount, FilmPolarity, ScanChannels, ScanPlan, ScanRequest, ScanSource,
};

fn main() -> Result<(), epson_v850::PlanError> {
    let plan = ScanPlan::new(ScanRequest {
        source: ScanSource::Transparency {
            mount: FilmMount::FluidMount,
            polarity: FilmPolarity::Negative,
        },
        crop: BedRect {
            x_um: 29_100,
            y_um: 38_500,
            width_um: 60_000,
            height_um: 66_000,
        },
        resolution_ppi: 2400,
        channels: ScanChannels::RgbIr16,
    })?;
    let crop = plan.pixel_crop();
    println!(
        "Offline crop at ({}, {}), {} × {} pixels and {} unpacked sample bytes",
        crop.x,
        crop.y,
        crop.width,
        crop.height,
        plan.byte_count(),
    );
    println!("{}", plan.capture_availability());
    Ok(())
}
