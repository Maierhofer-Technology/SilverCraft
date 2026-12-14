//! Dust and scratch edits live in source-pixel coordinates. Rendering always
//! starts from the original transmission samples, independent of the proof.
use scanner_interface::RawFrame;
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::{
    fs::File,
    io::{self, Read, Write},
    path::{Path, PathBuf},
    sync::Mutex,
};

const MAX_RADIUS: u32 = 64;
const MAX_SIDECAR_BYTES: u64 = 8 * 1024 * 1024;
// Archive renames and sidecar saves share this critical section.
pub(crate) static SIDECAR_WRITE: Mutex<()> = Mutex::new(());

#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Brush {
    Heal,
    Erase,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(rename_all = "snake_case", deny_unknown_fields)]
enum Edit {
    Stroke {
        brush: Brush,
        radius: u32,
        points: Vec<[u32; 2]>,
    },
    Infrared(Option<u8>),
    Clear,
}

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Sidecar {
    silvercraft_repair_version: u32,
    source_sha256: String,
    edits: Vec<Edit>,
}

/// Keep a recipe with its original frame. Load a new recipe on frame change.
#[derive(Clone, Debug)]
pub struct Recipe {
    edits: Vec<Edit>,
    redo: Vec<Edit>,
    saved_depth: Option<usize>,
    saved_revision: Option<[u8; 32]>,
    source_sha256: Option<String>,
}

impl Default for Recipe {
    fn default() -> Self {
        Self {
            edits: Vec::new(),
            redo: Vec::new(),
            saved_depth: Some(0),
            saved_revision: None,
            source_sha256: None,
        }
    }
}

pub struct Rendered {
    /// A derived RGB16 image. The source retains its original RGB and IR.
    pub frame: RawFrame,
    /// One byte per source pixel, 1 for repair and 0 for original.
    pub mask: Vec<u8>,
    pub count: usize,
}

fn invalid(message: &str) -> io::Error {
    io::Error::new(io::ErrorKind::InvalidData, message)
}

impl Recipe {
    fn push(&mut self, edit: Edit) {
        // A new edit after undo may discard the path back to the saved state.
        if self
            .saved_depth
            .is_some_and(|depth| depth > self.edits.len())
        {
            self.saved_depth = None;
        }
        self.edits.push(edit);
        self.redo.clear();
    }

    /// Record one click or drag as a single undo step. Coordinates use the
    /// top-left origin of the full resolution frame, even when zoomed out.
    pub fn stroke(
        &mut self,
        brush: Brush,
        radius: u32,
        mut points: Vec<[u32; 2]>,
    ) -> io::Result<()> {
        points.dedup();
        validate_brush(radius, &points)?;
        self.push(Edit::Stroke {
            brush,
            radius,
            points,
        });
        Ok(())
    }

    /// Set sensitivity from 1 to 100. None disables the automatic layer.
    /// All manual strokes, including exclusions, remain above this layer.
    pub fn set_infrared(&mut self, sensitivity: Option<u8>) -> io::Result<()> {
        validate_sensitivity(sensitivity)?;
        if self.infrared() != sensitivity {
            self.push(Edit::Infrared(sensitivity));
        }
        Ok(())
    }

    fn active(&self) -> &[Edit] {
        let start = self
            .edits
            .iter()
            .rposition(|edit| matches!(edit, Edit::Clear));
        &self.edits[start.map_or(0, |i| i + 1)..]
    }

    pub fn infrared(&self) -> Option<u8> {
        self.active()
            .iter()
            .rev()
            .find_map(|edit| match edit {
                Edit::Infrared(sensitivity) => Some(*sensitivity),
                _ => None,
            })
            .flatten()
    }

    pub fn is_empty(&self) -> bool {
        self.infrared().is_none()
            && !self
                .active()
                .iter()
                .any(|edit| matches!(edit, Edit::Stroke { .. }))
    }

    pub fn can_undo(&self) -> bool {
        !self.edits.is_empty()
    }

    pub fn is_dirty(&self) -> bool {
        self.saved_depth != Some(self.edits.len())
    }

    pub fn can_redo(&self) -> bool {
        !self.redo.is_empty()
    }

    pub fn undo(&mut self) -> bool {
        if let Some(edit) = self.edits.pop() {
            self.redo.push(edit);
            return true;
        }
        false
    }

