#![windows_subsystem = "windows"]
mod work;

use egui::*;
use kit::*;
use raw_window_handle::{HasWindowHandle, RawWindowHandle};
use std::path::PathBuf;
use std::sync::mpsc::{channel, Receiver};
use std::time::Instant;

const SIZE: Vec2 = vec2(800.0, 480.0);
const MAP_W: f32 = 350.0;
const FILL_SECS: f32 = 2.2;

enum Stage {
    Ready,
    Working(Instant, Receiver<Result<(), String>>, Option<Result<(), String>>),
    Done,
    Failed(String),
}

struct Land {
    rect: Rect,
    color: Color32,
    /// Normalized time (0..1) when this tile fills in.
    at: f32,
}

struct Setup {
    stage: Stage,
    removing: bool,
    update: bool,
    lang: Lang,
    dir: String,
    desktop: bool,
    land: Vec<Land>,
    #[cfg(feature = "dev")]
    shot: (u32, u32),
}

/// Generates a decorative sample drive as a map.
fn build_land() -> Vec<Land> {
    let area = Rect::from_min_size(Pos2::ZERO, vec2(MAP_W, SIZE.y));
    let outer = [30.0, 21.0, 15.0, 11.0, 8.0, 6.0, 5.0, 4.0];
    let color = [1, 6, 4, 0, 2, 5, 3, 7];
    let mut out = vec![];
    for (i, r) in squarify(&outer, area).into_iter().enumerate() {
        let n = 5 + (i * 7) % 6;
        let inner: Vec<f64> = (0..n).map(|j| 0.68f64.powi(j as i32)).collect();
        for (j, t) in squarify(&inner, r.shrink(1.5)).into_iter().enumerate() {
            let c = CATS[color[i]].1.lerp_to_gamma(Color32::WHITE, (j % 4) as f32 * 0.09);
            let d = (t.center() - pos2(0.0, SIZE.y)).length() / vec2(MAP_W, SIZE.y).length();
            out.push(Land { rect: t.shrink(1.0), color: c, at: d.min(1.0) });
        }
    }
    out
}

impl Setup {
    fn start(&mut self, ctx: &Context) {
        let (tx, rx) = channel();
        let (dir, desktop, removing, lang, ctx) = (PathBuf::from(self.dir.trim()), self.desktop, self.removing, self.lang, ctx.clone());
        std::thread::spawn(move || {
            let _ = tx.send(if removing { work::remove(&dir, lang) } else { work::install(&dir, desktop, lang) });
            ctx.request_repaint();
        });
        self.stage = Stage::Working(Instant::now(), rx, None);
    }

    /// Fraction of the map filled so far.
    fn progress(&mut self, ctx: &Context) -> f32 {
        let mut next = None;
        let p = match &mut self.stage {
            Stage::Working(t, rx, res) => {
                if res.is_none() {
                    *res = rx.try_recv().ok();
                }
                let p = (t.elapsed().as_secs_f32() / FILL_SECS).min(if res.is_some() { 1.0 } else { 0.9 });
                if let Some(Err(e)) = res {
                    next = Some(Stage::Failed(e.clone()));
                } else if p >= 1.0 {
                    next = Some(Stage::Done);
                }
                ctx.request_repaint();
                p
            }
            Stage::Done => 1.0,
            _ => 0.0,
        };
        if let Some(n) = next {
            self.stage = n;
        }
        if self.removing { 1.0 - p } else { p }
    }

    fn paint_map(&self, p: &Painter, filled: f32) {
        p.rect_filled(Rect::from_min_size(Pos2::ZERO, vec2(MAP_W, SIZE.y)), 0.0, PAPER);
        for l in &self.land {
            let k = ((filled * 1.25 - l.at) / 0.25).clamp(0.0, 1.0);
            let pale = l.color.lerp_to_gamma(PAPER, 0.72);
            p.rect_filled(l.rect, 0.0, pale);
            if k > 0.0 {
                let r = Rect::from_center_size(l.rect.center(), l.rect.size() * k);
                p.rect_filled(r, 0.0, l.color);
            }
        }
        if matches!(self.stage, Stage::Done) && !self.removing {
            // Map pin marking the completed installation.
            let tip = self.land[0].rect.center() + vec2(0.0, 26.0);
            let c = tip - vec2(0.0, 40.0);
            p.add(Shape::convex_polygon(vec![c + vec2(-17.5, 9.0), c + vec2(17.5, 9.0), tip], INK, Stroke::NONE));
            p.circle_filled(c, 20.0, INK);
            p.circle_filled(c, 7.5, SHEET);
        }
    }

    fn close_button(&self, ui: &mut Ui) {
        let r = Rect::from_min_size(pos2(SIZE.x - 44.0, 8.0), vec2(36.0, 30.0));
        let resp = ui.interact(r, Id::new("close"), Sense::click()).on_hover_text(self.lang.t("Close", "Schließen"));
        if resp.hovered() {
            ui.painter().rect_filled(r, 5.0, PAPER);
        }
        let c = r.center();
        for s in [1.0f32, -1.0] {
            ui.painter().line_segment([c + vec2(-5.0, -5.0 * s), c + vec2(5.0, 5.0 * s)], Stroke::new(1.6_f32, INK));
        }
        if resp.clicked() && !matches!(self.stage, Stage::Working(..)) {
            ui.ctx().send_viewport_cmd(ViewportCommand::Close);
        }
    }

