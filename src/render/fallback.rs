//! On-demand system font fallback. The fixed candidate lists only cover a
//! few scripts; for any other character the installed fonts are looked up
//! through fontconfig and the best covering face is loaded.

use super::*;
use std::io::{BufRead, BufReader};
use std::process::{Command, Stdio};

/// A face index and the glyphs shaped with that face.
type ShapedCluster = (usize, Arc<[ShapedGlyph]>);

/// One installed font file and the code point ranges it covers.
pub(super) struct SystemFont {
    path: PathBuf,
    ranges: Vec<(u32, u32)>,
}

impl SystemFont {
    fn covers(&self, ch: char) -> bool {
        let code = u32::from(ch);
        let after = self.ranges.partition_point(|&(start, _)| start <= code);
        after
            .checked_sub(1)
            .and_then(|index| self.ranges.get(index))
            .is_some_and(|&(_, end)| code <= end)
    }

    /// Lower sorts first: a real outline text face before Unifont, then the
    /// Noto Sans family, Regular weight, and the shortest (least specialised)
    /// file name.
    fn rank(&self) -> (bool, bool, bool, usize, &std::path::Path) {
        let name = self
            .path
            .file_name()
            .and_then(|name| name.to_str())
            .unwrap_or_default();
        (
            name.to_ascii_lowercase().contains("unifont"),
            !name.starts_with("NotoSans"),
            !(name.contains("Regular") || name.contains('[')),
            name.len(),
            &self.path,
        )
    }
}

/// Parses one `file \t index \t charset` line of `fc-list` output. Only the
/// first face of a file is usable by the rasterizer, and colour or
/// placeholder fonts are handled elsewhere or not at all.
pub(super) fn parse_font_line(line: &str) -> Option<SystemFont> {
    let mut fields = line.split('\t');
    let path = PathBuf::from(fields.next()?);
    if fields.next()? != "0" {
        return None;
    }
    let extension = path.extension()?.to_str()?.to_ascii_lowercase();
    let name = path.file_name()?.to_str()?.to_ascii_lowercase();
    if !matches!(extension.as_str(), "ttf" | "otf" | "ttc")
        || name.contains("emoji")
        || name.contains("lastresort")
    {
        return None;
    }
    let mut ranges: Vec<(u32, u32)> = fields
        .next()?
        .split_ascii_whitespace()
        .filter_map(|range| {
            let (start, end) = range.split_once('-').unwrap_or((range, range));
            Some((
                u32::from_str_radix(start, 16).ok()?,
                u32::from_str_radix(end, 16).ok()?,
            ))
        })
        .collect();
    ranges.sort_unstable();
    (!ranges.is_empty()).then_some(SystemFont { path, ranges })
}

/// Lists installed fonts, best first. Empty when fontconfig is unavailable.
fn list_system_fonts() -> Vec<SystemFont> {
    let Ok(mut child) = Command::new("fc-list")
        .arg("--format=%{file}\t%{index}\t%{charset}\n")
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()
    else {
        eprintln!("vexterm: fc-list not found; install fontconfig for fallback fonts");
        return Vec::new();
    };
    let mut fonts = Vec::new();
    if let Some(stdout) = child.stdout.take() {
        let reader = BufReader::new(stdout.take(config::MAX_FONT_LIST_BYTES));
        fonts.extend(
            reader
                .split(b'\n')
                .map_while(Result::ok)
                .filter_map(|line| parse_font_line(std::str::from_utf8(&line).ok()?)),
        );
    }
    // The pipe is closed by now, so an over-long listing cannot block `wait`.
    let _ = child.wait();
    fonts.sort_by(|a, b| a.rank().cmp(&b.rank()));
    fonts
}

/// Characters that never need a fallback face of their own.
fn needs_no_glyph(ch: char) -> bool {
    ch.is_ascii()
        || ch.is_whitespace()
        || ch.is_control()
        || is_grapheme_format_control(ch)
        || is_bidi_control(ch)
}

