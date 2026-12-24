#![windows_subsystem = "windows"]
#[cfg(feature = "dev")]
mod demo;
mod mft;
mod programs;
mod scan;
mod trash;

use egui::*;
use kit::*;
use programs::{Program, Source};
use scan::{Dir, Drive, Key, Node, Progress};
use std::collections::HashSet;
use std::sync::atomic::Ordering::Relaxed;
use std::sync::mpsc::{channel, Receiver, Sender};
use std::sync::Arc;
use std::time::{Duration, Instant};

const ROW: f32 = 27.0;
const MAX_CHILDREN: usize = 500;

enum Msg {
    Scanned(Dir, Vec<(u64, Key)>, f32),
    Programs(Vec<Program>),
    /// Program is gone; `bool`: whether its folder was removed too.
    Gone(Program, bool),
    Failed(Program, String),
    GaveUp(String),
    Trashed(Doomed, Result<(), String>),
}

/// Entry queued to be moved to the Recycle Bin.
#[derive(Clone)]
struct Doomed {
    path: String,
    name: String,
    size: u64,
    files: Option<u64>,
    /// Installed programs that may stop working if this path is deleted.
    breaks: Vec<String>,
}

/// Selection from the context menu.
enum Act {
    Uninstall(Program),
    Program(String),
    Explorer(String),
    Copy(String),
    Trash(Doomed),
}

#[derive(PartialEq, Clone, Copy)]
enum Tab {
    Map,
    Programs,
    Largest,
}

#[derive(PartialEq, Clone, Copy)]
enum Sort {
    Size,
    Name,
}

struct Row {
    key: Key,
    parent_size: u64,
    /// Summarized remaining entries at the end of very large folders.
    rest: usize,
}

struct Tile {
    rect: Rect,
    key: Key,
    color: Color32,
    label: Option<String>,
    group: bool,
}

struct App {
    tx: Sender<Msg>,
    rx: Receiver<Msg>,
    lang: Lang,
    drives: Vec<Drive>,
    cur: usize,
    root: Option<Dir>,
    scanning: Option<(Arc<Progress>, Instant)>,
    took: f32,
    denied: u64,
    programs: Vec<Program>,
    tab: Tab,
    expanded: HashSet<Key>,
    rows: Vec<Row>,
    dirty: bool,
    sel: Key,
    focus: Key,
    reveal: bool,
    tiles: Vec<Tile>,
    tiles_for: Option<(Key, Rect)>,
    largest: Vec<(u64, Key)>,
    search: String,
    sort: Sort,
    psel: Option<String>,
    confirm: Option<Program>,
    doomed: Option<Doomed>,
    #[cfg(feature = "dev")]
    inject: Vec<(Pos2, PointerButton)>,
    watching: HashSet<String>,
    toast: Option<(String, bool, Instant)>,
    #[cfg(feature = "dev")]
    shot: (u32, u32),
}

impl App {
    fn new(cc: &eframe::CreationContext) -> Self {
        setup_style(&cc.egui_ctx);
        scan::enable_backup_privilege();
        let (tx, rx) = channel();
        let drives = drives_now();
        let sys = std::env::var("SystemDrive").unwrap_or_else(|_| "C:".into());
        let cur = drives.iter().position(|d| d.root.starts_with(&sys)).unwrap_or(0);
        let mut a = App {
            tx,
            rx,
            lang: Lang::load(),
            drives,
            cur,
            root: None,
            scanning: None,
            took: 0.0,
            denied: 0,
            programs: vec![],
            tab: Tab::Map,
            expanded: HashSet::new(),
            rows: vec![],
            dirty: true,
            sel: vec![],
            focus: vec![],
            reveal: false,
            tiles: vec![],
            tiles_for: None,
            largest: vec![],
            search: String::new(),
            sort: Sort::Size,
            psel: None,
            confirm: None,
            doomed: None,
            #[cfg(feature = "dev")]
            inject: vec![],
            watching: HashSet::new(),
            toast: None,
            #[cfg(feature = "dev")]
            shot: (0, 0),
        };
        a.load_programs(&cc.egui_ctx);
        a.start_scan(&cc.egui_ctx);
        a
    }

    fn fmt_bytes(&self, n: u64) -> String {
        bytes_lang(n, self.lang)
    }

    fn fmt_count(&self, n: u64) -> String {
        count_lang(n, self.lang)
    }

    fn load_programs(&self, ctx: &Context) {
        #[cfg(feature = "dev")]
        if demo::on() {
            let _ = self.tx.send(Msg::Programs(demo::programs()));
            return;
        }
        let (tx, ctx) = (self.tx.clone(), ctx.clone());
        std::thread::spawn(move || {
            let _ = tx.send(Msg::Programs(programs::load()));
            ctx.request_repaint();
        });
    }

    fn start_scan(&mut self, ctx: &Context) {
        self.drives = drives_now();
        self.cur = self.cur.min(self.drives.len().saturating_sub(1));
        #[allow(unused_mut)]
        let Some(mut d) = self.drives.get(self.cur).cloned() else { return };
        #[cfg(feature = "dev")]
        if let Ok(r) = std::env::var("SK_ROOT") {
            d.root = r;
        }
        if let Some(old) = self.root.take() {
            std::thread::spawn(move || drop(old));
        }
        self.reset_view();
        self.largest.clear();
        let prog = Arc::new(Progress::default());
        self.scanning = Some((prog.clone(), Instant::now()));
        let (tx, ctx) = (self.tx.clone(), ctx.clone());
        #[cfg(feature = "dev")]
        if demo::on() {
            let dir = demo::tree();
            let big = dir.largest(300);
            let _ = tx.send(Msg::Scanned(dir, big, 12.0));
            return;
        }
        std::thread::spawn(move || {
            let t = Instant::now();
            let dir = scan::scan(&d.root, d.ntfs, &prog);
            let big = dir.largest(300);
            let _ = tx.send(Msg::Scanned(dir, big, t.elapsed().as_secs_f32()));
            ctx.request_repaint();
        });
    }

    fn reset_view(&mut self) {
        self.expanded.clear();
        self.expanded.insert(vec![]);
        self.sel.clear();
        self.focus.clear();
        self.tiles_for = None;
        self.dirty = true;
    }

    /// Populates measured folder sizes on matching program entries.
    fn measure(&mut self) {
        let Some(root) = &self.root else { return };
        for p in &mut self.programs {
            if let Some(Node::Dir(d)) = p.location.as_deref().and_then(|l| root.find(l)).and_then(|k| root.node(&k)) {
                p.size = d.size;
                p.measured = true;
            }
        }
    }

