use eframe::egui::{self, RichText};

const FULL_SCALE: [u16; 3] = [u16::MAX; 3];

#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) struct Sample {
    pub x: u32,
    pub y: u32,
    pub rgb: [u16; 3],
}

#[derive(Default)]
pub(super) struct Tool {
    pub enabled: bool,
    pub locked: Option<Sample>,
    live: Option<Sample>,
    reference: Option<[u16; 3]>,
}

impl Tool {
    pub fn clear_sample(&mut self) {
        self.locked = None;
        self.live = None;
    }

    pub fn update(&mut self, sample: Option<Sample>, clicked: bool) -> bool {
        let changed = self.live != sample || clicked;
        self.live = sample;
        if clicked && let Some(sample) = sample {
            self.locked = Some(sample);
        }
        changed
    }

    pub fn show(&mut self, ui: &mut egui::Ui) {
        ui.strong("Relative optical density");
        ui.small("Raw transmission RGB · log₁₀(reference / sample)");
        ui.small(if self.reference.is_some() {
            "Reference: selected RGB sample"
        } else {
            "Reference: 16-bit full scale"
        });
        if let Some(sample) = self.locked.or(self.live) {
            ui.label(format!("Pixel {}, {}", sample.x, sample.y));
            let reference = self.reference.unwrap_or(FULL_SCALE);
            for ((label, sample), reference) in
                ["R", "G", "B"].into_iter().zip(sample.rgb).zip(reference)
            {
                let reading = optical_density(sample, reference)
                    .map_or_else(|| "—".into(), |value| format!("{value:+.3} D"));
                ui.label(RichText::new(format!("{label}  {reading}")).monospace());
            }
        } else {
            ui.weak("Point at the image. Click to hold a reading.");
        }
        if let Some(sample) = self.locked {
            ui.horizontal_wrapped(|ui| {
                if ui
                    .add_enabled(
                        !sample.rgb.contains(&0),
                        egui::Button::new("Use as reference"),
                    )
                    .clicked()
                {
                    self.reference = Some(sample.rgb);
                    self.locked = None;
                }
                if ui.button("Release point").clicked() {
                    self.locked = None;
                }
            });
        }
        if self.reference.is_some() && ui.small_button("Reset reference").clicked() {
            self.reference = None;
        }
        ui.small("Relative reading from scanner samples. Zero has no finite reading.");
    }
}

fn optical_density(sample: u16, reference: u16) -> Option<f64> {
    (sample > 0 && reference > 0).then(|| (f64::from(reference) / f64::from(sample)).log10())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reads_relative_density_from_raw_samples() {
        assert_eq!(optical_density(1_000, 10_000), Some(1.0));
        assert_eq!(optical_density(10_000, 1_000), Some(-1.0));
        assert_eq!(optical_density(10_000, 10_000), Some(0.0));
        assert_eq!(optical_density(0, 10_000), None);
    }
}