#[derive(Default)]
pub(super) struct Fallback {
    /// Number of faces loaded at start-up; later entries are on-demand ones.
    pub(super) base_faces: usize,
    clusters: HashMap<String, Option<ShapedCluster>>,
    system: Option<Vec<SystemFont>>,
    missing: HashSet<char>,
    loaded_faces: usize,
    loaded_bytes: u64,
}

impl Fallback {
    pub(super) fn new(base_faces: usize) -> Self {
        Self {
            base_faces,
            ..Self::default()
        }
    }

    /// Forgets the on-demand faces after the font set is rebuilt. The list
    /// of installed fonts is kept.
    pub(super) fn reset(&mut self, base_faces: usize) {
        *self = Self {
            system: self.system.take(),
            ..Self::new(base_faces)
        };
    }
}

impl Renderer {
    /// Draws a cell whose base character none of the start-up faces cover.
    /// The cluster is shaped at its natural proportions, then centred in its
    /// cells, or narrowed when it is wider than them, so text stays on the
    /// grid. Returns `false` to leave the cell to the normal path.
    pub(super) fn draw_fallback_cluster(
        &mut self,
        text: &str,
        target: ShapedRenderTarget<'_>,
    ) -> bool {
        let Some(base) = text.chars().next() else {
            return false;
        };
        let base_covers = self
            .fonts
            .iter()
            .take(self.fallback.base_faces)
            .any(|face| face.font.has_glyph(base));
        if needs_no_glyph(base) || base_covers || self.cjk_glyph(base).is_some() {
            return false;
        }
        let Some((face_index, glyphs)) = self.shape_fallback(text) else {
            return false;
        };
        let Some(face) = self.fonts.get(face_index) else {
            return false;
        };
        let scale = self.raster_size / face.font.units_per_em();
        let advance: i64 = glyphs.iter().map(|glyph| i64::from(glyph.x_advance)).sum();
        let natural = (advance as f32 * scale).abs();
        if !scale.is_finite() || scale <= 0.0 || !natural.is_finite() {
            return false;
        }
        let bounds = target.bounds;
        let span = bounds.width as f32;
        let x_scale = if natural > span {
            (span / natural).max(0.5)
        } else {
            1.0
        };
        let mut pen_x = ((span - natural * x_scale) / 2.0).max(0.0);
        let baseline = bounds.y as f32 + target.baseline_offset as f32;
        let bold_dx = bold_offset(self.cell_width);
        let draw = GlyphDrawStyle {
            color: target.color,
            italic: target.italic,
            clip_left: bounds.x,
            clip_right: bounds.x.saturating_add(bounds.width),
            clip_top: bounds.y,
            clip_bottom: bounds.y.saturating_add(bounds.height),
        };
        for shaped in glyphs.iter() {
            let glyph = self.glyph_index(face_index, shaped.glyph_id);
            let gx = bounds.x as f32
                + pen_x
                + (shaped.x_offset as f32 * scale + glyph.xmin as f32) * x_scale;
            let gy =
                baseline - shaped.y_offset as f32 * scale - glyph.ymin as f32 - glyph.height as f32;
            let (gx, gy) = (gx.round() as isize, gy.round() as isize);
            let scaled = ScaledGlyphDrawStyle { draw, x_scale };
            draw_bitmap_scaled_x(
                target.pixels,
                target.width,
                target.height,
                gx,
                gy,
                glyph,
                scaled,
            );
            if target.bold {
                draw_bitmap_scaled_x(
                    target.pixels,
                    target.width,
                    target.height,
                    gx.saturating_add(bold_dx),
                    gy,
                    glyph,
                    ScaledGlyphDrawStyle { draw, x_scale },
                );
            }
            pen_x += shaped.x_advance as f32 * scale * x_scale;
        }
        true
    }

