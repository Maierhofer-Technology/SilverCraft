//! Prepare saved captures off the UI thread. Only the UI owns GPU textures.
use super::{
    Carrier, FilmProof, FrameSource, Histogram, Operation, RawFrame, ShadingCalibration,
    TextureHandle, Workspace, display_name, egui, open_rgb16_tiff_with_shading, project_frames,
    retouch, settings::Preferences, slides,
};
use std::{
    io,
    path::{Path, PathBuf},
    sync::{Arc, Mutex},
};

pub(super) struct Preview {
    pub image: egui::ColorImage,
    pub histogram: Histogram,
    pub proof: FilmProof,
}

impl Preview {
    pub(super) fn upload(self, ctx: &egui::Context) -> (TextureHandle, Histogram, FilmProof) {
        (
            ctx.load_texture("film-preview", self.image, egui::TextureOptions::LINEAR),
            self.histogram,
            self.proof,
        )
    }
}

struct Opened {
    frame: RawFrame,
    shading: Option<ShadingCalibration>,
    analog_date: Option<String>,
    carrier: Option<Carrier>,
    synthetic: bool,
    overview: Option<io::Result<slides::Overview>>,
    pub(super) recipe: Option<silvercraft::recipes::Recipe>,
}

impl Opened {
    fn read(path: &Path) -> io::Result<Self> {
        if !path.metadata()?.is_file() {
            return Err(io::Error::other("Open a regular TIFF file."));
        }
        let recipe = silvercraft::recipes::read_tiff_request(path);
        let fingerprint = slides::is_slides(recipe.as_ref()).then(|| slides::fingerprint(path));
        let (frame, shading) = open_rgb16_tiff_with_shading(path)?;
        let overview = fingerprint
            .filter(|_| {
                recipe.as_ref().is_some_and(|r| {
                    r.crop_um.is_none() && (frame.width(), frame.height()) == (r.width, r.height)
                })
            })
            .map(|hash| slides::Overview::read(path, hash?, &frame));
        // A saved request records the original medium even when a different
        // scanner is active. Older slide captures only have the carrier marker.
        let carrier = recipe
            .as_ref()
            .map(|request| request.carrier)
            .or_else(|| silvercraft::is_mounted_slide_tiff(path).then_some(Carrier::MountedSlide));
        Ok(Self {
            frame,
            shading,
            analog_date: silvercraft::metadata::analog_date(path),
            carrier,
            synthetic: silvercraft::is_synthetic_tiff(path),
            overview,
            recipe,
        })
    }

    fn invert(&self, preferences: Preferences) -> bool {
        !slides::is_slides(self.recipe.as_ref()) && preferences.invert_frame(self.carrier)
    }
}

pub(super) struct Ready {
    path: PathBuf,
    summary: String,
    files: Option<io::Result<Vec<PathBuf>>>,
    result: io::Result<(Opened, Preview)>,
}

fn texture_limit(ctx: &egui::Context) -> usize {
    ctx.input(|i| i.max_texture_side).clamp(1, 4096)
}

fn stride(frame: &RawFrame, limit: usize) -> usize {
    (frame.width().max(frame.height()) as usize).div_ceil(limit)
}

impl Workspace {
    #[cfg(test)]
    pub(super) fn open_test_file(&mut self, ctx: &egui::Context, path: PathBuf) {
        self.open_file(ctx, path);
        let Operation::CaptureReady(ready) = self
            .operation
            .take()
            .unwrap()
            .recv_timeout(std::time::Duration::from_secs(45))
            .unwrap()
            .unwrap()
        else {
            panic!("Expected an opened TIFF.")
        };
        self.install_capture(ctx, *ready);
    }

    pub(super) fn preview_step(ctx: &egui::Context, frame: &RawFrame) -> usize {
        stride(frame, texture_limit(ctx))
    }