    fn poll(&mut self, ctx: &Context) {
        let l = self.lang;
        while let Ok(m) = self.rx.try_recv() {
            match m {
                Msg::Scanned(d, big, t) => {
                    if let Some((p, _)) = self.scanning.take() {
                        self.denied = p.denied.load(Relaxed);
                    }
                    self.took = t;
                    self.root = Some(d);
                    self.largest = big;
                    self.reset_view();
                    self.measure();
                }
                Msg::Programs(p) => {
                    self.programs = p;
                    self.measure();
                }
                Msg::Gone(p, folder_gone) => {
                    self.watching.remove(&p.key);
                    self.programs.retain(|x| x.key != p.key);
                    let mut text = match l {
                        Lang::En => format!("{} has been uninstalled.", p.name),
                        Lang::De => format!("{} wurde deinstalliert.", p.name),
                    };
                    if folder_gone {
                        let key = p.location.as_deref().and_then(|loc| self.root.as_ref()?.find(loc));
                        if let Some(size) = key.and_then(|k| self.take_out(&k)) {
                            let sz = bytes_lang(size, l);
                            text += &match l {
                                Lang::En => format!(" {sz} freed."),
                                Lang::De => format!(" {sz} sind wieder frei."),
                            };
                        }
                    } else if let Some(loc) = &p.location {
                        text += &match l {
                            Lang::En => format!(" Some files remain in {loc}."),
                            Lang::De => format!(" Es liegen noch Dateien in {loc}."),
                        };
                    }
                    self.drives = drives_now();
                    self.toast = Some((text, false, Instant::now()));
                }
                Msg::Failed(p, e) => {
                    self.watching.remove(&p.key);
                    let text = match l {
                        Lang::En => format!("Could not uninstall {}. {e}", p.name),
                        Lang::De => format!("{} konnte nicht deinstalliert werden. {e}", p.name),
                    };
                    self.toast = Some((text, true, Instant::now()));
                }
                Msg::Trashed(d, Ok(())) => {
                    if let Some(k) = self.root.as_ref().and_then(|r| r.locate(&d.path)) {
                        self.take_out(&k);
                    }
                    self.drives = drives_now();
                    let sz = bytes_lang(d.size, l);
                    let text = match l {
                        Lang::En => format!("{} moved to the Recycle Bin. {sz} will be freed when you empty it.", d.name),
                        Lang::De => format!("{} liegt im Papierkorb. Die {sz} werden frei, wenn du ihn leerst.", d.name),
                    };
                    self.toast = Some((text, false, Instant::now()));
                }
                Msg::Trashed(d, Err(e)) => {
                    let text = match l {
                        Lang::En => format!("{} could not be fully deleted. {e}", d.name),
                        Lang::De => format!("{} konnte nicht vollständig gelöscht werden. {e}", d.name),
                    };
                    self.toast = Some((text, true, Instant::now()));
                }
                Msg::GaveUp(k) => {
                    self.watching.remove(&k);
                }
            }
        }
        if self.scanning.is_some() {
            ctx.request_repaint_after(Duration::from_millis(80));
        }
        if let Some((_, _, t)) = &self.toast {
            if t.elapsed().as_secs() >= 12 {
                self.toast = None;
            } else {
                ctx.request_repaint_after(Duration::from_secs(1));
            }
        }
    }

    /// Removes an entry from the tree while keeping expanded folders open.
    fn take_out(&mut self, key: &[u32]) -> Option<u64> {
        let root = self.root.as_mut()?;
        let open: Vec<String> = self.expanded.iter().map(|k| root.path(k)).collect();
        let parent = root.path(&key[..key.len().saturating_sub(1)]);
        let focus = root.path(&self.focus);
        let gone = root.remove(key)?;
        self.expanded = open.iter().filter_map(|p| root.find(p)).collect();
        self.sel = root.find(&parent).unwrap_or_default();
        self.focus = root.find(&focus).unwrap_or_else(|| self.sel.clone());
        self.largest = root.largest(300);
        self.tiles_for = None;
        self.dirty = true;
        self.measure();
        Some(gone.size)
    }

    /// Shared context menu for the currently selected item.
    fn item_menu(&self, ui: &mut Ui) -> Option<Act> {
        let l = self.lang;
        let root = self.root.as_ref()?;
        let node = root.node(&self.sel)?;
        let path = root.path(&self.sel);
        let owner = self.owner(&path);
        let mut act = None;
        ui.set_min_width(230.0);
        ui.label(elide(ui.painter(), node.name(), strong(13.5), INK, 300.0));
        ui.separator();
        if let Some(o) = owner {
            let name: String = if o.name.chars().count() > 32 { o.name.chars().take(31).chain(['…']).collect() } else { o.name.clone() };
            let label = match l {
                Lang::En => format!("Uninstall {name}"),
                Lang::De => format!("{name} deinstallieren"),
            };
            if ui.button(RichText::new(label).color(ALERT)).clicked() {
                act = Some(Act::Uninstall(o.clone()));
            }
            if ui.button(l.t("View program", "Programm ansehen")).clicked() {
                act = Some(Act::Program(o.key.clone()));
            }
        }
        if ui.button(l.t("Show in Explorer", "Im Explorer zeigen")).clicked() {
            act = Some(Act::Explorer(path.clone()));
        }
        if ui.button(l.t("Copy path", "Pfad kopieren")).clicked() {
            act = Some(Act::Copy(path.clone()));
        }
        ui.separator();
        if trash::protected(&path) {
            ui.add_enabled(false, Button::new(l.t("Delete disabled: required by Windows", "Löschen gesperrt: gehört zu Windows")));
        } else if ui.button(RichText::new(l.t("Move to Recycle Bin", "In den Papierkorb")).color(ALERT)).clicked() {
            let inside = format!("{}\\", path.to_lowercase());
            let mut breaks: Vec<String> = self.programs.iter().filter(|p| p.location.as_ref().is_some_and(|loc| format!("{}\\", loc.to_lowercase()).starts_with(&inside))).map(|p| p.name.clone()).collect();
            if let Some(o) = owner.filter(|o| !breaks.contains(&o.name)) {
                breaks.push(o.name.clone());
            }
            let files = if let Node::Dir(d) = node { Some(d.files) } else { None };
            act = Some(Act::Trash(Doomed { path, name: node.name().to_string(), size: node.size(), files, breaks }));
        }
        if act.is_some() {
            ui.close_menu();
        }
        act
    }

    fn act(&mut self, act: Act, ctx: &Context) {
        match act {
            Act::Uninstall(p) => self.confirm = Some(p),
            Act::Program(k) => {
                self.psel = Some(k);
                self.search.clear();
                self.tab = Tab::Programs;
            }
            Act::Explorer(p) => programs::show_in_explorer(&p),
            Act::Copy(p) => {
                ctx.copy_text(p);
                self.toast = Some((self.lang.t("Path copied.", "Pfad kopiert.").into(), false, Instant::now()));
            }
            Act::Trash(d) => self.doomed = Some(d),
        }
    }