    pub fn redo(&mut self) -> bool {
        if let Some(edit) = self.redo.pop() {
            self.edits.push(edit);
            return true;
        }
        false
    }

    pub fn clear(&mut self) {
        if !self.is_empty() {
            self.push(Edit::Clear);
        }
    }

    fn validate(&self, source: &RawFrame) -> io::Result<()> {
        if self.infrared().is_some() && source.infrared_samples().is_none() {
            return Err(io::Error::new(
                io::ErrorKind::Unsupported,
                "Automatic repair requires a registered infrared plane.",
            ));
        }
        // Bound rasterization work independently of the size of the JSON.
        // Two points can describe a stroke across the entire frame.
        let mut budget = 512_000_000_u64;
        for edit in &self.edits {
            match edit {
                Edit::Stroke { radius, points, .. } => {
                    validate_brush(*radius, points)?;
                    if points
                        .iter()
                        .any(|&[x, y]| x >= source.width() || y >= source.height())
                    {
                        return Err(invalid("A repair stroke lies outside this frame."));
                    }
                    let area = u64::from((2 * radius + 1).pow(2));
                    for steps in std::iter::once(1).chain(
                        points
                            .windows(2)
                            .map(|p| segment_steps(p[0], p[1], *radius)),
                    ) {
                        budget = budget
                            .checked_sub(area * u64::from(steps))
                            .ok_or_else(|| invalid("The brush path is too complex to render."))?;
                    }
                }
                Edit::Infrared(sensitivity) => validate_sensitivity(*sensitivity)?,
                Edit::Clear => {}
            }
        }
        Ok(())
    }

    /// Registration follows the frame itself, including when a caller opens a
    /// native archive without reading the separate acquisition recipe.
    pub fn render(&self, source: &RawFrame) -> io::Result<Rendered> {
        self.validate(source)?;
        let width = source.width() as usize;
        let mut mask = vec![0; source.samples().len() / 3];
        if let (Some(sensitivity), Some(ir)) = (self.infrared(), source.infrared_samples()) {
            let aligned;
            let working_ir = if source.infrared_requires_alignment() {
                aligned = crate::ir_alignment::for_mask(
                    source.width(),
                    source.height(),
                    source.samples(),
                    ir,
                )?;
                &aligned[..]
            } else {
                ir
            };
            detect(&mut mask, width, working_ir, sensitivity);
        }
        for edit in self.active() {
            if let Edit::Stroke {
                brush,
                radius,
                points,
            } = edit
            {
                paint(&mut mask, width, *brush, *radius, points);
            }
        }

        let mut rgb = source.samples().to_vec();
        let original = source.samples().as_chunks::<3>().0;
        let mut count = 0;
        for (index, &selected) in mask.iter().enumerate() {
            if selected != 0 {
                let color = heal(original, &mask, width, index)
                    .ok_or_else(|| invalid("Leave some nearby pixels outside the repair mask."))?;
                rgb[index * 3..index * 3 + 3].copy_from_slice(&color);
                count += 1;
            }
        }
        Ok(Rendered {
            frame: RawFrame::new(source.width(), source.height(), rgb)?,
            mask,
            count,
        })
    }

    /// Missing sidecars start a new recipe. Never silently replace malformed
    /// edits or apply a recipe to a different scan with the same dimensions.
    pub fn load(source_path: &Path, source: &RawFrame) -> io::Result<Self> {
        let Some(bytes) = read_sidecar(&sidecar_path(source_path))? else {
            return Ok(Self::default());
        };
        Self::decode(&bytes, source)
    }

    /// Validate one on-disk snapshot and return that same snapshot to render.
    pub(crate) fn load_displayed(&self, source_path: &Path, source: &RawFrame) -> io::Result<Self> {
        if self.is_dirty() {
            return Err(invalid("Save the displayed repairs before exporting."));
        }
        let saved = Self::load(source_path, source)?;
        if saved.saved_revision.is_none() || saved.saved_revision != self.saved_revision {
            return Err(invalid(
                "The repair file changed. Reopen this frame before exporting.",
            ));
        }
        Ok(saved)
    }