    fn content(&mut self, ui: &mut Ui) {
        let ctx = ui.ctx().clone();
        let l = self.lang;
        let text = |ui: &mut Ui, s: &str| {
            ui.add(Label::new(RichText::new(s).size(15.0).color(MUTED)).wrap());
        };
        let head = |ui: &mut Ui, s: &str| {
            ui.add(Label::new(RichText::new(s).font(display(33.0))).wrap());
            ui.add_space(4.0);
        };
        let wide = |s: &str, c| solid(s, c).min_size(vec2(170.0, 40.0));
        match &self.stage {
            Stage::Ready if self.removing => {
                head(ui, l.t("Remove Reclaim", "Reclaim entfernen"));
                text(ui, l.t(
                    "Removes the application and its shortcuts. Your personal files remain untouched.",
                    "Entfernt das Programm und seine Verknüpfungen. Deine eigenen Dateien bleiben unberührt.",
                ));
                ui.add_space(22.0);
                ui.horizontal(|ui| {
                    if ui.add(wide(l.t("Uninstall", "Deinstallieren"), ALERT)).clicked() {
                        self.start(&ctx);
                    }
                    if ui.add(Button::new(l.t("Cancel", "Abbrechen")).min_size(vec2(100.0, 40.0))).clicked() {
                        ctx.send_viewport_cmd(ViewportCommand::Close);
                    }
                });
            }
            Stage::Ready => {
                head(ui, "Reclaim");
                text(ui, l.t(
                    "See at a glance what takes up your disk space and uninstall what you no longer need.",
                    "Sieh auf einen Blick, was deinen Speicher belegt, und deinstalliere, was du nicht mehr brauchst.",
                ));
                ui.add_space(16.0);
                ui.label(RichText::new(l.t("Language", "Sprache")).font(strong(13.5)));
                ui.horizontal(|ui| {
                    ui.selectable_value(&mut self.lang, Lang::En, "English");
                    ui.selectable_value(&mut self.lang, Lang::De, "Deutsch");
                });
                ui.add_space(12.0);
                ui.label(RichText::new(l.t("Install to", "Installieren in")).font(strong(13.5)));
                ui.horizontal(|ui| {
                    ui.add(TextEdit::singleline(&mut self.dir).desired_width(270.0).margin(Margin::symmetric(9, 7)));
                    if ui.add(Button::new(l.t("Change", "Ändern")).min_size(vec2(0.0, 32.0))).clicked() {
                        if let Some(d) = rfd::FileDialog::new().set_title(l.t("Folder for Reclaim", "Ordner für Reclaim")).pick_folder() {
                            // Always use a dedicated subfolder so files stay isolated.
                            let own = d.file_name().is_some_and(|n| n.eq_ignore_ascii_case("Reclaim"));
                            self.dir = if own { d } else { d.join("Reclaim") }.display().to_string();
                        }
                    }
                });
                let need = match l {
                    Lang::En => format!("Requires {}", bytes_lang(work::needed(), l)),
                    Lang::De => format!("Benötigt {}", bytes_lang(work::needed(), l)),
                };
                ui.label(RichText::new(need).size(12.5).color(MUTED));
                ui.add_space(8.0);
                ui.checkbox(&mut self.desktop, l.t("Create desktop shortcut", "Verknüpfung auf dem Desktop"));
                ui.add_space(18.0);
                let go = if self.update {
                    l.t("Update", "Aktualisieren")
                } else {
                    l.t("Install", "Installieren")
                };
                if ui.horizontal(|ui| ui.add(wide(go, ROUTE)).clicked()).inner {
                    self.start(&ctx);
                }
            }
            Stage::Working(..) => {
                head(ui, if self.removing {
                    l.t("Removing…", "Wird entfernt …")
                } else {
                    l.t("Installing…", "Wird installiert …")
                });
                text(ui, l.t("This only takes a few seconds.", "Das dauert nur ein paar Sekunden."));
            }
            Stage::Done => {
                head(ui, if self.removing {
                    l.t("Removed", "Entfernt")
                } else {
                    l.t("Installed", "Installiert")
                });
                text(ui, if self.removing {
                    l.t("Reclaim has been removed from this PC.", "Reclaim ist nicht mehr auf diesem PC.")
                } else {
                    l.t(
                        "You can find Reclaim in the Start Menu. Windows will ask for administrator privileges on launch so protected folders can be measured as well.",
                        "Du findest Reclaim im Startmenü. Windows fragt bei jedem Start nach Adminrechten, damit auch geschützte Ordner gemessen werden.",
                    )
                });
                ui.add_space(22.0);
                ui.horizontal(|ui| {
                    if !self.removing && ui.add(wide(l.t("Launch Reclaim", "Reclaim starten"), ROUTE)).clicked() {
                        work::launch(&PathBuf::from(self.dir.trim()));
                        ctx.send_viewport_cmd(ViewportCommand::Close);
                    }
                    if ui.add(Button::new(l.t("Close", "Schließen")).min_size(vec2(100.0, 40.0))).clicked() {
                        ctx.send_viewport_cmd(ViewportCommand::Close);
                    }
                });
            }
            Stage::Failed(e) => {
                head(ui, if self.removing {
                    l.t("Removal failed", "Nicht entfernt")
                } else {
                    l.t("Installation failed", "Nicht installiert")
                });
                ui.add(Label::new(RichText::new(e).size(15.0).color(ALERT)).wrap());
                ui.add_space(22.0);
                if ui.horizontal(|ui| ui.add(wide(l.t("Try again", "Noch einmal versuchen"), ROUTE)).clicked()).inner {
                    self.stage = Stage::Ready;
                }
            }
        }
    }

