use eframe::egui;
use silvercraft::metadata::AnalogDate;
use std::{
    collections::HashSet,
    io,
    path::{Path, PathBuf},
};

use super::{display_name, naming};

pub(super) struct Edit {
    pub source: PathBuf,
    pub destination: PathBuf,
    pub date: Option<AnalogDate>,
}

pub(super) struct Dialog {
    selected: Option<PathBuf>,
    project: Vec<PathBuf>,
    all: bool,
    reverse: bool,
    change_date: bool,
    date: String,
    time: String,
    interval: u32,
    rename: bool,
    prefix: String,
    start: u32,
}

impl Dialog {
    pub fn new(selected: Option<PathBuf>, project: Vec<PathBuf>, prefix: String) -> Self {
        let date = selected
            .as_deref()
            .and_then(silvercraft::metadata::analog_date)
            .unwrap_or_default();
        let (date, time) = date.split_once(' ').unwrap_or((&date, ""));
        Self {
            all: selected.is_none(),
            selected,
            project,
            reverse: false,
            change_date: true,
            date: date.into(),
            time: time.into(),
            interval: 0,
            rename: false,
            prefix,
            start: 1,
        }
    }

    fn plan(&self) -> io::Result<Vec<Edit>> {
        let paths = if self.all {
            self.project.as_slice()
        } else {
            self.selected.as_slice()
        };
        if paths.is_empty() || !(self.change_date || self.rename) {
            return Ok(Vec::new());
        }
        let date = self
            .change_date
            .then(|| AnalogDate::parse(&self.date, &self.time))
            .transpose()?;
        let mut names = HashSet::new();
        let mut edits = Vec::new();
        for index in 0..paths.len() {
            let source = &paths[if self.reverse {
                paths.len() - 1 - index
            } else {
                index
            }];
            let date = date
                .map(|date| date.advance(u64::from(self.interval) * index as u64))
                .transpose()?;
            let destination = if self.rename {
                let number = self
                    .start
                    .checked_add(u32::try_from(index).map_err(io::Error::other)?)
                    .ok_or_else(|| io::Error::other("The sequence number exceeds its range."))?;
                source.with_file_name(naming::filename(&self.prefix, number)?)
            } else {
                source.clone()
            };
            if destination != *source {
                check_new_path(&destination)?;
                check_new_path(&silvercraft::repair::sidecar_path(&destination))?;
            }
            if !names.insert(destination.clone()) {
                return Err(io::Error::other("Two frames would receive the same name."));
            }
            edits.push(Edit {
                source: source.clone(),
                destination,
                date,
            });
        }
        Ok(edits)
    }

    pub fn show(&mut self, ctx: &egui::Context) -> (bool, Option<Vec<Edit>>) {
        let mut edits = None;
        let mut close = false;
        let response = egui::Modal::new(egui::Id::new("edit-archive-frames")).show(ctx, |ui| {
            ui.set_width((ctx.content_rect().width() - 44.0).clamp(270.0, 490.0));
            ui.heading("Edit frames");
            egui::ScrollArea::vertical()
                .max_height((ctx.content_rect().height() - 120.0).max(170.0))
                .show(ui, |ui| {
                    ui.horizontal_wrapped(|ui| {
                        ui.add_enabled_ui(self.selected.is_some(), |ui| {
                            ui.radio_value(&mut self.all, false, "Selected frame");
                        });
                        ui.add_enabled_ui(!self.project.is_empty(), |ui| {
                            ui.radio_value(
                                &mut self.all,
                                true,
                                format!("All project frames ({})", self.project.len()),
                            );
                        });
                    });
                    ui.separator();
                    ui.checkbox(&mut self.change_date, "Set approximate analog capture date");
                    if self.change_date {
                        ui.horizontal_wrapped(|ui| {
                            ui.label("Date");
                            ui.add(
                                egui::TextEdit::singleline(&mut self.date)
                                    .hint_text("YYYY-MM-DD")
                                    .desired_width(135.0),
                            );
                            ui.label("Time");
                            ui.add(
                                egui::TextEdit::singleline(&mut self.time)
                                    .hint_text("Optional HH:MM:SS")
                                    .desired_width(135.0),
                            );
                        });
                        ui.small(
                            "Enter a year, year and month, or full date. Add the time when known.",
                        );
                        if self.all {
                            ui.horizontal(|ui| {
                                ui.label("Interval per frame");
                                ui.add(
                                    egui::DragValue::new(&mut self.interval)
                                        .range(0..=86_400)
                                        .suffix(" s"),
                                );
                            });
                        }
                    }
                    ui.separator();
                    ui.checkbox(&mut self.rename, "Rename and number files");
                    if self.rename {
                        ui.horizontal_wrapped(|ui| {
                            ui.label("Name prefix");
                            ui.add(
                                egui::TextEdit::singleline(&mut self.prefix).desired_width(215.0),
                            );
                        });
                        ui.horizontal(|ui| {
                            ui.label("Start number");
                            ui.add(egui::DragValue::new(&mut self.start).range(0..=u32::MAX));
                        });
                    }
                    if self.all && (self.rename || self.interval != 0) {
                        ui.horizontal_wrapped(|ui| {
                            ui.label("Filename order");
                            ui.radio_value(&mut self.reverse, false, "Ascending");
                            ui.radio_value(&mut self.reverse, true, "Descending");
                        });
                    }
                });
            ui.separator();
            let plan = self.plan();
            match &plan {
                Ok(items) => {
                    for item in items
                        .first()
                        .into_iter()
                        .chain(items.last().filter(|_| items.len() > 1))
                    {
                        let name = display_name(&item.destination);
                        if let Some(date) = item.date {
                            ui.small(format!("{name} · {}", date.label()));
                        } else {
                            ui.small(name);
                        }
                    }
                }
                Err(error) => {
                    ui.colored_label(ui.visuals().error_fg_color, error.to_string());
                }
            }
            ui.horizontal(|ui| {
                if ui.button("Cancel").clicked() {
                    close = true;
                }
                if ui
                    .add_enabled(
                        plan.as_ref().is_ok_and(|plan| !plan.is_empty()),
                        egui::Button::new("Apply"),
                    )
                    .clicked()
                {
                    close = true;
                    edits = plan.ok();
                }
            });
        });
        (close || response.should_close(), edits)
    }
}

fn check_new_path(path: &Path) -> io::Result<()> {
    match path.symlink_metadata() {
        Ok(_) => Err(io::Error::new(
            io::ErrorKind::AlreadyExists,
            format!("{} already exists.", display_name(path)),
        )),
        Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(()),
        Err(error) => Err(error),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn preflight_checks_even_the_last_renamed_frames_sidecar() {
        let dir = tempfile::tempdir().unwrap();
        let paths = ["first.tiff", "second.tiff"].map(|name| dir.path().join(name));
        let mut dialog = Dialog::new(None, paths.to_vec(), "Roll".into());
        dialog.change_date = false;
        dialog.rename = true;
        let plan = dialog.plan().unwrap();
        assert_eq!(plan.len(), 2);
        let conflict = silvercraft::repair::sidecar_path(&plan[1].destination);
        std::fs::write(&conflict, b"saved edits").unwrap();
        assert!(
            dialog
                .plan()
                .is_err_and(|e| e.kind() == io::ErrorKind::AlreadyExists)
        );
        assert_eq!(std::fs::read(conflict).unwrap(), b"saved edits");
    }
}