    pub(crate) fn decode(bytes: &[u8], source: &RawFrame) -> io::Result<Self> {
        let stored: Sidecar = serde_json::from_slice(bytes)?;
        if stored.silvercraft_repair_version != 1 {
            return Err(invalid("Unsupported SilverCraft repair file version."));
        }
        if stored.source_sha256 != fingerprint(source) {
            return Err(invalid(
                "The repair file belongs to different scan samples.",
            ));
        }
        let recipe = Self {
            saved_depth: Some(stored.edits.len()),
            edits: stored.edits,
            redo: Vec::new(),
            saved_revision: Some(Sha256::digest(bytes).into()),
            source_sha256: Some(stored.source_sha256),
        };
        recipe.validate(source)?;
        Ok(recipe)
    }

    /// Save only commands and a fingerprint. Reject stale saves from another
    /// tab and publish the complete sidecar in one rename.
    pub fn save(&mut self, source_path: &Path, source: &RawFrame) -> io::Result<()> {
        self.validate(source)?;
        let path = sidecar_path(source_path);
        // The source is immutable. Keep its original binding through later
        // brush edits without rehashing a potentially gigabyte-sized scan.
        let stored = Sidecar {
            silvercraft_repair_version: 1,
            source_sha256: self
                .source_sha256
                .clone()
                .unwrap_or_else(|| fingerprint(source)),
            edits: self.edits.clone(),
        };
        let bytes = serde_json::to_vec(&stored)?;
        if bytes.len() as u64 > MAX_SIDECAR_BYTES {
            return Err(invalid("The repair file exceeds 8 MiB."));
        }
        let parent = path
            .parent()
            .filter(|p| !p.as_os_str().is_empty())
            .unwrap_or(Path::new("."));
        let mut temp = tempfile::NamedTempFile::new_in(parent)?;
        temp.write_all(&bytes)?;
        temp.as_file().sync_all()?;
        let _lock = SIDECAR_WRITE.lock().unwrap_or_else(|e| e.into_inner());
        if !source_path.is_file() {
            return Err(invalid(
                "The source TIFF moved. Reopen it before saving repairs.",
            ));
        }
        let current: Option<[u8; 32]> =
            read_sidecar(&path)?.map(|data| Sha256::digest(data).into());
        if current != self.saved_revision {
            return Err(invalid(
                "The repair file changed. Reopen this frame before saving.",
            ));
        }
        if current.is_some() {
            temp.persist(path).map_err(|error| error.error)?;
        } else {
            temp.persist_noclobber(path).map_err(|error| error.error)?;
        }
        self.saved_revision = Some(Sha256::digest(bytes).into());
        self.saved_depth = Some(self.edits.len());
        self.source_sha256 = Some(stored.source_sha256);
        Ok(())
    }
}

fn validate_sensitivity(sensitivity: Option<u8>) -> io::Result<()> {
    if sensitivity.is_some_and(|s| !(1..=100).contains(&s)) {
        return Err(invalid("Use an infrared sensitivity from 1 to 100."));
    }
    Ok(())
}

fn validate_brush(radius: u32, points: &[[u32; 2]]) -> io::Result<()> {
    if !(1..=MAX_RADIUS).contains(&radius) || points.is_empty() {
        return Err(invalid(
            "Choose a brush radius of 1–64 pixels and mark at least one point.",
        ));
    }
    Ok(())
}

pub fn sidecar_path(source_path: &Path) -> PathBuf {
    let mut name = source_path.as_os_str().to_owned();
    name.push(".repair.json");
    PathBuf::from(name)
}

pub(crate) fn read_sidecar(path: &Path) -> io::Result<Option<Vec<u8>>> {
    match path.symlink_metadata() {
        Ok(meta) if meta.is_file() => {}
        Ok(_) => return Err(invalid("Choose a regular repair file.")),
        Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(None),
        Err(e) => return Err(e),
    }
    let mut bytes = Vec::new();
    File::open(path)?
        .take(MAX_SIDECAR_BYTES + 1)
        .read_to_end(&mut bytes)?;
    if bytes.len() as u64 > MAX_SIDECAR_BYTES {
        return Err(invalid("The repair file exceeds 8 MiB."));
    }
    Ok(Some(bytes))
}