    /// Dev test run: installs automatically into the test folder and saves screenshots.
    #[cfg(feature = "dev")]
    fn dev_shots(&mut self, ctx: &Context) {
        let Ok(dir) = std::env::var("SK_SHOT") else { return };
        let imgs: Vec<_> = ctx.input(|i| i.events.iter().filter_map(|e| if let Event::Screenshot { image, .. } = e { Some(image.clone()) } else { None }).collect());
        let mode = if self.removing { "remove" } else { "setup" };
        for img in imgs {
            save_bmp(&img, &format!("{dir}\\{mode}{}.bmp", self.shot.0));
            self.shot = (self.shot.0 + 1, 0);
            if self.shot.0 == 1 {
                self.start(ctx);
            }
            if self.shot.0 == 3 {
                ctx.send_viewport_cmd(ViewportCommand::Close);
            }
        }
        self.shot.1 += 1;
        let ready = match (self.shot.0, &self.stage) {
            (1, Stage::Working(t, ..)) => t.elapsed().as_secs_f32() > 1.1,
            (1, _) => true,
            (2, Stage::Working(..)) => false,
            _ => self.shot.1 > 20,
        };
        if ready && self.shot.1 < 100_000 {
            self.shot.1 = 100_000;
            ctx.send_viewport_cmd(ViewportCommand::Screenshot(UserData::default()));
        }
        ctx.request_repaint();
    }
}

impl eframe::App for Setup {
    fn update(&mut self, ctx: &Context, _: &mut eframe::Frame) {
        let filled = self.progress(ctx);
        CentralPanel::default().frame(Frame::new().fill(SHEET)).show(ctx, |ui| {
            let all = ui.max_rect();
            if ui.interact(all, Id::new("drag"), Sense::drag()).drag_started() {
                ctx.send_viewport_cmd(ViewportCommand::StartDrag);
            }
            self.paint_map(ui.painter(), filled);
            self.close_button(ui);
            let area = Rect::from_min_max(pos2(MAP_W + 38.0, 50.0), pos2(SIZE.x - 34.0, SIZE.y - 20.0));
            ui.allocate_new_ui(UiBuilder::new().max_rect(area), |ui| self.content(ui));
        });
        #[cfg(feature = "dev")]
        self.dev_shots(ctx);
    }
}

/// Rounded window corners on Windows 11 despite borderless window decorations.
fn round_corners(cc: &eframe::CreationContext) {
    use windows::Win32::Foundation::HWND;
    use windows::Win32::Graphics::Dwm::*;
    if let Ok(h) = cc.window_handle() {
        if let RawWindowHandle::Win32(w) = h.as_raw() {
            let round = DWMWCP_ROUND;
            unsafe {
                let _ = DwmSetWindowAttribute(HWND(w.hwnd.get() as _), DWMWA_WINDOW_CORNER_PREFERENCE, (&round as *const DWM_WINDOW_CORNER_PREFERENCE).cast(), 4);
            }
        }
    }
}

fn main() -> eframe::Result {
    let removing = std::env::args().any(|a| a.eq_ignore_ascii_case("/uninstall"));
    let old = work::existing();
    let here = std::env::current_exe().ok().and_then(|p| p.parent().map(|p| p.to_path_buf()));
    let dir = if removing { here.unwrap_or_default() } else { old.clone().unwrap_or_else(work::default_dir) };
    let lang = Lang::load();
    let title = if removing { lang.t("Remove Reclaim", "Reclaim entfernen") } else { "Reclaim Setup" };
    let options = eframe::NativeOptions {
        viewport: ViewportBuilder::default().with_title(title).with_inner_size(SIZE).with_resizable(false).with_decorations(false).with_icon(icon()),
        centered: true,
        ..Default::default()
    };
    let target = dir.clone();
    let r = eframe::run_native(
        title,
        options,
        Box::new(move |cc| {
            setup_style(&cc.egui_ctx);
            round_corners(cc);
            Ok(Box::new(Setup {
                stage: Stage::Ready,
                removing,
                update: old.is_some(),
                lang,
                dir: dir.display().to_string(),
                desktop: true,
                land: build_land(),
                #[cfg(feature = "dev")]
                shot: (0, 0),
            }))
        }),
    );
    if removing && work::existing().is_none() {
        work::remove_self(&target);
    }
    r
}
