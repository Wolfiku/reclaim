//! Shared visual style for the app and installer: topographic map colors and i18n helpers.
use egui::*;
use std::path::PathBuf;
use std::sync::Arc;

pub const PAPER: Color32 = Color32::from_rgb(0xE6, 0xEC, 0xE7);
pub const SHEET: Color32 = Color32::from_rgb(0xFA, 0xFB, 0xF9);
pub const INK: Color32 = Color32::from_rgb(0x1E, 0x2B, 0x33);
pub const MUTED: Color32 = Color32::from_rgb(0x55, 0x65, 0x6B);
pub const LINE: Color32 = Color32::from_rgb(0xC9, 0xD3, 0xCD);
pub const ROUTE: Color32 = Color32::from_rgb(0x1D, 0x5C, 0x84);
pub const ROUTE_SOFT: Color32 = Color32::from_rgb(0xD5, 0xE4, 0xED);
pub const ALERT: Color32 = Color32::from_rgb(0xA9, 0x38, 0x25);

#[derive(Clone, Copy, PartialEq, Eq, Debug, Default)]
pub enum Lang {
    #[default]
    En,
    De,
}

impl Lang {
    pub fn code(self) -> &'static str {
        match self {
            Lang::En => "en",
            Lang::De => "de",
        }
    }
    pub fn label(self) -> &'static str {
        match self {
            Lang::En => "EN",
            Lang::De => "DE",
        }
    }
    pub fn other(self) -> Self {
        match self {
            Lang::En => Lang::De,
            Lang::De => Lang::En,
        }
    }
    pub fn t<'a>(self, en: &'a str, de: &'a str) -> &'a str {
        match self {
            Lang::En => en,
            Lang::De => de,
        }
    }
    pub fn load() -> Self {
        let candidates = [exe_lang_path(), Some(lang_path())];
        for path in candidates.into_iter().flatten() {
            if let Ok(content) = std::fs::read_to_string(path) {
                return match content.trim() {
                    "de" => Lang::De,
                    _ => Lang::En,
                };
            }
        }
        Lang::En
    }
    pub fn save_to(self, dir: &std::path::Path) -> std::io::Result<()> {
        std::fs::create_dir_all(dir)?;
        std::fs::write(dir.join("lang.txt"), self.code())
    }
    pub fn save(self) {
        let p = lang_path();
        if let Some(dir) = p.parent() {
            let _ = std::fs::create_dir_all(dir);
        }
        let _ = std::fs::write(p, self.code());
    }
}

fn exe_lang_path() -> Option<PathBuf> {
    Some(std::env::current_exe().ok()?.parent()?.join("lang.txt"))
}

fn lang_path() -> PathBuf {
    if let Ok(appdata) = std::env::var("APPDATA") {
        PathBuf::from(appdata).join("Reclaim").join("lang.txt")
    } else {
        PathBuf::from("reclaim-lang.txt")
    }
}

pub const CATS: [(&str, Color32); 8] = [
    ("Programs", Color32::from_rgb(0xD8, 0x93, 0x7F)),
    ("Videos", Color32::from_rgb(0x7F, 0xB2, 0xCE)),
    ("Images", Color32::from_rgb(0xB5, 0xCD, 0x85)),
    ("Music", Color32::from_rgb(0xC0, 0xA0, 0xCB)),
    ("Archives", Color32::from_rgb(0xE3, 0xC4, 0x79)),
    ("Documents", Color32::from_rgb(0x8F, 0xCB, 0xBB)),
    ("Data packs", Color32::from_rgb(0x86, 0xAF, 0x80)),
    ("Other", Color32::from_rgb(0xBC, 0xC5, 0xC4)),
];

pub fn cat_name(idx: usize, lang: Lang) -> &'static str {
    const DE: [&str; 8] = [
        "Programme",
        "Videos",
        "Bilder",
        "Musik",
        "Archive",
        "Dokumente",
        "Datenpakete",
        "Sonstiges",
    ];
    match lang {
        Lang::En => CATS.get(idx).map_or("Other", |c| c.0),
        Lang::De => DE.get(idx).copied().unwrap_or("Sonstiges"),
    }
}