// Hash sample values in canonical byte order so a change to the TIFF's date
// or other metadata does not detach the edits from their original image.
fn fingerprint(source: &RawFrame) -> String {
    let mut hash = Sha256::new();
    hash.update(source.width().to_le_bytes());
    hash.update(source.height().to_le_bytes());
    // Keep preexisting hand-registered archive fingerprints compatible.
    if source.infrared_requires_alignment() {
        hash.update(b"SilverCraft native IR v1");
    }
    let mut bytes = [0; 8192];
    for plane in [Some(source.samples()), source.infrared_samples()]
        .into_iter()
        .flatten()
    {
        for chunk in plane.chunks(bytes.len() / 2) {
            for (dst, sample) in bytes.as_chunks_mut::<2>().0.iter_mut().zip(chunk) {
                *dst = sample.to_le_bytes();
            }
            hash.update(&bytes[..2 * chunk.len()]);
        }
    }
    crate::sha256_hex(hash)
}

// Look for a local drop in IR transmission bracketed by brighter samples.
// Requiring both sides suppresses steps and smooth film-base gradients.
fn detect(mask: &mut [u8], width: usize, ir: &[u16], sensitivity: u8) {
    let height = mask.len() / width;
    let threshold_per_thousand = 450 - 4 * u32::from(sensitivity);
    for (y, row) in mask.chunks_exact_mut(width).enumerate() {
        for (x, selected) in row.iter_mut().enumerate() {
            let index = y * width + x;
            let mut reference = 0;
            for d in [1, 3, 6] {
                if x >= d && x + d < width {
                    reference = reference.max(ir[index - d].min(ir[index + d]));
                }
                if y >= d && y + d < height {
                    reference = reference.max(ir[index - d * width].min(ir[index + d * width]));
                }
            }
            let drop = u32::from(reference.saturating_sub(ir[index]));
            *selected = u8::from(
                drop >= 32 && drop * 1000 >= u32::from(reference) * threshold_per_thousand,
            );
        }
    }
}

fn segment_steps(a: [u32; 2], b: [u32; 2], radius: u32) -> u32 {
    a[0].abs_diff(b[0])
        .max(a[1].abs_diff(b[1]))
        .div_ceil((radius / 4).max(1))
}

fn paint(mask: &mut [u8], width: usize, brush: Brush, radius: u32, points: &[[u32; 2]]) {
    let height = mask.len() / width;
    let value = u8::from(brush == Brush::Heal);
    let mut dab = |[x, y]: [u32; 2]| {
        let (x, y, r) = (x as usize, y as usize, radius as usize);
        for row in y.saturating_sub(r)..=(y + r).min(height - 1) {
            let dx = (r * r - row.abs_diff(y).pow(2)).isqrt();
            let start = row * width + x.saturating_sub(dx);
            let end = row * width + (x + dx).min(width - 1);
            mask[start..=end].fill(value);
        }
    };
    dab(points[0]);
    for pair in points.windows(2) {
        let (a, b) = (pair[0], pair[1]);
        let steps = u64::from(segment_steps(a, b, radius));
        for i in 1..=steps {
            dab(std::array::from_fn(|axis| {
                let total = u64::from(a[axis]) * (steps - i) + u64::from(b[axis]) * i;
                ((total + steps / 2) / steps) as u32
            }));
        }
    }
}