    fn trash_dialog(&mut self, ctx: &Context) {
        let Some(d) = self.doomed.clone() else { return };
        let l = self.lang;
        let mut close = false;
        let m = Modal::new(Id::new("trash")).frame(Frame::new().fill(SHEET).corner_radius(8).inner_margin(22).stroke(Stroke::new(1.0_f32, LINE))).show(ctx, |ui| {
            ui.set_width(430.0);
            let title = match l {
                Lang::En => format!("Move {} to the Recycle Bin?", d.name),
                Lang::De => format!("{} in den Papierkorb?", d.name),
            };
            ui.add(Label::new(RichText::new(title).font(display(20.0))).wrap());
            ui.add_space(4.0);
            let what = match (l, d.files) {
                (Lang::En, Some(n)) => format!("{} in {} files", bytes_lang(d.size, l), count_lang(n, l)),
                (Lang::De, Some(n)) => format!("{} in {} Dateien", bytes_lang(d.size, l), count_lang(n, l)),
                (_, None) => bytes_lang(d.size, l),
            };
            let body_msg = match l {
                Lang::En => format!("{what}. Space is only freed once you empty the Recycle Bin."),
                Lang::De => format!("{what}. Der Platz wird erst frei, wenn du den Papierkorb leerst."),
            };
            ui.add(Label::new(body_msg).wrap());
            if !d.breaks.is_empty() {
                let more = if d.breaks.len() > 3 {
                    match l {
                        Lang::En => format!(" and {} more", d.breaks.len() - 3),
                        Lang::De => format!(" und {} weitere", d.breaks.len() - 3),
                    }
                } else {
                    String::new()
                };
                let names = d.breaks.iter().take(3).cloned().collect::<Vec<_>>().join(", ");
                let warn = match l {
                    Lang::En => format!("Affects installed programs: {names}{more}. They may stop working afterwards. Uninstalling is cleaner."),
                    Lang::De => format!("Betrifft installierte Programme: {names}{more}. Sie laufen danach vielleicht nicht mehr. Deinstallieren ist sauberer."),
                };
                ui.add(Label::new(RichText::new(warn).font(strong(14.0)).color(ALERT)).wrap());
            }
            ui.add(Label::new(RichText::new(&d.path).color(MUTED).size(13.0)).wrap());
            ui.add_space(12.0);
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                if ui.add(solid(l.t("Move to Recycle Bin", "In den Papierkorb"), ALERT)).clicked() {
                    let msg = match l {
                        Lang::En => format!("Moving {} to the Recycle Bin…", d.name),
                        Lang::De => format!("{} wird in den Papierkorb verschoben …", d.name),
                    };
                    self.toast = Some((msg, false, Instant::now()));
                    let (tx, ctx) = (self.tx.clone(), ui.ctx().clone());
                    std::thread::spawn(move || {
                        let r = trash::recycle(&d.path, l);
                        let _ = tx.send(Msg::Trashed(d, r));
                        ctx.request_repaint();
                    });
                    close = true;
                }
                if ui.button(l.t("Cancel", "Abbrechen")).clicked() {
                    close = true;
                }
            });
        });
        if close || m.should_close() {
            self.doomed = None;
        }
    }

    fn run_uninstall(&mut self, p: Program, ctx: &Context) {
        let l = self.lang;
        let fresh = self.watching.insert(p.key.clone());
        let msg = match l {
            Lang::En => format!("Started uninstalling {}.", p.name),
            Lang::De => format!("Deinstallation von {} gestartet.", p.name),
        };
        self.toast = Some((msg, false, Instant::now()));
        let (tx, ctx) = (self.tx.clone(), ctx.clone());
        std::thread::spawn(move || {
            if let Err(e) = programs::uninstall(&p, l) {
                let _ = tx.send(Msg::Failed(p, e));
                ctx.request_repaint();
                return;
            }
            if !fresh {
                return;
            }
            for _ in 0..900 {
                std::thread::sleep(Duration::from_secs(2));
                if !p.still_there() {
                    std::thread::sleep(Duration::from_secs(3));
                    let gone = p.location.as_deref().is_some_and(|loc| !std::path::Path::new(loc).exists());
                    let _ = tx.send(Msg::Gone(p, gone));
                    ctx.request_repaint();
                    return;
                }
            }
            let _ = tx.send(Msg::GaveUp(p.key));
        });
    }

    /// The program that owns a path (longest matching install folder wins).
    fn owner(&self, path: &str) -> Option<&Program> {
        let low = path.to_lowercase();
        self.programs
            .iter()
            .filter_map(|p| p.location.as_ref().map(|loc| (loc.to_lowercase(), p)))
            .filter(|(loc, _)| low.strip_prefix(loc.as_str()).is_some_and(|r| r.is_empty() || r.starts_with('\\')))
            .max_by_key(|(loc, _)| loc.len())
            .map(|x| x.1)
    }

    fn select(&mut self, key: Key, refocus: bool) {
        for n in 0..key.len() {
            self.expanded.insert(key[..n].to_vec());
        }
        if refocus {
            let is_dir = matches!(self.root.as_ref().and_then(|r| r.node(&key)), Some(Node::Dir(_)));
            self.focus = if is_dir { key.clone() } else { key[..key.len().saturating_sub(1)].to_vec() };
        }
        self.sel = key;
        self.reveal = true;
        self.dirty = true;
    }

    fn rebuild_rows(&mut self) {
        fn add(d: &Dir, key: &Key, open: &HashSet<Key>, out: &mut Vec<Row>) {
            let kids = d.children(MAX_CHILDREN);
            for i in &kids {
                let mut k = key.clone();
                k.push(*i);
                out.push(Row { key: k.clone(), parent_size: d.size, rest: 0 });
                if let Some(Node::Dir(c)) = d.child(*i) {
                    if open.contains(&k) {
                        add(c, &k, open, out);
                    }
                }
            }
            let rest = d.dirs.len() + d.items.len() - kids.len();
            if rest > 0 {
                let mut k = key.clone();
                k.push(u32::MAX);
                out.push(Row { key: k, parent_size: d.size, rest });
            }
        }
        self.rows.clear();
        if let Some(r) = &self.root {
            self.rows.push(Row { key: vec![], parent_size: r.size, rest: 0 });
            if self.expanded.contains(&vec![]) {
                add(r, &vec![], &self.expanded, &mut self.rows);
            }
        }
        self.dirty = false;
    }

    fn top_bar(&mut self, ui: &mut Ui) {
        let l = self.lang;
        ui.horizontal(|ui| {
            ui.label(RichText::new("Reclaim").font(display(24.0)));
            ui.add_space(18.0);
            for (t, name) in [
                (Tab::Map, l.t("Folders", "Ordner")),
                (Tab::Programs, l.t("Programs", "Programme")),
                (Tab::Largest, l.t("Largest files", "Größte Dateien")),
            ] {
                let on = self.tab == t;
                let r = ui.add(Button::new(RichText::new(name).font(if on { strong(15.0) } else { body(15.0) }).color(if on { INK } else { MUTED })).frame(false));
                if on {
                    ui.painter().line_segment([r.rect.left_bottom() + vec2(0.0, 3.0), r.rect.right_bottom() + vec2(0.0, 3.0)], Stroke::new(2.5_f32, ROUTE));
                }
                if r.clicked() {
                    self.tab = t;
                }
                ui.add_space(10.0);
            }
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                let idle = self.scanning.is_none();
                if ui.add_enabled(idle, Button::new(l.t("Rescan", "Neu scannen"))).clicked() {
                    self.load_programs(ui.ctx());
                    self.start_scan(ui.ctx());
                }
                for i in (0..self.drives.len()).rev() {
                    let d = self.drives[i].clone();
                    let (r, resp) = ui.allocate_exact_size(vec2(150.0, 36.0), if idle { Sense::click() } else { Sense::hover() });
                    let p = ui.painter();
                    let on = i == self.cur;
                    if resp.hovered() || on {
                        p.rect_filled(r, 5.0, if on { ROUTE_SOFT } else { PAPER });
                    }
                    p.text(r.left_top() + vec2(9.0, 4.0), Align2::LEFT_TOP, &d.root[..2], strong(14.0), INK);
                    let free_txt = match l {
                        Lang::En => format!("{} free", bytes_lang(d.free, l)),
                        Lang::De => format!("{} frei", bytes_lang(d.free, l)),
                    };
                    p.text(r.right_top() + vec2(-9.0, 5.0), Align2::RIGHT_TOP, free_txt, body(12.5), MUTED);
                    let bar = Rect::from_min_max(pos2(r.left() + 9.0, r.bottom() - 9.0), pos2(r.right() - 9.0, r.bottom() - 5.0));
                    let used = 1.0 - d.free as f32 / d.total.max(1) as f32;
                    p.rect_filled(bar, 2.0, LINE);
                    p.rect_filled(Rect::from_min_size(bar.min, vec2(bar.width() * used, bar.height())), 2.0, if used > 0.93 { ALERT } else { ROUTE });
                    let hover = match l {
                        Lang::En => format!("{} of {} used", bytes_lang(d.total - d.free, l), bytes_lang(d.total, l)),
                        Lang::De => format!("{} von {} belegt", bytes_lang(d.total - d.free, l), bytes_lang(d.total, l)),
                    };
                    if resp.on_hover_text(hover).clicked() {
                        self.cur = i;
                        self.start_scan(ui.ctx());
                    }
                }
            });
        });
    }

    fn scan_view(&self, ui: &mut Ui) {
        let l = self.lang;
        let Some((prog, start)) = &self.scanning else {
            ui.centered_and_justified(|ui| ui.label(l.t("No drive found. Connect one and click Rescan.", "Kein Laufwerk gefunden. Schließe eins an und klicke auf „Neu scannen“.")));
            return;
        };
        let d = &self.drives[self.cur];
        let done = prog.bytes.load(Relaxed);
        let part = (done as f32 / (d.total - d.free).max(1) as f32).min(1.0);
        let r = ui.max_rect();
        let w = r.width().min(560.0);
        let area = Rect::from_center_size(r.center(), vec2(w, 150.0));
        let p = ui.painter();
        let heading = match l {
            Lang::En => format!("Scanning drive {}", &d.root[..2]),
            Lang::De => format!("Laufwerk {} wird vermessen", &d.root[..2]),
        };
        p.text(area.left_top(), Align2::LEFT_TOP, heading, display(26.0), INK);
        let bar = Rect::from_min_size(area.left_top() + vec2(0.0, 48.0), vec2(w, 16.0));
        // The progress bar itself is styled as a map strip: one segment per category color.
        p.rect_filled(bar, 3.0, PAPER);
        for (i, (_, c)) in CATS.iter().enumerate() {
            let (a, b) = (i as f32 / 8.0, (i + 1) as f32 / 8.0);
            if part > a {
                p.rect_filled(Rect::from_min_max(pos2(bar.left() + w * a, bar.top()), pos2(bar.left() + w * part.min(b) - 1.0, bar.bottom())), 0.0, *c);
            }
        }
        let progress_txt = match l {
            Lang::En => format!("{} in {} files", self.fmt_bytes(done), self.fmt_count(prog.files.load(Relaxed))),
            Lang::De => format!("{} in {} Dateien", self.fmt_bytes(done), self.fmt_count(prog.files.load(Relaxed))),
        };
        p.text(bar.left_bottom() + vec2(0.0, 12.0), Align2::LEFT_TOP, progress_txt, strong(15.0), INK);
        p.text(bar.right_bottom() + vec2(0.0, 12.0), Align2::RIGHT_TOP, format!("{} s", start.elapsed().as_secs()), body(14.0), MUTED);
        let cur = prog.current.lock().unwrap().clone();
        let g = elide(p, &cur, body(12.5), MUTED, w);
        p.galley(bar.left_bottom() + vec2(0.0, 40.0), g, MUTED);
    }

    fn tree(&mut self, ui: &mut Ui) {
        let l = self.lang;
        if self.dirty {
            self.rebuild_rows();
        }
        self.tree_keys(ui);
        let w = ui.available_width();
        let (head, _) = ui.allocate_exact_size(vec2(w, 24.0), Sense::hover());
        let cols = |r: Rect| (r.right() - 268.0, r.right() - 176.0, r.right() - 92.0, r.right() - 12.0);
        let (c0, c1, c2, c3) = cols(head);
        let p = ui.painter();
        p.text(pos2(head.left() + 30.0, head.center().y), Align2::LEFT_CENTER, l.t("Name", "Name"), body(12.5), MUTED);
        p.text(pos2(c0, head.center().y), Align2::LEFT_CENTER, l.t("Share of folder", "Anteil am Ordner"), body(12.5), MUTED);
        p.text(pos2(c2, head.center().y), Align2::RIGHT_CENTER, l.t("Size", "Größe"), body(12.5), MUTED);
        p.text(pos2(c3, head.center().y), Align2::RIGHT_CENTER, l.t("Files", "Dateien"), body(12.5), MUTED);

        let mut area = ScrollArea::vertical().auto_shrink(false).id_salt("tree");
        if self.reveal {
            self.reveal = false;
            if let Some(i) = self.rows.iter().position(|r| r.key == self.sel) {
                let step = ROW + ui.spacing().item_spacing.y;
                let h = ui.available_height();
                let id = ui.make_persistent_id(Id::new("tree"));
                let off = scroll_area::State::load(ui.ctx(), id).map_or(0.0, |s| s.offset.y);
                let y = i as f32 * step;
                if y < off || y + step > off + h {
                    area = area.vertical_scroll_offset((y - h / 3.0).max(0.0));
                }
            }
        }
        let root = self.root.as_ref().unwrap();
        let (mut click, mut toggle, mut act) = (None, None, None);
        ui.spacing_mut().item_spacing.y = 0.0;
        area.show_rows(ui, ROW, self.rows.len(), |ui, range| {
            for row in &self.rows[range] {
                let (r, resp) = ui.allocate_exact_size(vec2(ui.available_width(), ROW), Sense::click());
                let p = ui.painter();
                let x = r.left() + 10.0 + row.key.len() as f32 * 16.0;
                let y = r.center().y;
                if row.rest > 0 {
                    let more = match l {
                        Lang::En => format!("{} more smaller items", count_lang(row.rest as u64, l)),
                        Lang::De => format!("{} weitere kleinere Einträge", count_lang(row.rest as u64, l)),
                    };
                    p.text(pos2(x + 18.0, y), Align2::LEFT_CENTER, more, body(13.0), MUTED);
                    continue;
                }
                let Some(node) = root.node(&row.key) else { continue };
                let on = row.key == self.sel;
                if on || resp.hovered() {
                    p.rect_filled(r, 0.0, if on { ROUTE_SOFT } else { PAPER });
                }
                let (c0, c1b, c2, c3) = cols(r);
                let color = CATS[node.cat()].1;
                if let Node::Dir(d) = node {
                    if !d.dirs.is_empty() || !d.items.is_empty() {
                        let c = pos2(x + 4.0, y);
                        let pts = if self.expanded.contains(&row.key) {
                            vec![c + vec2(-4.5, -2.5), c + vec2(4.5, -2.5), c + vec2(0.0, 3.0)]
                        } else {
                            vec![c + vec2(-2.5, -4.5), c + vec2(3.0, 0.0), c + vec2(-2.5, 4.5)]
                        };
                        p.add(Shape::convex_polygon(pts, MUTED, Stroke::NONE));
                    }
                    // Folder icon tinted by its dominant file category
                    let f = Rect::from_center_size(pos2(x + 21.0, y + 1.0), vec2(15.0, 11.0));
                    p.rect_filled(Rect::from_min_size(f.min - vec2(0.0, 2.5), vec2(7.0, 5.0)), 1.5, color);
                    p.rect_filled(f, 1.5, color);
                } else {
                    p.rect_filled(Rect::from_center_size(pos2(x + 21.0, y), vec2(9.0, 12.0)), 1.0, color);
                }
                let name = elide(p, node.name(), if row.key.is_empty() { strong(14.0) } else { body(14.0) }, INK, c0 - x - 44.0);
                p.galley(pos2(x + 35.0, y - name.size().y / 2.0), name, INK);
                let part = node.size() as f32 / row.parent_size.max(1) as f32;
                let bar = Rect::from_min_max(pos2(c0, y - 4.0), pos2(c1b - 44.0, y + 4.0));
                p.rect_filled(bar, 1.0, LINE);
                p.rect_filled(Rect::from_min_size(bar.min, vec2(bar.width() * part, 8.0)), 1.0, ROUTE);
                let pct = match l {
                    Lang::En => format!("{:.0}%", part * 100.0),
                    Lang::De => format!("{:.0} %", part * 100.0),
                };
                p.text(pos2(c1b, y), Align2::RIGHT_CENTER, pct, body(12.5), MUTED);
                p.text(pos2(c2, y), Align2::RIGHT_CENTER, bytes_lang(node.size(), l), strong(13.5), INK);
                if let Node::Dir(d) = node {
                    let t = if d.denied { l.t("denied", "gesperrt").into() } else { count_lang(d.files, l) };
                    p.text(pos2(c3, y), Align2::RIGHT_CENTER, t, body(12.5), MUTED);
                }
                if resp.clicked() {
                    let on_arrow = resp.interact_pointer_pos().is_some_and(|m| m.x < x + 14.0);
                    if on_arrow { toggle = Some(row.key.clone()) } else { click = Some(row.key.clone()) }
                }
                if resp.double_clicked() {
                    toggle = Some(row.key.clone());
                }
                if resp.secondary_clicked() {
                    click = Some(row.key.clone());
                }
                resp.context_menu(|ui| act = self.item_menu(ui).or(act.take()));
            }
        });
        let _ = c1;
        if let Some(a) = act {
            self.act(a, ui.ctx());
        }
        if let Some(k) = click {
            self.select(k, true);
            self.reveal = false;
        }
        if let Some(k) = toggle {
            if !self.expanded.remove(&k) {
                self.expanded.insert(k);
            }
            self.dirty = true;
        }
    }

    fn tree_keys(&mut self, ui: &Ui) {
        if ui.ctx().memory(|m| m.focused().is_some()) || self.confirm.is_some() || self.doomed.is_some() {
            return;
        }
        let pressed = |k| ui.input(|i| i.key_pressed(k));
        let at = self.rows.iter().position(|r| r.key == self.sel).unwrap_or(0);
        let step = if pressed(egui::Key::ArrowDown) { 1 } else if pressed(egui::Key::ArrowUp) { -1 } else { 0 };
        if step != 0 {
            if let Some(r) = self.rows.get((at as i32 + step).max(0) as usize).filter(|r| r.rest == 0) {
                self.select(r.key.clone(), true);
            }
        } else if pressed(egui::Key::ArrowRight) && self.expanded.insert(self.sel.clone()) {
            self.dirty = true;
        } else if pressed(egui::Key::ArrowLeft) {
            if self.expanded.remove(&self.sel) {
                self.dirty = true;
            } else if !self.sel.is_empty() {
                self.select(self.sel[..self.sel.len() - 1].to_vec(), true);
            }
        }
        if self.dirty {
            self.rebuild_rows();
        }
    }

    fn crumbs(&mut self, ui: &mut Ui) {
        let mut go = None;
        ui.horizontal(|ui| {
            ui.spacing_mut().item_spacing.x = 3.0;
            let root = self.root.as_ref().unwrap();
            let n = self.focus.len();
            let from = if n > 5 { n - 4 } else { 0 };
            for i in std::iter::once(0).chain(from.max(1)..=n) {
                if i > 0 {
                    ui.label(RichText::new(if i == from && from > 1 { "… \\" } else { "\\" }).color(MUTED));
                }
                let name = root.node(&self.focus[..i]).map_or("", |x| x.name()).trim_end_matches('\\');
                let short: String = if name.chars().count() > 24 { name.chars().take(23).chain(['…']).collect() } else { name.into() };
                if ui.add(Button::new(RichText::new(short).font(if i == n { strong(14.0) } else { body(14.0) })).frame(false).min_size(vec2(0.0, 24.0))).clicked() {
                    go = Some(self.focus[..i].to_vec());
                }
            }
        });
        if let Some(k) = go {
            self.select(k, true);
        }
    }

    fn map(&mut self, ui: &mut Ui, height: f32) {
        let l = self.lang;
        let (rect, resp) = ui.allocate_exact_size(vec2(ui.available_width(), height.max(80.0)), Sense::click());
        let want = (self.focus.clone(), rect);
        let root = self.root.as_ref().unwrap();
        if self.tiles_for.as_ref() != Some(&want) {
            self.tiles.clear();
            if let Some(Node::Dir(d)) = root.node(&self.focus) {
                lay_out(d, &self.focus, rect, 0, &mut self.tiles);
            }
            self.tiles_for = Some(want);
        }
        let p = ui.painter_at(rect);
        p.rect_filled(rect, 0.0, PAPER);
        if self.tiles.is_empty() {
            p.text(rect.center(), Align2::CENTER_CENTER, l.t("This folder uses no disk space.", "Dieser Ordner belegt keinen Platz."), body(14.0), MUTED);
        }
        for t in &self.tiles {
            p.rect_filled(t.rect, 0.0, t.color);
            if let Some(lbl) = &t.label {
                let g = elide(&p, lbl, if t.group { strong(12.0) } else { body(12.0) }, INK, t.rect.width() - 8.0);
                p.galley(t.rect.min + vec2(4.0, 1.0), g, INK);
            }
        }
        if let Some(t) = self.tiles.iter().rev().find(|t| t.key == self.sel) {
            p.rect_stroke(t.rect, 0.0, Stroke::new(2.5_f32, INK), StrokeKind::Inside);
        }
        let hit = resp.hover_pos().and_then(|m| self.tiles.iter().rev().find(|t| t.rect.contains(m)));
        let hit_key = hit.map(|t| t.key.clone());
        let mut act = None;
        resp.context_menu(|ui| act = self.item_menu(ui));
        if let Some(a) = act {
            self.act(a, ui.ctx());
            return;
        }
        if let (true, Some(k)) = (resp.secondary_clicked(), hit_key) {
            self.select(k, false);
            return;
        }
        let Some(t) = hit else { return };
        p.rect_stroke(t.rect, 0.0, Stroke::new(1.5_f32, INK), StrokeKind::Inside);
        let key = t.key.clone();
        let (path, size) = (root.path(&key), root.node(&key).map_or(0, |n| n.size()));
        let resp = resp.on_hover_ui_at_pointer(|ui| {
            ui.set_max_width(420.0);
            ui.label(RichText::new(bytes_lang(size, l)).font(strong(14.0)));
            ui.label(RichText::new(path).small());
        });
        if resp.double_clicked() {
            self.select(key, true);
        } else if resp.clicked() {
            self.select(key, false);
        }
    }

    fn details(&mut self, ui: &mut Ui) {
        let l = self.lang;
        let root = self.root.as_ref().unwrap();
        let Some(node) = root.node(&self.sel) else { return };
        let path = root.path(&self.sel);
        let owner = self.owner(&path).cloned();
        ui.horizontal(|ui| {
            let g = elide(ui.painter(), node.name(), display(19.0), INK, ui.available_width() - 110.0);
            ui.label(g);
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| ui.label(RichText::new(bytes_lang(node.size(), l)).font(display(19.0))));
        });
        ui.add(Label::new(RichText::new(&path).color(MUTED).size(13.0)).selectable(true).wrap());
        let cat = cat_name(node.cat(), l);
        let info = match (l, node) {
            (Lang::En, Node::Dir(d)) => format!("{} files, mostly {cat}", count_lang(d.files, l)),
            (Lang::De, Node::Dir(d)) => format!("{} Dateien, überwiegend {cat}", count_lang(d.files, l)),
            (Lang::En, Node::File(f)) if f.size == 0 => "Uses no disk space: empty, online-only, or already counted via a hardlink".into(),
            (Lang::De, Node::File(f)) if f.size == 0 => "Belegt keinen eigenen Platz: leer, nur online oder schon an anderer Stelle gezählt".into(),
            (Lang::En, Node::File(_)) => format!("File, type {cat}"),
            (Lang::De, Node::File(_)) => format!("Datei, Typ {cat}"),
        };
        ui.label(RichText::new(info).size(13.0));
        if let Some(o) = &owner {
            let owned = match l {
                Lang::En => format!("Belongs to {}. {}.", o.name, o.origin(l)),
                Lang::De => format!("Gehört zu {}. {}.", o.name, o.origin(l)),
            };
            ui.label(RichText::new(owned).font(strong(13.5)));
        }
        ui.add_space(2.0);
        ui.horizontal_wrapped(|ui| {
            if let Some(o) = owner {
                if ui.add(solid(l.t("Uninstall", "Deinstallieren"), ALERT)).clicked() {
                    self.confirm = Some(o.clone());
                }
                if ui.button(l.t("View program", "Programm ansehen")).clicked() {
                    self.psel = Some(o.key);
                    self.search.clear();
                    self.tab = Tab::Programs;
                }
            }
            if ui.button(l.t("Show in Explorer", "Im Explorer zeigen")).clicked() {
                programs::show_in_explorer(&path);
            }
            if ui.button(l.t("Copy path", "Pfad kopieren")).clicked() {
                ui.ctx().copy_text(path);
                self.toast = Some((l.t("Path copied.", "Pfad kopiert.").into(), false, Instant::now()));
            }
        });
    }

    fn map_tab(&mut self, ctx: &Context) {
        let l = self.lang;
        SidePanel::left("tree_panel").default_width(620.0).width_range(430.0..=ctx.screen_rect().width() - 380.0).frame(Frame::new().fill(SHEET).inner_margin(Margin { left: 6, right: 0, top: 6, bottom: 0 })).show(ctx, |ui| self.tree(ui));
        CentralPanel::default().frame(Frame::new().fill(SHEET).inner_margin(Margin::symmetric(14, 8))).show(ctx, |ui| {
            self.crumbs(ui);
            TopBottomPanel::bottom("details").show_separator_line(false).frame(Frame::new().inner_margin(Margin { top: 8, bottom: 6, ..Default::default() })).show_inside(ui, |ui| {
                ui.horizontal_wrapped(|ui| {
                    ui.spacing_mut().item_spacing.x = 5.0;
                    for (i, (_, c)) in CATS.iter().enumerate() {
                        let (r, _) = ui.allocate_exact_size(vec2(11.0, 11.0), Sense::hover());
                        ui.painter().rect_filled(r, 0.0, *c);
                        ui.label(RichText::new(cat_name(i, l)).size(12.5));
                        ui.add_space(7.0);
                    }
                });
                ui.add_space(8.0);
                self.details(ui);
            });
            let h = ui.available_height();
            self.map(ui, h);
        });
    }

    fn programs_tab(&mut self, ctx: &Context) {
        let l = self.lang;
        let q = self.search.to_lowercase();
        let mut list: Vec<usize> = (0..self.programs.len())
            .filter(|&i| {
                let p = &self.programs[i];
                q.is_empty() || p.name.to_lowercase().contains(&q) || p.publisher.to_lowercase().contains(&q)
            })
            .collect();
        if self.sort == Sort::Size {
            list.sort_by(|&a, &b| self.programs[b].size.cmp(&self.programs[a].size));
        }
        if self.psel.is_none() {
            self.psel = list.first().map(|&i| self.programs[i].key.clone());
        }
        SidePanel::right("prog_details").exact_width(370.0).resizable(false).frame(Frame::new().fill(PAPER).inner_margin(18)).show(ctx, |ui| self.program_details(ui));
        CentralPanel::default().frame(Frame::new().fill(SHEET).inner_margin(Margin { left: 14, right: 6, top: 10, bottom: 0 })).show(ctx, |ui| {
            ui.horizontal(|ui| {
                ui.add(TextEdit::singleline(&mut self.search).hint_text(l.t("Search program or publisher", "Programm oder Hersteller suchen")).desired_width(290.0).margin(Margin::symmetric(9, 6)));
                ui.add_space(8.0);
                ui.label(RichText::new(l.t("Sort by", "Sortieren nach")).color(MUTED));
                ui.selectable_value(&mut self.sort, Sort::Size, l.t("Size", "Größe"));
                ui.selectable_value(&mut self.sort, Sort::Name, l.t("Name", "Name"));
                let count_txt = match l {
                    Lang::En => format!("{} programs", list.len()),
                    Lang::De => format!("{} Programme", list.len()),
                };
                ui.label(RichText::new(count_txt).color(MUTED));
            });
            ui.add_space(6.0);
            if list.is_empty() {
                ui.label(if self.programs.is_empty() {
                    l.t("Loading programs…", "Programme werden geladen …")
                } else {
                    l.t("No matches. Try a shorter search term.", "Kein Treffer. Versuche einen kürzeren Namen.")
                });
            }
            let max = list.iter().map(|&i| self.programs[i].size).max().unwrap_or(1).max(1);
            ui.spacing_mut().item_spacing.y = 0.0;
            ScrollArea::vertical().auto_shrink(false).id_salt("progs").show_rows(ui, 48.0, list.len(), |ui, range| {
                for &i in &list[range] {
                    let prog = &self.programs[i];
                    let (r, resp) = ui.allocate_exact_size(vec2(ui.available_width() - 6.0, 48.0), Sense::click());
                    let on = self.psel.as_deref() == Some(&prog.key);
                    let p = ui.painter();
                    if on || resp.hovered() {
                        p.rect_filled(r, 0.0, if on { ROUTE_SOFT } else { PAPER });
                    }
                    let right = r.right() - 134.0;
                    let g = elide(p, &prog.name, strong(14.5), INK, right - 210.0 - r.left());
                    p.galley(r.min + vec2(10.0, 5.0), g, INK);
                    let sub = match (prog.publisher.is_empty(), prog.version.is_empty()) {
                        (false, false) => format!("{}, Version {}", prog.publisher, prog.version),
                        (true, false) => format!("Version {}", prog.version),
                        _ => prog.publisher.clone(),
                    };
                    let g = elide(p, &sub, body(12.5), MUTED, right - 210.0 - r.left());
                    p.galley(r.min + vec2(10.0, 25.0), g, MUTED);
                    let size = if prog.size == 0 { l.t("unknown", "unbekannt").into() } else { bytes_lang(prog.size, l) };
                    p.text(pos2(right, r.center().y), Align2::RIGHT_CENTER, size, strong(14.0), if prog.size == 0 { MUTED } else { INK });
                    let bar = Rect::from_min_size(pos2(right - 190.0, r.center().y - 4.0), vec2(105.0, 8.0));
                    p.rect_filled(bar, 1.0, LINE);
                    p.rect_filled(Rect::from_min_size(bar.min, vec2(105.0 * prog.size as f32 / max as f32, 8.0)), 1.0, ROUTE);
                    let b = Rect::from_min_size(pos2(r.right() - 122.0, r.center().y - 15.0), vec2(114.0, 30.0));
                    let b = ui.new_child(UiBuilder::new().max_rect(b)).add_sized(b.size(), Button::new(RichText::new(l.t("Uninstall", "Deinstallieren")).color(ALERT)));
                    if b.clicked() {
                        self.confirm = Some(prog.clone());
                    }
                    if resp.clicked() || b.clicked() {
                        self.psel = Some(prog.key.clone());
                    }
                }
            });
        });
    }

    fn program_details(&mut self, ui: &mut Ui) {
        let l = self.lang;
        let Some(p) = self.programs.iter().find(|p| Some(&p.key) == self.psel.as_ref()).cloned() else {
            ui.label(l.t("Select a program on the left.", "Wähle links ein Programm aus."));
            return;
        };
        ScrollArea::vertical().auto_shrink(false).show(ui, |ui| {
            ui.add(Label::new(RichText::new(&p.name).font(display(21.0))).wrap());
            let size = match (l, p.size, p.measured) {
                (_, 0, _) => l.t("Size unknown", "Größe unbekannt").into(),
                (Lang::En, s, true) => format!("{} measured", bytes_lang(s, l)),
                (Lang::De, s, true) => format!("{} gemessen", bytes_lang(s, l)),
                (Lang::En, s, false) => format!("{} reported by publisher", bytes_lang(s, l)),
                (Lang::De, s, false) => format!("{} laut Hersteller", bytes_lang(s, l)),
            };
            ui.label(RichText::new(size).font(strong(15.0)));
            ui.add_space(8.0);
            if ui.add(solid(l.t("Uninstall", "Deinstallieren"), ALERT)).clicked() {
                self.confirm = Some(p.clone());
            }
            ui.add_space(12.0);
            let mut line = |name: &str, value: &str| {
                if !value.is_empty() {
                    ui.label(RichText::new(name).color(MUTED).size(12.5));
                    ui.add(Label::new(RichText::new(value).size(13.5)).selectable(true).wrap());
                    ui.add_space(5.0);
                }
            };
            line(l.t("Folder", "Ordner"), p.location.as_deref().unwrap_or(l.t("Not specified by publisher", "Vom Hersteller nicht angegeben")));
            line(l.t("Source", "Quelle"), p.origin(l));
            line(l.t("Publisher", "Hersteller"), &p.publisher);
            line("Version", &p.version);
            line(l.t("Installed on", "Installiert am"), &p.date);
            line(l.t("Registry key", "Registry-Eintrag"), &p.registry());
            line(l.t("Uninstall command", "Deinstallationsbefehl"), &p.uninstall);
            if let Some(loc) = &p.location {
                ui.add_space(6.0);
                ui.horizontal_wrapped(|ui| {
                    if let Some(k) = self.root.as_ref().and_then(|r| r.find(loc)) {
                        if ui.button(l.t("Show on map", "Auf der Karte zeigen")).clicked() {
                            self.select(k, true);
                            self.tab = Tab::Map;
                        }
                    }
                    if ui.button(l.t("Show in Explorer", "Im Explorer zeigen")).clicked() {
                        programs::show_in_explorer(loc);
                    }
                });
            }
        });
    }

    fn largest_tab(&mut self, ctx: &Context) {
        let l = self.lang;
        CentralPanel::default().frame(Frame::new().fill(SHEET).inner_margin(Margin { left: 14, right: 6, top: 10, bottom: 0 })).show(ctx, |ui| {
            let Some(root) = &self.root else { return self.scan_view(ui) };
            ui.label(RichText::new(l.t("Click a file to locate it on the map. Right-click for more actions.", "Klicke auf eine Datei, um sie auf der Karte zu sehen. Rechtsklick zeigt weitere Aktionen.")).color(MUTED));
            ui.spacing_mut().item_spacing.y = 0.0;
            let (mut go, mut menu, mut act) = (None, None, None);
            let max = self.largest.first().map_or(1, |x| x.0).max(1);
            ScrollArea::vertical().auto_shrink(false).id_salt("big").show_rows(ui, 44.0, self.largest.len(), |ui, range| {
                for (size, key) in &self.largest[range] {
                    let Some(node) = root.node(key) else { continue };
                    let (r, resp) = ui.allocate_exact_size(vec2(ui.available_width() - 6.0, 44.0), Sense::click());
                    let p = ui.painter();
                    if resp.hovered() {
                        p.rect_filled(r, 0.0, PAPER);
                    }
                    let c = CATS[node.cat()].1;
                    let bar = Rect::from_min_size(r.min + vec2(100.0, 11.0), vec2(170.0 * *size as f32 / max as f32, 22.0));
                    p.rect_filled(bar, 0.0, c);
                    p.text(pos2(r.left() + 88.0, r.center().y), Align2::RIGHT_CENTER, bytes_lang(*size, l), strong(14.0), INK);
                    let w = r.width() - 300.0;
                    let g = elide(p, node.name(), strong(14.0), INK, w);
                    p.galley(r.min + vec2(286.0, 4.0), g, INK);
                    let g = elide(p, &root.path(&key[..key.len() - 1]), body(12.5), MUTED, w);
                    p.galley(r.min + vec2(286.0, 23.0), g, MUTED);
                    if resp.clicked() {
                        go = Some(key.clone());
                    }
                    if resp.secondary_clicked() {
                        menu = Some(key.clone());
                    }
                    resp.context_menu(|ui| act = self.item_menu(ui).or(act.take()));
                }
            });
            if let Some(a) = act {
                self.act(a, ui.ctx());
            }
            if let Some(k) = menu {
                self.select(k, true);
            }
            if let Some(k) = go {
                self.select(k, true);
                self.tab = Tab::Map;
            }
        });
    }

    fn status(&self, ui: &mut Ui) {
        let l = self.lang;
        if let Some((t, bad, _)) = &self.toast {
            ui.label(RichText::new(t).font(strong(13.0)).color(if *bad { ALERT } else { INK }));
            return;
        }
        let Some(r) = &self.root else {
            ui.label(RichText::new(l.t("Sizes appear once the scan completes.", "Größen erscheinen, sobald der Scan fertig ist.")).size(13.0).color(MUTED));
            return;
        };
        let d = &self.drives[self.cur];
        let used = d.total - d.free;
        let mut t = match l {
            Lang::En => format!("Read {} files in {:.0} s.", count_lang(r.files, l), self.took.max(1.0)),
            Lang::De => format!("{} Dateien in {:.0} s gelesen.", count_lang(r.files, l), self.took.max(1.0)),
        };
        if used > r.size {
            let diff = bytes_lang(used - r.size, l);
            let tot = bytes_lang(used, l);
            t += &match l {
                Lang::En => format!(" {diff} of {tot} used do not belong to any visible file (e.g. restore points)."),
                Lang::De => format!(" {diff} der belegten {tot} gehören zu keiner sichtbaren Datei, z. B. Wiederherstellungspunkte."),
            };
        }
        if self.denied > 0 {
            let den = count_lang(self.denied, l);
            t += &match l {
                Lang::En => format!(" {den} folders were denied."),
                Lang::De => format!(" {den} Ordner waren gesperrt."),
            };
        }
        ui.label(RichText::new(t).size(13.0).color(MUTED));
    }

    fn confirm_dialog(&mut self, ctx: &Context) {
        let Some(p) = self.confirm.clone() else { return };
        let l = self.lang;
        let mut close = false;
        let m = Modal::new(Id::new("confirm")).frame(Frame::new().fill(SHEET).corner_radius(8).inner_margin(22).stroke(Stroke::new(1.0_f32, LINE))).show(ctx, |ui| {
            ui.set_width(430.0);
            let title = match l {
                Lang::En => format!("Uninstall {}?", p.name),
                Lang::De => format!("{} deinstallieren?", p.name),
            };
            ui.add(Label::new(RichText::new(title).font(display(20.0))).wrap());
            ui.add_space(4.0);
            ui.add(Label::new(if p.source == Source::Store {
                l.t(
                    "Windows will remove this app immediately, including its saved data.",
                    "Windows entfernt die App sofort, samt ihren gespeicherten Daten.",
                )
            } else {
                l.t(
                    "The publisher's uninstaller will launch. Some remove the program without further confirmation.",
                    "Das Deinstallationsprogramm des Herstellers öffnet sich. Manche entfernen das Programm ohne weitere Nachfrage.",
                )
            }).wrap());
            if let Some(loc) = &p.location {
                ui.add(Label::new(RichText::new(loc).color(MUTED).size(13.0)).wrap());
            }
            ui.add_space(12.0);
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                if ui.add(solid(l.t("Uninstall", "Deinstallieren"), ALERT)).clicked() {
                    self.run_uninstall(p, ui.ctx());
                    close = true;
                }
                if ui.button(l.t("Cancel", "Abbrechen")).clicked() {
                    close = true;
                }
            });
        });
        if close || m.should_close() {
            self.confirm = None;
        }
    }

    /// Promo screenshots with synthetic data plus tile geometry as JSON for video rendering.
    #[cfg(feature = "dev")]
    fn demo_shots(&mut self, ctx: &Context, dir: &str) {
        ctx.set_zoom_factor(1.2);
        let img = ctx.input(|i| i.events.iter().find_map(|e| if let Event::Screenshot { image, .. } = e { Some(image.clone()) } else { None }));
        if let Some(img) = img {
            let n = self.shot.0;
            save_bmp(&img, &format!("{dir}\\demo{n}.bmp"));
            if let Some(root) = &self.root {
                let hex = |c: Color32| format!("#{:02x}{:02x}{:02x}", c.r(), c.g(), c.b());
                let rows: Vec<String> = self.tiles.iter().map(|t| format!("{{\"p\":{:?},\"r\":[{:.2},{:.2},{:.2},{:.2}],\"c\":\"{}\",\"l\":{:?},\"g\":{}}}", root.path(&t.key), t.rect.left(), t.rect.top(), t.rect.width(), t.rect.height(), hex(t.color), t.label.clone().unwrap_or_default(), t.group)).collect();
                let s = ctx.screen_rect();
                let _ = std::fs::write(format!("{dir}\\demo{n}.json"), format!("{{\"w\":{},\"h\":{},\"tiles\":[{}]}}", s.width(), s.height(), rows.join(",\n")));
            }
            self.shot = (n + 1, 0);
            self.inject.clear();
            let game = "C:\\Games\\Nebula Drift";
            match n {
                0 => {
                    let k = self.root.as_ref().unwrap().find(game).unwrap();
                    if let Some(t) = self.tiles.iter().find(|t| t.key == k) {
                        self.inject = vec![(t.rect.min + vec2(50.0, 8.0), PointerButton::Secondary)];
                    }
                }
                1 => {
                    self.confirm = self.programs.iter().find(|p| p.name == "Nebula Drift").cloned();
                    self.inject = vec![(pos2(640.0, 712.0), PointerButton::Middle)];
                }
                2 => {
                    let p = self.confirm.take().unwrap();
                    demo::FREED.store(p.size, Relaxed);
                    let _ = self.tx.send(Msg::Gone(p, true));
                }
                3 => self.tab = Tab::Programs,
                _ => ctx.send_viewport_cmd(ViewportCommand::Close),
            }
        }
        self.shot.1 += 1;
        if self.shot.1 == 34 {
            ctx.send_viewport_cmd(ViewportCommand::Screenshot(UserData::default()));
        }
        ctx.request_repaint();
    }

    /// Dev test run without admin rights: steps through views and saves screenshots.
    #[cfg(feature = "dev")]
    fn dev_shots(&mut self, ctx: &Context) {
        let Ok(dir) = std::env::var("SK_SHOT") else { return };
        if demo::on() {
            return self.demo_shots(ctx, &dir);
        }
        let imgs: Vec<_> = ctx.input(|i| i.events.iter().filter_map(|e| if let Event::Screenshot { image, .. } = e { Some(image.clone()) } else { None }).collect());
        for img in imgs {
            save_bmp(&img, &format!("{dir}\\app{}.bmp", self.shot.0));
            self.shot = (self.shot.0 + 1, 0);
            self.inject.clear();
            match self.shot.0 {
                1 => {}
                2 => {
                    if let Some(k) = self.programs.iter().filter(|p| p.measured).max_by_key(|p| p.size).and_then(|p| self.root.as_ref()?.find(p.location.as_ref()?)) {
                        self.select(k, true);
                    }
                }
                3 => self.inject = vec![(pos2(110.0, 159.0), PointerButton::Secondary)],
                4 => self.inject = vec![(pos2(700.0, 240.0), PointerButton::Secondary)],
                5 => {
                    let path = self.root.as_ref().unwrap().path(&self.sel);
                    self.doomed = Some(Doomed { name: path.rsplit('\\').next().unwrap().into(), path, size: 1 << 32, files: Some(12), breaks: vec!["Steam".into()] });
                    self.inject = vec![(pos2(640.0, 700.0), PointerButton::Middle)];
                }
                6 => {
                    self.doomed = None;
                    self.tab = Tab::Programs
                }
                7 => self.confirm = self.programs.first().cloned(),
                8 => {
                    self.confirm = None;
                    self.tab = Tab::Largest
                }
                _ => {
                    let r = self.root.as_ref().unwrap();
                    let _ = std::fs::write(format!("{dir}\\stats.txt"), format!("{} files {} bytes {} s denied {} programs {}", r.files, r.size, self.took, self.denied, self.programs.len()));
                    ctx.send_viewport_cmd(ViewportCommand::Close)
                }
            }
        }
        self.shot.1 += 1;
        if self.shot.1 == 25 && (self.root.is_some() || self.shot.0 == 0) {
            ctx.send_viewport_cmd(ViewportCommand::Screenshot(UserData::default()));
        }
        if self.shot.1 > 25 && self.shot.0 > 0 && self.root.is_none() {
            self.shot.1 = 0;
        }
        ctx.request_repaint();
    }
}