pub fn display(size: f32) -> FontId {
    FontId::new(size, FontFamily::Name("display".into()))
}
pub fn strong(size: f32) -> FontId {
    FontId::new(size, FontFamily::Name("strong".into()))
}
pub fn body(size: f32) -> FontId {
    FontId::proportional(size)
}

/// Bahnschrift (DIN, the road-sign typeface) and Segoe UI are shipped with Windows.
pub fn setup_style(ctx: &Context) {
    let mut fonts = FontDefinitions::default();
    let fallback = fonts.families[&FontFamily::Proportional].clone();
    let dir = std::env::var("SystemRoot").unwrap_or_else(|_| "C:\\Windows".into()) + "\\Fonts\\";
    for (family, file) in [
        (FontFamily::Name("display".into()), "bahnschrift.ttf"),
        (FontFamily::Name("strong".into()), "seguisb.ttf"),
        (FontFamily::Proportional, "segoeui.ttf"),
    ] {
        let mut list = vec![];
        if let Ok(bytes) = std::fs::read(dir.clone() + file) {
            fonts.font_data.insert(file.into(), Arc::new(FontData::from_owned(bytes)));
            list.push(file.to_string());
        }
        list.extend(fallback.clone());
        fonts.families.insert(family, list);
    }
    ctx.set_fonts(fonts);
    ctx.set_theme(Theme::Light);
    ctx.style_mut_of(Theme::Light, |s| {
        s.text_styles.insert(TextStyle::Body, body(14.0));
        s.text_styles.insert(TextStyle::Button, body(14.0));
        s.text_styles.insert(TextStyle::Small, body(12.0));
        s.spacing.item_spacing = vec2(8.0, 6.0);
        s.spacing.button_padding = vec2(12.0, 6.0);
        s.interaction.selectable_labels = false;
        let v = &mut s.visuals;
        v.panel_fill = SHEET;
        v.window_fill = SHEET;
        v.extreme_bg_color = Color32::WHITE;
        v.override_text_color = Some(INK);
        v.selection.bg_fill = ROUTE_SOFT;
        v.selection.stroke = Stroke::new(1.5_f32, ROUTE);
        v.hyperlink_color = ROUTE;
        v.widgets.noninteractive.bg_stroke = Stroke::new(1.0_f32, LINE);
        v.widgets.inactive.weak_bg_fill = PAPER;
        v.widgets.inactive.bg_stroke = Stroke::new(1.0_f32, LINE);
        v.widgets.inactive.bg_fill = PAPER;
        v.widgets.hovered.weak_bg_fill = ROUTE_SOFT;
        v.widgets.hovered.bg_fill = ROUTE_SOFT;
        v.widgets.hovered.bg_stroke = Stroke::new(1.0_f32, ROUTE);
        v.widgets.active.weak_bg_fill = ROUTE_SOFT;
        for w in [&mut v.widgets.inactive, &mut v.widgets.hovered, &mut v.widgets.active] {
            w.corner_radius = CornerRadius::same(5);
            w.expansion = 0.0;
        }
    });
}

/// Filled button for the primary action.
pub fn solid(text: &str, color: Color32) -> Button<'static> {
    Button::new(RichText::new(text).color(Color32::WHITE).font(strong(14.0))).fill(color)
}

/// Single-line text that truncates with an ellipsis when space runs out.
pub fn elide(p: &Painter, text: &str, font: FontId, color: Color32, width: f32) -> Arc<Galley> {
    let mut job = text::LayoutJob::simple_singleline(text.to_owned(), font, color);
    job.wrap = text::TextWrapping { max_width: width.max(8.0), max_rows: 1, break_anywhere: true, overflow_character: Some('…') };
    p.layout_job(job)
}

/// Human-readable size using Explorer units (1024-based, switches at 1000).
pub fn bytes(n: u64) -> String {
    bytes_lang(n, Lang::En)
}

pub fn bytes_lang(n: u64, lang: Lang) -> String {
    const U: [&str; 5] = ["B", "KB", "MB", "GB", "TB"];
    let (mut v, mut i) = (n as f64, 0);
    while v >= 1000.0 && i < 4 {
        v /= 1024.0;
        i += 1;
    }
    let s = if i == 0 || v >= 100.0 { format!("{v:.0}") } else if v >= 10.0 { format!("{v:.1}") } else { format!("{v:.2}") };
    let s = if lang == Lang::De { s.replace('.', ",") } else { s };
    format!("{s} {}", U[i])
}