    /// Shapes `text` with the first face covering every character in it.
    pub(super) fn shape_fallback(&mut self, text: &str) -> Option<(usize, Arc<[ShapedGlyph]>)> {
        if let Some(cached) = self.fallback.clusters.get(text) {
            return cached.clone();
        }
        for ch in text.chars() {
            self.ensure_glyph_coverage(ch);
        }
        let shaped = self
            .fonts
            .iter()
            .enumerate()
            .find_map(|(face_index, face)| {
                let face = rustybuzz::Face::from_slice(&face.data, 0)?;
                let mut buffer = rustybuzz::UnicodeBuffer::new();
                buffer.push_str(text);
                buffer.guess_segment_properties();
                let output = rustybuzz::shape(&face, &[], buffer);
                let infos = output.glyph_infos();
                if infos.is_empty()
                    || infos.len() > MAX_SHAPED_GLYPHS_PER_CLUSTER
                    || infos.iter().any(|info| info.glyph_id == 0)
                {
                    return None;
                }
                let glyphs = infos
                    .iter()
                    .zip(output.glyph_positions())
                    .map(|(info, position)| {
                        Some(ShapedGlyph {
                            glyph_id: u16::try_from(info.glyph_id).ok()?,
                            x_advance: position.x_advance,
                            x_offset: position.x_offset,
                            y_offset: position.y_offset,
                        })
                    })
                    .collect::<Option<Vec<_>>>()?;
                Some((face_index, Arc::from(glyphs.into_boxed_slice())))
            });
        if self.fallback.clusters.len() >= config::MAX_FALLBACK_MISSES {
            self.fallback.clusters.clear();
        }
        self.fallback
            .clusters
            .insert(text.to_owned(), shaped.clone());
        shaped
    }

    /// Makes sure some face in `self.fonts` covers `ch` when an installed
    /// font does. Faces are only ever appended, so face indices stay valid.
    pub(super) fn ensure_glyph_coverage(&mut self, ch: char) {
        if needs_no_glyph(ch)
            || self.fallback.missing.contains(&ch)
            || self.fonts.iter().any(|face| face.font.has_glyph(ch))
        {
            return;
        }
        let system = self.fallback.system.get_or_insert_with(list_system_fonts);
        let candidates = system
            .iter()
            .filter(|font| font.covers(ch))
            .take(config::MAX_FALLBACK_ATTEMPTS);
        for candidate in candidates {
            if self.fallback.loaded_faces >= config::MAX_FALLBACK_FACES {
                break;
            }
            let remaining =
                config::MAX_FALLBACK_FONT_BYTES.saturating_sub(self.fallback.loaded_bytes);
            let Some(face) = load_fallback_face(&candidate.path, remaining) else {
                continue;
            };
            if !face.font.has_glyph(ch) {
                continue;
            }
            eprintln!("vexterm: fallback font: {}", face.path.display());
            self.fallback.loaded_faces += 1;
            self.fallback.loaded_bytes = self
                .fallback
                .loaded_bytes
                .saturating_add(face.data.len() as u64);
            self.fonts.push(face);
            return;
        }
        if self.fallback.missing.len() >= config::MAX_FALLBACK_MISSES {
            self.fallback.missing.clear();
        }
        self.fallback.missing.insert(ch);
    }
}