fn drives_now() -> Vec<Drive> {
    #[cfg(feature = "dev")]
    if demo::on() {
        return demo::drives();
    }
    scan::drives()
}

/// Builds treemap tiles: folders contain their children until too small to display.
fn lay_out(d: &Dir, key: &Key, rect: Rect, depth: u32, out: &mut Vec<Tile>) {
    if d.size == 0 {
        return;
    }
    let px = (rect.width() * rect.height()) as f64 / d.size as f64;
    let mut kids = d.children(600);
    kids.retain(|&i| d.child(i).is_some_and(|n| n.size() as f64 * px >= 12.0));
    let mut sizes: Vec<f64> = kids.iter().map(|&i| d.child(i).unwrap().size() as f64).collect();
    // Leave the unshown remainder as background so tile areas stay proportional.
    sizes.push((d.size as f64 - sizes.iter().sum::<f64>()).max(0.0));
    for (&i, r) in kids.iter().zip(squarify(&sizes, rect)) {
        let r = r.shrink(0.5);
        if r.width() < 1.0 || r.height() < 1.0 {
            continue;
        }
        let n = d.child(i).unwrap();
        let mut k = key.clone();
        k.push(i);
        let color = CATS[n.cat()].1;
        let text = r.width() > 44.0 && r.height() > 17.0;
        let label = text.then(|| n.name().to_string());
        match n {
            Node::Dir(c) if depth < 5 && r.width() > 22.0 && r.height() > 22.0 && (!c.dirs.is_empty() || c.items.len() > 1) => {
                let pale = color.lerp_to_gamma(Color32::WHITE, 0.55);
                out.push(Tile { rect: r, key: k.clone(), color: pale, label, group: true });
                let top = if text && r.height() > 34.0 { 17.0 } else { 2.0 };
                let inner = Rect::from_min_max(r.min + vec2(2.0, top), r.max - vec2(2.0, 2.0));
                lay_out(c, &k, inner, depth + 1, out);
            }
            _ => out.push(Tile { rect: r, key: k, color, label, group: false }),
        }
    }
}