// Interpolate across a defect along the axis with the most similar nearby
// endpoints. Donors always come from unmarked original pixels. This also
// prevents a repair from bleeding into the next one in raster order.
fn heal(rgb: &[[u16; 3]], mask: &[u8], width: usize, index: usize) -> Option<[u16; 3]> {
    let height = mask.len() / width;
    let search = |dx, dy| {
        let (mut x, mut y) = (index % width, index / width);
        for distance in 1..=2 * MAX_RADIUS + 2 {
            x = x.checked_add_signed(dx)?;
            y = y.checked_add_signed(dy)?;
            if x >= width || y >= height {
                break;
            }
            let neighbor = y * width + x;
            if mask[neighbor] == 0 {
                return Some((distance, rgb[neighbor]));
            }
        }
        None
    };
    let mut best = None;
    let mut nearest = None;
    for (dx, dy) in [(1, 0), (0, 1), (1, 1), (1, -1)] {
        let a = search(dx, dy);
        let b = search(-dx, -dy);
        if let (Some((da, ca)), Some((db, cb))) = (a, b) {
            let span = da + db;
            let difference: u32 = ca
                .iter()
                .zip(cb)
                .map(|(&l, r)| u32::from(l.abs_diff(r)))
                .sum();
            let score = difference + span * if dx != 0 && dy != 0 { 180 } else { 128 };
            if best.is_none_or(|(previous, _)| score < previous) {
                let color = std::array::from_fn(|i| {
                    let sum = u32::from(ca[i]) * db + u32::from(cb[i]) * da;
                    ((sum + span / 2) / span) as u16
                });
                best = Some((score, color));
            }
        } else if let Some(neighbor) = a.or(b)
            && nearest.is_none_or(|(distance, _)| neighbor.0 < distance)
        {
            nearest = Some(neighbor);
        }
    }
    best.or(nearest).map(|(_, color)| color)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;

    fn synthetic() -> RawFrame {
        // A vertical scratch through a linear RGB gradient, a small speck,
        // and a lower-contrast IR feature in otherwise clear film.
        let mut rgb = Vec::new();
        let mut ir = Vec::new();
        for y in 0..15 {
            for x in 0..15 {
                let defect = x == 7 || (x, y) == (3, 5);
                rgb.extend(if defect {
                    [0; 3]
                } else {
                    [1000 + x * 257, 5000 + y * 31, 65535]
                });
                ir.push(match (defect, x, y) {
                    (true, ..) => 500,
                    (false, 11, 12) => 32_000,
                    _ => 40_000,
                });
            }
        }
        RawFrame::new(15, 15, rgb)
            .unwrap()
            .with_registered_infrared(ir)
            .unwrap()
    }

    #[test]
    fn native_infrared_cannot_bypass_registration_in_direct_renders() {
        let registered = synthetic();
        let ir = registered.infrared_samples().unwrap().to_vec();
        let native = registered.clone().with_infrared(ir).unwrap();
        assert_ne!(fingerprint(&native), fingerprint(&registered));
        let mut recipe = Recipe::default();
        recipe.set_infrared(Some(50)).unwrap();
        assert!(recipe.render(&native).is_err());
        assert!(recipe.render(&registered).is_ok());
        recipe.set_infrared(None).unwrap();
        assert!(recipe.render(&native).is_ok());
    }

    #[test]
    fn infrared_detects_local_dips_and_interpolates_in_original_precision() {
        let source = synthetic();
        let original = source.clone();
        let mut recipe = Recipe::default();
        recipe.set_infrared(Some(50)).unwrap();
        let repaired = recipe.render(&source).unwrap();
        assert_eq!(repaired.count, 16);
        assert_eq!(repaired.frame.infrared_samples(), None);
        for (i, &color) in repaired
            .frame
            .samples()
            .as_chunks::<3>()
            .0
            .iter()
            .enumerate()
        {
            let (x, y) = ((i % 15) as u16, (i / 15) as u16);
            assert_eq!(color, [1000 + x * 257, 5000 + y * 31, 65535]);
            assert_eq!(repaired.mask[i] == 1, x == 7 || (x, y) == (3, 5));
        }
        recipe.set_infrared(Some(95)).unwrap();
        assert_eq!(recipe.render(&source).unwrap().count, 17);
        assert_eq!(source, original);
    }

    #[test]
    fn monotone_steps_and_gradients_are_preserved() {
        let ir = (0..15)
            .flat_map(|y| {
                (0..15).map(move |x| 300 + 50 * y + x * 10 + if x >= 7 { 40_000 } else { 0 })
            })
            .collect();
        let source = synthetic().with_registered_infrared(ir).unwrap();
        let mut recipe = Recipe::default();
        recipe.set_infrared(Some(100)).unwrap();
        assert_eq!(recipe.render(&source).unwrap().count, 0);
    }

    #[test]
    fn repair_on_rgb_only_joins_sparse_pointer_samples_and_clips_at_edges() {
        let source = RawFrame::new(15, 15, synthetic().samples().to_vec()).unwrap();
        let mut recipe = Recipe::default();
        recipe
            .stroke(Brush::Heal, 1, vec![[7, 14], [7, 0]])
            .unwrap();
        let repaired = recipe.render(&source).unwrap();
        assert_eq!(repaired.count, 45);
        for y in 0..15 {
            assert_eq!(repaired.frame.samples()[3 * (y * 15 + 7)], 1000 + 7 * 257);
        }
        recipe.stroke(Brush::Heal, 1, vec![[0, 0]]).unwrap();
        let clipped = recipe.render(&source).unwrap();
        assert_eq!(clipped.count, 48);
        assert_eq!(clipped.mask[14], 0);
        recipe.set_infrared(Some(20)).unwrap();
        assert_eq!(
            recipe.render(&source).err().unwrap().kind(),
            io::ErrorKind::Unsupported
        );
        recipe.set_infrared(None).unwrap();
        assert_eq!(recipe.render(&source).unwrap().count, 48);
    }

    #[test]
    fn manual_exclusions_survive_sensitivity_changes_and_clear_is_undoable() {
        let source = synthetic();
        let mut recipe = Recipe::default();
        recipe.set_infrared(Some(50)).unwrap();
        recipe.stroke(Brush::Erase, 1, vec![[3, 5]]).unwrap();
        recipe.set_infrared(Some(80)).unwrap();
        assert_eq!(recipe.render(&source).unwrap().mask[5 * 15 + 3], 0);
        recipe.clear();
        assert!(recipe.is_empty());
        assert_eq!(
            recipe.render(&source).unwrap().frame.samples(),
            source.samples()
        );
        assert!(recipe.undo());
        assert_eq!(recipe.infrared(), Some(80));
        assert!(recipe.redo());
        assert!(recipe.undo());
        recipe.stroke(Brush::Heal, 1, vec![[3, 5]]).unwrap();
        assert!(!recipe.can_redo());
        assert_eq!(recipe.render(&source).unwrap().mask[5 * 15 + 3], 1);
    }

    #[test]
    fn sidecar_follows_rgb_and_ir_samples_and_rejects_stale_saves() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("synthetic.tiff");
        fs::write(&path, b"source placeholder").unwrap();
        let frame = synthetic();
        let mut recipe = Recipe::load(&path, &frame).unwrap();
        assert!(!recipe.is_dirty());
        recipe.set_infrared(Some(40)).unwrap();
        assert!(recipe.is_dirty());
        recipe.save(&path, &frame).unwrap();
        assert!(!recipe.is_dirty());
        let mut second = Recipe::load(&path, &frame).unwrap();
        assert_eq!(
            second.render(&frame).unwrap().mask,
            recipe.render(&frame).unwrap().mask
        );
        assert!(second.undo());
        assert!(second.is_dirty());
        assert!(second.redo());
        assert!(!second.is_dirty());
        assert!(second.undo());
        second.set_infrared(Some(90)).unwrap();
        assert!(second.is_dirty());
        second.save(&path, &frame).unwrap();
        recipe.clear();
        assert!(recipe.save(&path, &frame).is_err());
        assert_eq!(Recipe::load(&path, &frame).unwrap().infrared(), Some(90));
        let different_ir = frame
            .clone()
            .with_registered_infrared(vec![123; 225])
            .unwrap();
        assert!(Recipe::load(&path, &different_ir).is_err());
        let different_rgb = RawFrame::new(15, 15, vec![1; 675])
            .unwrap()
            .with_registered_infrared(frame.infrared_samples().unwrap().to_vec())
            .unwrap();
        assert!(Recipe::load(&path, &different_rgb).is_err());
        assert_eq!(fs::read(path).unwrap(), b"source placeholder");
    }

    #[test]
    fn bad_brush_inputs_and_unusable_sidecars_do_not_damage_other_files() {
        let mut recipe = Recipe::default();
        let frame = synthetic();
        assert!(recipe.stroke(Brush::Heal, 0, vec![[0, 0]]).is_err());
        assert!(recipe.stroke(Brush::Heal, 1, vec![]).is_err());
        assert!(recipe.set_infrared(Some(101)).is_err());
        recipe.stroke(Brush::Heal, 1, vec![[15, 15]]).unwrap();
        assert!(recipe.render(&frame).is_err());
        recipe.undo();
        recipe.stroke(Brush::Heal, 64, vec![[5, 5]]).unwrap();
        assert!(recipe.render(&frame).is_err());
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("synthetic.tif");
        fs::write(&path, b"source placeholder").unwrap();
        let sidecar = sidecar_path(&path);
        fs::write(&sidecar, b"unrelated data").unwrap();
        assert!(Recipe::load(&path, &frame).is_err());
        assert!(recipe.save(&path, &frame).is_err());
        assert_eq!(fs::read(&sidecar).unwrap(), b"unrelated data");
    }
}