    fn install_file(&mut self, ctx: &egui::Context, path: PathBuf, file: Opened, preview: Preview) {
        // A manual proof selection belongs to the displayed frame only.
        self.frame_carrier = file.carrier;
        self.invert_preview = preview.proof.0.is_some();
        (self.texture, self.histogram, self.proof) = preview.upload(ctx);
        self.histogram.synthetic = file.synthetic;
        self.saved_recipe = file.recipe;
        self.repair = retouch::Panel::default();
        self.frame = Arc::new(file.frame);
        self.shading = file.shading;
        self.density.clear_sample();
        self.analog_date = file.analog_date;
        self.source = FrameSource::File(path);
        self.install_slides(file.overview);
    }

    pub(super) fn open_file(&mut self, ctx: &egui::Context, path: PathBuf) {
        self.status = display_name(&path).to_owned();
        self.open_existing(ctx, path);
    }

    pub(super) fn open_existing(&mut self, ctx: &egui::Context, path: PathBuf) {
        self.slides.dialog = None;
        self.queue_capture(ctx, path, None, false);
    }

    pub(super) fn load_capture(&mut self, ctx: &egui::Context, path: PathBuf) {
        self.queue_capture(ctx, path, None, true);
    }

    fn queue_capture(
        &mut self,
        ctx: &egui::Context,
        path: PathBuf,
        loaded: Option<Opened>,
        refresh: bool,
    ) {
        let limit = texture_limit(ctx);
        let preferences = self.preferences;
        let folder = self.folder.clone().filter(|_| refresh);
        let summary = self.status.clone();
        let progress = if self.slides.pending.is_some() {
            format!("{summary} · Checking holder positions…")
        } else {
            format!("{summary} · Preparing preview…")
        };
        self.start_operation(ctx, &progress, move || {
            let files = folder.map(|folder| project_frames(&folder));
            // A full 2400 ppi frame alone is over 300 MiB. Serialize these
            // allocations across tabs without blocking either scanner or UI.
            static PREPARING: Mutex<()> = Mutex::new(());
            let _guard = PREPARING.lock().unwrap_or_else(|error| error.into_inner());
            let result = loaded.map_or_else(|| Opened::read(&path), Ok).map(|file| {
                let step = stride(&file.frame, limit);
                let invert = file.invert(preferences);
                let preview =
                    Self::prepare_preview(&file.frame, invert, file.shading.as_ref(), step);
                (file, preview)
            });
            Ok(Operation::CaptureReady(Box::new(Ready {
                path,
                summary,
                files,
                result,
            })))
        });
    }