impl eframe::App for App {
    #[cfg(feature = "dev")]
    fn raw_input_hook(&mut self, _: &Context, raw: &mut RawInput) {
        // Each synthetic click spans several frames: hover, press, release.
        if self.shot.1 < 6 {
            return;
        }
        if let Some(&(pos, button)) = self.inject.first() {
            raw.events.retain(|e| !matches!(e, Event::PointerMoved(_) | Event::PointerGone));
            raw.events.push(Event::PointerMoved(pos));
            if self.shot.1 == 9 || self.shot.1 == 11 {
                raw.events.push(Event::PointerButton { pos, button, pressed: self.shot.1 == 9, modifiers: Modifiers::NONE });
            }
            if self.shot.1 >= 40 {
                self.inject.remove(0);
            }
        }
    }

    fn update(&mut self, ctx: &Context, _: &mut eframe::Frame) {
        self.poll(ctx);
        TopBottomPanel::top("top").frame(Frame::new().fill(SHEET).inner_margin(Margin::symmetric(16, 9))).show(ctx, |ui| self.top_bar(ui));
        TopBottomPanel::bottom("status").frame(Frame::new().fill(PAPER).inner_margin(Margin::symmetric(16, 6))).show(ctx, |ui| self.status(ui));
        match self.tab {
            Tab::Programs => self.programs_tab(ctx),
            Tab::Largest => self.largest_tab(ctx),
            Tab::Map if self.root.is_some() => self.map_tab(ctx),
            Tab::Map => {
                CentralPanel::default().frame(Frame::new().fill(SHEET).inner_margin(24)).show(ctx, |ui| self.scan_view(ui));
            }
        }
        self.confirm_dialog(ctx);
        self.trash_dialog(ctx);
        #[cfg(feature = "dev")]
        self.dev_shots(ctx);
    }
}