fn load_fallback_face(path: &std::path::Path, budget: u64) -> Option<FontFace> {
    let limit = budget.min(config::MAX_FONT_BYTES);
    let metadata = fs::metadata(path).ok()?;
    if !metadata.is_file() || metadata.len() == 0 || metadata.len() > limit {
        return None;
    }
    let mut bytes = Vec::with_capacity(metadata.len() as usize);
    open_font_file(path)?
        .take(metadata.len())
        .read_to_end(&mut bytes)
        .ok()?;
    let data: Arc<[u8]> = Arc::from(bytes.into_boxed_slice());
    let font = Font::from_bytes(Arc::clone(&data), FontSettings::default()).ok()?;
    Some(FontFace {
        path: path.to_path_buf(),
        font,
        data,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn font(line: &str) -> SystemFont {
        parse_font_line(line).expect("usable font line")
    }

    #[test]
    fn font_list_lines_give_coverage_ranges() {
        let font = font("/f/NotoSansThai-Regular.ttf\t0\t20 e01-e3a e3f-e5b");
        assert!(font.covers(' '));
        assert!(font.covers('\u{0e01}'));
        assert!(font.covers('\u{0e3a}'));
        assert!(!font.covers('\u{0e3b}'));
        assert!(!font.covers('A'));
    }

    #[test]
    fn unusable_font_list_lines_are_skipped() {
        for line in [
            "",
            "/f/a.ttf",
            "/f/a.ttf\t0\t",
            "/f/a.ttc\t1\t20-7e",
            "/f/a.pcf.gz\t0\t20-7e",
            "/f/NotoColorEmoji.ttf\t0\t20-7e",
            "/f/a.ttf\t0\tzz",
        ] {
            assert!(parse_font_line(line).is_none(), "{line:?}");
        }
    }

    #[test]
    fn noto_sans_regular_ranks_before_variants_and_unifont() {
        let mut fonts = [
            "/f/unifont.otf",
            "/f/Other-Regular.ttf",
            "/f/NotoSansThai-Bold.ttf",
            "/f/NotoSansThaiLooped-Regular.ttf",
            "/f/NotoSansThai-Regular.ttf",
        ]
        .map(|path| font(&format!("{path}\t0\t20")));
        fonts.sort_by(|a, b| a.rank().cmp(&b.rank()));
        assert_eq!(fonts[0].path, PathBuf::from("/f/NotoSansThai-Regular.ttf"));
        assert_eq!(fonts[4].path, PathBuf::from("/f/unifont.otf"));
    }

    /// Skips quietly on machines without a font for the script.
    #[test]
    fn installed_fonts_cover_scripts_outside_the_built_in_list() {
        let Ok(mut renderer) = Renderer::new(None) else {
            return;
        };
        let installed = list_system_fonts();
        let base_faces = renderer.fonts.len();
        for text in ["\u{0939}\u{093f}", "\u{0e17}", "\u{09ac}", "\u{1200}"] {
            let Some(ch) = text.chars().next() else {
                continue;
            };
            if !installed.iter().any(|font| font.covers(ch)) {
                continue;
            }
            assert!(renderer.shape_fallback(text).is_some(), "{text}");
            assert!(renderer.fonts.iter().any(|face| face.font.has_glyph(ch)));
        }
        // On-demand faces never take over stretched text runs.
        let added = renderer.fonts.len() - base_faces;
        assert_eq!(renderer.fallback.base_faces, base_faces, "added {added}");
    }

    #[test]
    fn zoom_drops_on_demand_faces_and_loads_them_again() {
        let Ok(mut renderer) = Renderer::new(None) else {
            return;
        };
        let base_faces = renderer.fonts.len();
        if renderer.shape_fallback("\u{0e17}").is_none() {
            return;
        }
        assert!(renderer.set_scale(2.0).is_ok());
        assert_eq!(renderer.fonts.len(), base_faces);
        assert!(renderer.shape_fallback("\u{0e17}").is_some());
    }

    #[test]
    fn ascii_and_uncovered_characters_load_nothing() {
        let Ok(mut renderer) = Renderer::new(None) else {
            return;
        };
        let faces = renderer.fonts.len();
        renderer.ensure_glyph_coverage('a');
        renderer.ensure_glyph_coverage('\u{200d}');
        renderer.ensure_glyph_coverage('\u{10fffd}');
        renderer.ensure_glyph_coverage('\u{10fffd}');
        assert_eq!(renderer.fonts.len(), faces);
    }
}