pub fn count(n: u64) -> String {
    count_lang(n, Lang::En)
}

pub fn count_lang(n: u64, lang: Lang) -> String {
    let sep = if lang == Lang::De { '.' } else { ',' };
    let s = n.to_string();
    let mut o = String::new();
    for (i, c) in s.chars().enumerate() {
        if i > 0 && (s.len() - i) % 3 == 0 {
            o.push(sep);
        }
        o.push(c);
    }
    o
}

/// Squarified treemap: distributes weights sorted descending across a rectangle.
pub fn squarify(sizes: &[f64], area: Rect) -> Vec<Rect> {
    let total: f64 = sizes.iter().sum();
    let mut out = Vec::with_capacity(sizes.len());
    if total <= 0.0 || area.width() <= 0.0 || area.height() <= 0.0 {
        return out;
    }
    let scale = area.width() as f64 * area.height() as f64 / total;
    let mut r = area;
    let mut i = 0;
    while i < sizes.len() {
        let side = r.width().min(r.height()).max(0.001) as f64;
        let worst = |sum: f64, max: f64, min: f64| {
            let s2 = sum * sum;
            (side * side * max / s2).max(s2 / (side * side * min.max(1e-9)))
        };
        let first = sizes[i] * scale;
        let (mut sum, mut end) = (first, i + 1);
        while end < sizes.len() {
            let next = sizes[end] * scale;
            if worst(sum + next, first, next) > worst(sum, first, sizes[end - 1] * scale) {
                break;
            }
            sum += next;
            end += 1;
        }
        let thick = (sum / side) as f32;
        let horizontal = r.width() >= r.height();
        let mut pos = if horizontal { r.top() } else { r.left() };
        for s in &sizes[i..end] {
            let len = (s * scale / sum * side) as f32;
            out.push(if horizontal {
                Rect::from_min_size(pos2(r.left(), pos), vec2(thick, len))
            } else {
                Rect::from_min_size(pos2(pos, r.top()), vec2(len, thick))
            });
            pos += len;
        }
        if horizontal {
            r.min.x = (r.min.x + thick).min(r.max.x);
        } else {
            r.min.y = (r.min.y + thick).min(r.max.y);
        }
        i = end;
    }
    out
}

pub fn icon() -> IconData {
    eframe::icon_data::from_png_bytes(include_bytes!("../../assets/icon.png")).unwrap_or_default()
}

/// Used during dev test runs to save a screenshot as BMP.
pub fn save_bmp(img: &ColorImage, path: &str) {
    let [w, h] = img.size;
    let mut b = Vec::with_capacity(54 + w * h * 4);
    b.extend(b"BM");
    for v in [(54 + w * h * 4) as u32, 0, 54, 40, w as u32, (-(h as i32)) as u32, 1 | 32 << 16, 0, 0, 0, 0, 0, 0] {
        b.extend(v.to_le_bytes());
    }
    for p in &img.pixels {
        b.extend([p.b(), p.g(), p.r(), 255]);
    }
    let _ = std::fs::write(path, b);
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn treemap_fills_area() {
        let r = Rect::from_min_size(pos2(5.0, 5.0), vec2(300.0, 200.0));
        let t = squarify(&[50.0, 30.0, 10.0, 5.0, 5.0], r);
        assert_eq!(t.len(), 5);
        let a: f32 = t.iter().map(|x| x.area()).sum();
        assert!((a - 60000.0).abs() < 10.0);
        assert!((t[0].area() - 30000.0).abs() < 10.0);
        assert!(t.iter().all(|x| r.expand(0.1).contains_rect(*x)));
    }
    #[test]
    fn formats() {
        assert_eq!(bytes(1536), "1.50 KB");
        assert_eq!(bytes_lang(1536, Lang::De), "1,50 KB");
        assert_eq!(count(1234567), "1,234,567");
        assert_eq!(count_lang(1234567, Lang::De), "1.234.567");
    }
}