/// Dev helper: compares MFT and directory-walk scan paths and writes the result to a file.
#[cfg(feature = "dev")]
fn compare(out: &str) {
    scan::enable_backup_privilege();
    let d = scan::drives().into_iter().find(|d| d.root == "C:\\").unwrap();
    let top = |d: &Dir| d.children(9).iter().map(|&i| d.child(i).unwrap()).map(|n| format!("  {} {}\n", n.name(), bytes(n.size()))).collect::<String>();
    let t = Instant::now();
    let fast = mft::scan(&d.root, &Progress::default());
    let mut s = format!("used {}\nmft {:.1}s ", bytes(d.total - d.free), t.elapsed().as_secs_f32());
    s += &fast.as_ref().map_or("FAILED\n".into(), |f| format!("{} files {}\n{}", f.files, bytes(f.size), top(f)));
    let _ = std::fs::write(out, &s);
    let (t, p) = (Instant::now(), Progress::default());
    let w = scan::walk_all(&d.root, true, &p);
    s += &format!("walk {:.1}s {} files {} denied {}\n{}END", t.elapsed().as_secs_f32(), w.files, bytes(w.size), p.denied.load(Relaxed), top(&w));
    let _ = std::fs::write(out, &s);
}

fn main() -> eframe::Result {
    #[cfg(feature = "dev")]
    if let Some(out) = std::env::args().skip_while(|a| a != "--compare").nth(1) {
        compare(&out);
        return Ok(());
    }
    #[allow(unused_mut)]
    let mut options = eframe::NativeOptions {
        viewport: ViewportBuilder::default().with_title("Reclaim").with_inner_size([1280.0, 800.0]).with_min_inner_size([980.0, 600.0]).with_icon(icon()),
        centered: true,
        ..Default::default()
    };
    #[cfg(feature = "dev")]
    if demo::on() {
        options.viewport = ViewportBuilder::default().with_inner_size([2048.0, 1280.0]).with_decorations(false).with_resizable(false).with_position([0.0, 0.0]);
        options.centered = false;
    }
    eframe::run_native("Reclaim", options, Box::new(|cc| Ok(Box::new(App::new(cc)))))
}