    pub(super) fn install_capture(&mut self, ctx: &egui::Context, ready: Ready) {
        self.status = ready.summary;
        match ready.files {
            Some(Ok(files)) => self.files = files,
            Some(Err(error)) => self
                .status
                .push_str(&format!(" · Could not list project frames: {error}")),
            None => {}
        }
        match ready.result {
            Ok((file, preview)) => {
                if preview.proof.0.is_some() != file.invert(self.preferences)
                    || preview
                        .image
                        .size
                        .iter()
                        .any(|&side| side > texture_limit(ctx))
                {
                    // A change during decoding must never install a stale proof.
                    // Move the original samples back without copying or rereading.
                    drop(preview);
                    self.queue_capture(ctx, ready.path, Some(file), false);
                    return;
                }
                self.install_file(ctx, ready.path, file, preview);
            }
            Err(error) => {
                self.slides.pending = None;
                self.status.push_str(&format!(
                    " · Could not open {}: {error}",
                    ready.path.display()
                ));
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::desktop::{ScanFocusReport, export_replay, replay_frame, series, settings};
    use std::{sync::mpsc, time::Duration};

    fn deliver(tab: &mut Workspace, ctx: &egui::Context, message: Operation) {
        let (sender, receiver) = mpsc::channel();
        sender.send(Ok(message)).unwrap();
        tab.operation = Some(receiver);
        tab.poll_operation(ctx);
    }

    fn next(tab: &mut Workspace) -> Operation {
        tab.operation
            .take()
            .unwrap()
            .recv_timeout(Duration::from_secs(10))
            .unwrap()
            .unwrap()
    }

    fn synthetic_image(path: &Path, metadata: &str) {
        use tiff::{
            encoder::{TiffEncoder, colortype},
            tags::Tag,
        };
        let mut writer = TiffEncoder::new(std::fs::File::create(path).unwrap()).unwrap();
        let mut image = writer.new_image::<colortype::RGB16>(2, 1).unwrap();
        image
            .encoder()
            .write_tag(
                Tag::ImageDescription,
                format!("Generated by SilverCraft\nSynthetic image.\n{metadata}").as_str(),
            )
            .unwrap();
        image
            .write_data(&[0x1234, 0x5678, 0x9abc, 0xdef0, 0x1100, 0xffff])
            .unwrap();
    }

    #[test]
    fn preview_polarity_follows_media_and_manual_changes_stay_on_one_frame() {
        let ctx = egui::Context::default();
        let mut tab = Workspace::new(&ctx, settings::Preferences::default());
        let preview = |carrier| Operation::Preview {
            frame: replay_frame(),
            carrier,
        };
        for (carrier, source, view) in [
            (
                Carrier::MountedSlide,
                "Mounted slide preview",
                "Transmission",
            ),
            (
                Carrier::EpsonReflective,
                "Epson paper preview",
                "Reflective",
            ),
        ] {
            deliver(&mut tab, &ctx, preview(carrier));
            assert_eq!(tab.frame_carrier, Some(carrier));
            assert_eq!(tab.active_frame_name(), source);
            assert!(tab.status.contains(source));
            assert_eq!(tab.display_label(), view);
            assert!(!tab.invert_preview && tab.proof.0.is_none());
            let mut preferences = tab.preferences;
            preferences.positive_preview = false;
            tab.apply_preferences(&ctx, preferences);
            preferences.positive_preview = true;
            tab.apply_preferences(&ctx, preferences);
            assert!(!tab.invert_preview);
            tab.invert_preview = true;
            tab.sync_preview(&ctx);
            assert!(tab.proof.0.is_some());
            assert_eq!(tab.display_label(), "Inverted proof");
            deliver(&mut tab, &ctx, preview(carrier));
            assert!(!tab.invert_preview && tab.proof.0.is_none());
        }
        for carrier in [Carrier::EpsonHolder, Carrier::FilmStrip] {
            deliver(&mut tab, &ctx, preview(carrier));
            assert_eq!(tab.frame_carrier, Some(carrier));
            assert!(tab.invert_preview && tab.proof.0.is_some());
            assert_eq!(tab.display_label(), "Positive proof");
        }
    }

    #[test]
    fn saved_slide_opens_once_in_transmission_then_reopens_without_inversion() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("synthetic-slide.tiff");
        let negative = dir.path().join("synthetic-negative.tiff");
        synthetic_image(&path, "SilverCraft carrier: mounted-slide");
        export_replay(&negative).unwrap();
        let bytes = std::fs::read(&path).unwrap();
        let ctx = egui::Context::default();
        let mut tab = Workspace::new(&ctx, settings::Preferences::default());
        assert!(tab.invert_preview);
        deliver(
            &mut tab,
            &ctx,
            Operation::Saved {
                path: path.clone(),
                focus: None,
            },
        );
        let ready = next(&mut tab);
        deliver(&mut tab, &ctx, ready);
        assert!(tab.operation.is_none());
        assert_eq!(tab.frame_carrier, Some(Carrier::MountedSlide));
        assert!(!tab.invert_preview && tab.proof.0.is_none());
        assert!(tab.histogram.synthetic);
        assert_eq!(tab.histogram.measurements.channels[2].at_full, 1);
        assert_eq!(
            tab.proof.color(0, [0x1234, 0x5678, 0x9abc], None),
            egui::Color32::from_rgb(0x12, 0x56, 0x9a)
        );
        tab.invert_preview = true;
        tab.sync_preview(&ctx);
        assert!(tab.histogram.synthetic);
        assert_eq!(tab.histogram.measurements.channels[2].at_full, 1);
        tab.open_test_file(&ctx, path.clone());
        assert_eq!(tab.frame_carrier, Some(Carrier::MountedSlide));
        assert!(!tab.invert_preview && tab.proof.0.is_none());
        tab.open_test_file(&ctx, negative);
        assert_eq!(tab.frame_carrier, None);
        assert!(tab.invert_preview && tab.proof.0.is_some());
        assert_eq!(std::fs::read(path).unwrap(), bytes);
    }

    #[test]
    fn reflective_recipe_sets_a_positive_view_on_capture_and_reopen_without_leaking_to_film() {
        let dir = tempfile::tempdir().unwrap();
        let paper = dir.path().join("synthetic-paper.tiff");
        let film = dir.path().join("synthetic-film.tiff");
        synthetic_image(
            &paper,
            r#"SilverCraft capture request: {"driver_version":"0.2.0-dev.4","firmware":"1.11","carrier":"epson_reflective","resolution_ppi":300,"width":1344,"height":1952}"#,
        );
        export_replay(&film).unwrap();
        let bytes = std::fs::read(&paper).unwrap();
        let ctx = egui::Context::default();
        let mut tab = Workspace::new(&ctx, settings::Preferences::default());
        tab.load_capture(&ctx, paper.clone());
        let ready = next(&mut tab);
        deliver(&mut tab, &ctx, ready);
        assert_eq!(tab.frame_carrier, Some(Carrier::EpsonReflective));
        assert_eq!(
            tab.saved_recipe.as_ref().unwrap().carrier,
            Carrier::EpsonReflective
        );
        assert_eq!(tab.source_label(), "Synthetic TIFF");
        assert_eq!(tab.display_label(), "Reflective");
        assert_eq!(
            tab.proof.color(0, [0x1234, 0x5678, 0x9abc], None),
            egui::Color32::from_rgb(0x12, 0x56, 0x9a)
        );
        tab.invert_preview = true;
        tab.sync_preview(&ctx);
        assert_eq!(tab.display_label(), "Inverted proof");
        tab.open_test_file(&ctx, paper.clone());
        assert!(!tab.invert_preview && tab.proof.0.is_none());
        assert_eq!(tab.display_label(), "Reflective");
        assert_eq!(std::fs::read(paper).unwrap(), bytes);
        tab.open_test_file(&ctx, film);
        assert!(tab.saved_recipe.is_none() && tab.frame_carrier.is_none());
        assert_eq!(tab.display_label(), "Positive proof");
    }

    #[test]
    fn proof_change_during_capture_reuses_decoded_samples_and_keeps_focus_warning() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("synthetic.tiff");
        export_replay(&path).unwrap();
        let ctx = egui::Context::default();
        let mut tab = Workspace::new(&ctx, settings::Preferences::default());
        tab.folder = Some(dir.path().to_owned());
        tab.preferences.positive_preview = false;
        deliver(
            &mut tab,
            &ctx,
            Operation::Saved {
                path: path.clone(),
                focus: Some(ScanFocusReport {
                    before_scan: 2,
                    requested: 2,
                    after_scan: Some(3),
                    same_strip_index: true,
                    matched_before_and_after: false,
                    warning: Some("Check focus".into()),
                }),
            },
        );
        assert!(matches!(tab.source, FrameSource::Empty));
        let Operation::CaptureReady(ready) = next(&mut tab) else {
            panic!("missing preview")
        };
        let (file, preview) = ready.result.as_ref().unwrap();
        let samples = file.frame.samples().as_ptr();
        assert!(preview.proof.0.is_none());
        tab.preferences.positive_preview = true;
        deliver(&mut tab, &ctx, Operation::CaptureReady(ready));
        assert!(matches!(tab.source, FrameSource::Empty));
        let updated = next(&mut tab);
        deliver(&mut tab, &ctx, updated);
        assert!(tab.operation.is_none());
        assert_eq!(tab.selected_path(), Some(path.as_path()));
        assert_eq!(tab.files, [path]);
        assert!(tab.proof.0.is_some());
        assert_eq!(tab.frame.samples().as_ptr(), samples);
        assert_eq!(*tab.frame, replay_frame());
        assert_eq!(tab.reported_focus, Some(3));
        assert!(tab.status.contains("Check focus"));
    }

    #[test]
    fn unreadable_saved_capture_keeps_previous_view_and_series_error() {
        let ctx = egui::Context::default();
        let mut tab = Workspace::new(&ctx, settings::Preferences::default());
        tab.load_replay(&ctx);
        let previous = Arc::clone(&tab.frame);
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("truncated.tiff");
        std::fs::write(&path, b"incomplete TIFF").unwrap();
        tab.series = Some(Arc::new(series::Control::new(Some(2))));
        deliver(
            &mut tab,
            &ctx,
            Operation::SeriesFinished(series::Outcome {
                last_saved: Some((path.clone(), 42)),
                stop: Some(series::Stop::Failed("Transport stopped.".into())),
            }),
        );
        let failed = next(&mut tab);
        deliver(&mut tab, &ctx, failed);
        assert!(tab.operation.is_none());
        assert!(Arc::ptr_eq(&tab.frame, &previous));
        assert!(matches!(tab.source, FrameSource::Replay));
        assert_eq!(tab.folder_settings.next_number, 43);
        assert!(tab.status.contains("Transport stopped."));
        assert!(tab.status.contains("Could not open"));
        assert_eq!(std::fs::read(path).unwrap(), b"incomplete TIFF");
    }

    #[test]
    fn bounded_preview_still_histograms_every_source_sample() {
        let frame = RawFrame::new(6001, 3, vec![0; 6001 * 3 * 3]).unwrap();
        let step = stride(&frame, 256);
        let preview = Workspace::prepare_preview(&frame, false, None, step);
        assert_eq!(preview.image.size, [251, 1]);
        assert_eq!(preview.histogram.measurements.pixels, 6001 * 3);
        assert!(
            preview
                .histogram
                .bins
                .iter()
                .all(|channel| channel[0] == 6001 * 3)
        );
    }

    #[test]
    fn proof_shading_and_inversion_never_change_raw_histograms_or_percentiles() {
        let frame = RawFrame::new(2, 1, vec![512, 0, 65535, 1024, 4096, 32768]).unwrap();
        let shading = ShadingCalibration::from_means([4.0; 3], vec![[1.0; 3]; 2]).unwrap();
        let raw = Workspace::prepare_preview(&frame, false, None, 1);
        let proof = Workspace::prepare_preview(&frame, true, Some(&shading), 1);
        assert_ne!(raw.image.pixels, proof.image.pixels);
        assert_eq!(raw.histogram.bins, proof.histogram.bins);
        assert_eq!(&proof.histogram.bins[0][..2], &[1, 1]);
        let channels = &proof.histogram.measurements.channels;
        assert_eq!((channels[0].median, channels[0].max), (512, 1024));
        assert_eq!((channels[1].at_zero, channels[2].at_full), (1, 1));
    }

    #[test]
    fn narrow_measurements_keep_large_counts_readable_in_both_themes() {
        let ctx = egui::Context::default();
        super::super::theme::install(&ctx);
        let frame = RawFrame::new(1, 1, vec![0; 3]).unwrap();
        let mut histogram = Histogram::measure(&frame, None);
        histogram.measurements.channels[0].at_zero = 178_956_970;
        for theme in [egui::Theme::Light, egui::Theme::Dark] {
            ctx.set_theme(theme);
            let input = egui::RawInput {
                screen_rect: Some(egui::Rect::from_min_size(
                    egui::Pos2::ZERO,
                    egui::vec2(122.0, 400.0),
                )),
                ..Default::default()
            };
            let output = ctx.run_ui(input, |ui| {
                histogram.channel_table(ui, [egui::Color32::WHITE; 3]);
            });
            let count = output.shapes.iter().find_map(|s| match &s.shape {
                egui::Shape::Text(text) if text.galley.text() == "178956970" => {
                    Some(text.visual_bounding_rect())
                }
                _ => None,
            });
            output.drop_without_applying_deltas();
            let count = count.expect("full endpoint count");
            assert!(count.left() >= 48.0 && count.right() <= 122.0);
        }
    }
}
