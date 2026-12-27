//! What the file browser shows: the toolbar, the places, the list, the
//! preview, the questions (new folder, rename, delete, name conflicts, the
//! folders of a drop) and the print queue. All of it only reads the state of
//! `files.rs`; every file system call is on a worker.

use crate::app::App;
use crate::files::{FilesDialog, FilesDrag, Shown, Tab, fmt_time};
use crate::fsops::{Answer, Choice, FileEntry, SortKey};
use crate::queue::ItemState;
use crate::theme::{self, Palette};
use crate::worker::Req;
use egui::{Color32, CornerRadius, Key, Margin, RichText, Sense, Stroke, vec2};
use std::path::PathBuf;

const ROW_H: f32 = 24.0;

/// What a row's click, menu or drop asked for (applied after the list is drawn).
enum Act {
    Click { i: usize, ctrl: bool, shift: bool },
    Open(usize),
    Print,
    Rename,
    Copy,
    Cut,
    Paste,
    Delete,
    Reveal,
    Bookmark,
    DropOn { dest: PathBuf, paths: Vec<PathBuf>, copy: bool },
}

fn kind_color(p: &Palette, e: &FileEntry) -> Color32 {
    if e.is_dir {
        p.cool
    } else if e.kind.printable() {
        p.ink
    } else {
        p.muted
    }
}

impl App {
    /// The two views of the central area.
    pub fn tab_bar(&mut self, ui: &mut egui::Ui) {
        ui.horizontal(|ui| {
            for (t, l) in [(Tab::Printer, t!("gui.tab.printer")), (Tab::Files, t!("gui.tab.files"))] {
                if ui.add(egui::Button::selectable(self.tab == t, l)).clicked() {
                    self.tab = t;
                }
            }
        });
        ui.add_space(2.0);
    }

    /// The browser: path bar, filter and search, actions, places, list, preview.
    pub fn files_view(&mut self, ui: &mut egui::Ui) {
        let p = *theme::of(ui);
        let ctx = ui.ctx().clone();
        self.files.start();
        self.files_keys(&ctx);
        self.nav_row(ui);
        self.filter_row(ui, &p);
        self.action_row(ui, &p);
        self.notice_row(ui, &p);
        ui.add_space(4.0);
        let height = ui.available_height();
        egui::Panel::left("files-places").exact_size(170.0).resizable(false).show_separator_line(false).show(
            ui,
            |ui| {
                self.places_pane(ui, &p);
            },
        );
        egui::Panel::right("files-preview").exact_size(250.0).resizable(false).show_separator_line(false).show(
            ui,
            |ui| {
                self.preview_pane(ui, &p);
            },
        );
        egui::CentralPanel::default().frame(egui::Frame::new()).show(ui, |ui| {
            ui.set_min_height(height);
            self.list_pane(ui, &p);
        });
    }

    fn nav_row(&mut self, ui: &mut egui::Ui) {
        ui.horizontal(|ui| {
            let f = &self.files;
            let (can_back, can_fwd, can_up) =
                (!f.back.is_empty(), !f.fwd.is_empty(), f.cwd.parent().is_some_and(|p| !p.as_os_str().is_empty()));
            if ui.add_enabled(can_back, egui::Button::new(t!("gui.files.back"))).clicked() {
                self.files.go_back();
            }
            if ui.add_enabled(can_fwd, egui::Button::new(t!("gui.files.forward"))).clicked() {
                self.files.go_forward();
            }
            if ui.add_enabled(can_up, egui::Button::new(t!("gui.files.up"))).clicked() {
                self.files.up();
            }
            if ui.button(t!("gui.files.home")).clicked() {
                self.files.go_home();
            }
            let reload = ui.button(t!("gui.files.reload"));
            if reload.clicked() {
                self.files.reload();
            }
            let id = egui::Id::unique("files-path");
            let r = ui.add(
                egui::TextEdit::singleline(&mut self.files.path_text)
                    .id(id)
                    .hint_text(t!("gui.files.path_hint"))
                    .desired_width(ui.available_width() - 4.0),
            );
            if self.files.focus_path {
                self.files.focus_path = false;
                r.request_focus();
            }
            if r.lost_focus() {
                if ui.input(|i| i.key_pressed(Key::Enter)) {
                    self.files.go_text();
                } else {
                    self.files.path_text = self.files.cwd.to_string_lossy().into_owned();
                }
            }
            if self.files.loading.is_some_and(|t| t.elapsed().as_millis() > 300) {
                ui.spinner();
            }
        });
    }

    fn filter_row(&mut self, ui: &mut egui::Ui, p: &Palette) {
        ui.horizontal(|ui| {
            let id = egui::Id::unique("files-filter");
            let r = ui.add(
                egui::TextEdit::singleline(&mut self.files.filter)
                    .id(id)
                    .hint_text(t!("gui.files.filter_hint"))
                    .desired_width(380.0),
            );
            if self.files.focus_filter {
                self.files.focus_filter = false;
                r.request_focus();
            }
            if r.changed() {
                // typing goes back to the instant filter of the folder
                if self.files.search.is_some() {
                    self.files.end_search();
                }
                self.files.rebuild_view();
            }
            let enter = r.lost_focus() && ui.input(|i| i.key_pressed(Key::Enter));
            let searching = self.files.search.as_ref().is_some_and(|s| s.running);
            if searching {
                if ui.button(t!("gui.files.stop_search")).clicked() {
                    self.files.cancel_search();
                }
                ui.spinner();
            } else if (ui
                .add_enabled(!self.files.filter.trim().is_empty(), egui::Button::new(t!("gui.files.search_sub")))
                .clicked()
                || enter)
                && !self.files.filter.trim().is_empty()
            {
                self.files.start_search();
            }
            if self.files.search.is_some() && !searching && ui.button(t!("gui.files.back_to_folder")).clicked() {
                self.files.end_search();
            }
            if let Some(t) = self.search_summary() {
                ui.label(RichText::new(t).small().color(p.muted));
            }
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                let hid = ui.checkbox(&mut self.files.show_hidden, t!("gui.files.hidden")).changed();
                let all = !self.files.printable_only;
                if ui
                    .add(egui::Button::selectable(all, t!("gui.files.all_files")))
                    .on_hover_text(t!("gui.files.all_files_tip"))
                    .clicked()
                {
                    self.files.printable_only = !self.files.printable_only;
                    self.files.settings_dirty = Some(std::time::Instant::now());
                    self.files.rebuild_view();
                }
                if hid {
                    self.files.settings_dirty = Some(std::time::Instant::now());
                    self.files.rebuild_view();
                }
            });
        });
    }

    fn action_row(&mut self, ui: &mut egui::Ui, p: &Palette) {
        // (wraps: the German and Polish words are longer than the English ones)
        ui.horizontal_wrapped(|ui| {
            let n = self.files.selected.len();
            let free = self.files.op.is_none();
            let in_folder = self.files.search.is_none();
            if ui.add_enabled(in_folder && free, egui::Button::new(t!("gui.files.new_folder"))).clicked() {
                self.files.request_new_folder();
            }
            if ui.add_enabled(n == 1 && free, egui::Button::new(t!("gui.files.rename"))).on_hover_text("F2").clicked() {
                self.files.request_rename();
            }
            if ui.add_enabled(n > 0, egui::Button::new(t!("gui.files.copy"))).on_hover_text("Ctrl+C").clicked() {
                self.files.copy_selection(false);
            }
            if ui.add_enabled(n > 0, egui::Button::new(t!("gui.files.cut"))).on_hover_text("Ctrl+X").clicked() {
                self.files.copy_selection(true);
            }
            if ui
                .add_enabled(
                    self.files.clipboard.is_some() && in_folder && free,
                    egui::Button::new(t!("gui.files.paste")),
                )
                .on_hover_text("Ctrl+V")
                .clicked()
            {
                self.files.paste();
            }
            if ui
                .add_enabled(n > 0 && free, egui::Button::new(t!("gui.files.delete")))
                .on_hover_text(t!("gui.files.delete_tip"))
                .clicked()
            {
                self.files.request_delete();
            }
            if ui.button(t!("gui.files.reveal")).clicked() {
                self.files.reveal();
            }
            if ui.button(t!("gui.files.bookmark_folder")).clicked() {
                self.files.add_bookmark();
            }
            ui.add_space(12.0);
            let files = self.files.selected_entries().iter().filter(|e| !e.is_dir).count();
            let label = match (files, n) {
                (0, 0) => t!("gui.files.print_dots"),
                (0, _) => t!("gui.files.print_folder"),
                (1, _) => t!("gui.files.print_one"),
                (k, _) => t!("gui.files.print_dots_n", count = k),
            };
            let b = egui::Button::new(RichText::new(label).color(p.accent_ink).strong()).fill(p.accent);
            if ui.add_enabled(n > 0, b).on_hover_text(t!("gui.files.enter")).clicked() {
                self.print_selection();
            }
        });
        if let Some(o) = &self.files.op {
            let mut cancel = false;
            ui.horizontal(|ui| {
                ui.label(RichText::new(&o.label).color(p.ink2));
                let f = if o.p.bytes_total > 0 {
                    o.p.bytes_done as f32 / o.p.bytes_total as f32
                } else if o.p.files_total > 0 {
                    o.p.files_done as f32 / o.p.files_total as f32
                } else {
                    0.0
                };
                ui.add(egui::ProgressBar::new(f.clamp(0.0, 1.0)).desired_width(220.0).fill(p.accent));
                ui.label(RichText::new(&o.p.current).small().color(p.muted));
                if ui.button(t!("gui.button.cancel")).clicked() {
                    cancel = true;
                }
            });
            if cancel {
                self.files.cancel_op();
            }
        }
    }

    fn notice_row(&mut self, ui: &mut egui::Ui, p: &Palette) {
        let Some((ok, lines)) = self.files.notice.clone() else { return };
        let (fg, bg) = if ok { (p.ok, p.ok_soft) } else { (p.bad, p.bad_soft) };
        egui::Frame::new()
            .fill(bg)
            .stroke(Stroke::new(1.0, fg))
            .corner_radius(CornerRadius::same(theme::RADIUS_CONTROL))
            .inner_margin(Margin::symmetric(10, 4))
            .show(ui, |ui| {
                ui.set_width(ui.available_width());
                ui.horizontal(|ui| {
                    ui.vertical(|ui| {
                        for l in &lines {
                            ui.label(RichText::new(l).color(p.ink));
                        }
                    });
                    ui.with_layout(egui::Layout::right_to_left(egui::Align::Min), |ui| {
                        if ui.small_button("x").clicked() {
                            self.files.notice = None;
                        }
                    });
                });
            });
    }

    // ---------------------------------------------------------------- places

    fn places_pane(&mut self, ui: &mut egui::Ui, p: &Palette) {
        let mut go: Option<PathBuf> = None;
        let mut unbook: Option<String> = None;
        let cwd = self.files.cwd.clone();
        egui::ScrollArea::vertical().id_salt("places").auto_shrink([false, false]).show(ui, |ui| {
            ui.spacing_mut().item_spacing.y = 1.0;
            ui.spacing_mut().button_padding = vec2(6.0, 2.0);
            ui.label(RichText::new(t!("gui.files.places")).small().color(p.muted).strong());
            for pl in self.files.places.iter().filter(|x| x.kind != crate::browser::PlaceKind::Volume) {
                if ui.selectable_label(cwd == pl.path, &pl.name).clicked() {
                    go = Some(pl.path.clone());
                }
            }
            let vols: Vec<_> =
                self.files.places.iter().filter(|x| x.kind == crate::browser::PlaceKind::Volume).collect();
            if !vols.is_empty() {
                ui.add_space(6.0);
                ui.label(RichText::new(t!("gui.files.volumes")).small().color(p.muted).strong());
                for pl in vols {
                    if ui.selectable_label(cwd == pl.path, &pl.name).on_hover_text(pl.path.to_string_lossy()).clicked()
                    {
                        go = Some(pl.path.clone());
                    }
                }
            }
            ui.add_space(6.0);
            ui.label(RichText::new(t!("gui.files.bookmarks")).small().color(p.muted).strong());
            if self.files.bookmarks.is_empty() {
                ui.label(RichText::new(t!("gui.files.none_yet")).small().color(p.muted));
            }
            for b in &self.files.bookmarks {
                let name = std::path::Path::new(b)
                    .file_name()
                    .map(|n| n.to_string_lossy().into_owned())
                    .unwrap_or_else(|| b.clone());
                ui.horizontal(|ui| {
                    if ui.selectable_label(cwd.to_string_lossy() == b.as_str(), &name).on_hover_text(b).clicked() {
                        go = Some(PathBuf::from(b));
                    }
                    if ui.small_button("x").on_hover_text(t!("gui.files.remove_bookmark")).clicked() {
                        unbook = Some(b.clone());
                    }
                });
            }
            ui.add_space(6.0);
            egui::CollapsingHeader::new(RichText::new(t!("gui.files.recent")).small().color(p.muted).strong())
                .default_open(true)
                .show(ui, |ui| {
                    for r in self.files.recent.iter().take(8) {
                        let name = std::path::Path::new(r)
                            .file_name()
                            .map(|n| n.to_string_lossy().into_owned())
                            .unwrap_or_else(|| r.clone());
                        if ui.selectable_label(false, format!("{name} ")).on_hover_text(r).clicked() {
                            go = Some(PathBuf::from(r));
                        }
                    }
                });
        });
        if let Some(b) = unbook {
            self.files.remove_bookmark(&b);
        }
        if let Some(d) = go {
            self.files.go(d);
        }
    }

    // --------------------------------------------------------------- preview

    fn preview_pane(&mut self, ui: &mut egui::Ui, p: &Palette) {
        ui.label(RichText::new(t!("gui.files.section_preview")).small().color(p.muted).strong());
        let pv = &self.files.preview;
        egui::Frame::new()
            .fill(p.paper2)
            .corner_radius(CornerRadius::same(theme::RADIUS_CONTROL))
            .inner_margin(Margin::same(8))
            .show(ui, |ui| {
                ui.set_min_size(vec2(ui.available_width(), 240.0));
                if pv.busy {
                    ui.spinner();
                    return;
                }
                match &pv.shown {
                    None => {
                        ui.label(RichText::new(t!("gui.files.select_to_preview")).small().color(p.muted));
                    }
                    Some(Err(e)) => {
                        ui.label(RichText::new(e).small().color(p.bad));
                    }
                    Some(Ok(Shown::Info(t))) => {
                        ui.label(RichText::new(t).small().color(p.muted));
                    }
                    Some(Ok(Shown::Text(t))) => {
                        ui.add(egui::Label::new(RichText::new(t).monospace().small().color(p.ink2)).wrap());
                    }
                    Some(Ok(Shown::Image(tex, pages))) => {
                        let sz = tex.size_vec2();
                        let w = ui.available_width().min(sz.x);
                        let s = w / sz.x;
                        ui.image((tex.id(), sz * s));
                        ui.label(RichText::new(t!("gui.files.page_1_of", pages = *pages)).small().color(p.muted));
                    }
                }
            });
        if let Some(path) = &pv.path {
            ui.label(
                RichText::new(path.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default())
                    .small()
                    .color(p.ink2),
            );
        }
    }

    // ------------------------------------------------------------------ list

    fn list_pane(&mut self, ui: &mut egui::Ui, p: &Palette) {
        let search = self.files.search.is_some();
        // the header: sortable columns, laid out like the rows
        let (size_w, type_w, mod_w) = (84.0, 110.0, 140.0);
        let total = ui.available_width() - 14.0;
        let name_w = (total - size_w - type_w - mod_w).max(120.0);
        let mut sort: Option<SortKey> = None;
        ui.horizontal(|ui| {
            ui.spacing_mut().item_spacing.x = 0.0;
            let cols = [
                (t!("gui.files.col_name"), SortKey::Name, name_w),
                (t!("gui.files.col_size"), SortKey::Size, size_w),
                (t!("gui.files.col_type"), SortKey::Type, type_w),
                (t!("gui.files.col_modified"), SortKey::Modified, mod_w),
            ];
            for (title, key, w) in cols {
                let arrow =
                    if self.files.sort == key && !search { if self.files.sort_desc { " v" } else { " ^" } } else { "" };
                let label = format!("{title}{arrow}");
                let (rect, resp) = ui.allocate_exact_size(vec2(w, 22.0), Sense::click());
                let (pos, align) = match key {
                    SortKey::Name => (rect.left_center() + vec2(6.0, 0.0), egui::Align2::LEFT_CENTER),
                    SortKey::Size => (rect.right_center() - vec2(10.0, 0.0), egui::Align2::RIGHT_CENTER),
                    SortKey::Type => (rect.left_center() + vec2(10.0, 0.0), egui::Align2::LEFT_CENTER),
                    SortKey::Modified => (rect.left_center(), egui::Align2::LEFT_CENTER),
                };
                let color = if resp.hovered() { p.ink } else { p.muted };
                ui.painter().text(pos, align, &label, egui::FontId::proportional(12.0), color);
                resp.widget_info(|| egui::WidgetInfo::labeled(egui::Role::Button, true, &label));
                if resp.clicked() && !search {
                    sort = Some(key);
                }
            }
        });
        if let Some(k) = sort {
            self.files.set_sort(k);
        }
        ui.separator();
        if let Some(e) = &self.files.list_err {
            ui.label(RichText::new(e).color(p.bad));
            return;
        }
        if self.files.loading.is_some() && self.files.list.is_empty() {
            ui.horizontal(|ui| {
                ui.spinner();
                ui.label(RichText::new(t!("gui.files.reading")).color(p.muted));
            });
            if self.files.loading.is_some_and(|t| t.elapsed().as_secs() >= 3) {
                ui.label(RichText::new(t!("gui.files.slow")).small().color(p.muted));
            }
            return;
        }
        let mut acts: Vec<Act> = Vec::new();
        let n = self.files.rows().len();
        if n == 0 {
            let msg = if search {
                if self.files.search.as_ref().is_some_and(|s| s.running) {
                    t!("gui.files.searching")
                } else {
                    t!("gui.files.nothing_found")
                }
            } else if self.files.list.is_empty() {
                t!("gui.files.empty")
            } else {
                t!("gui.files.all_hidden")
            };
            ui.label(RichText::new(msg).color(p.muted));
            return;
        }
        let modifiers = ui.input(|i| i.modifiers);
        let cursor = self.files.cursor.clone();
        let name_w = (ui.available_width() - 14.0 - size_w - type_w - mod_w).max(120.0);
        let clip_has = self.files.clipboard.is_some();
        let pointer = ui.ctx().pointer_latest_pos();
        egui::ScrollArea::vertical().id_salt("files-list").auto_shrink([false, false]).show_rows(
            ui,
            ROW_H,
            n,
            |ui, range| {
                ui.style_mut().interaction.selectable_labels = false;
                let rows = self.files.rows();
                let root = self.files.search.as_ref().map(|s| s.root.clone());
                for i in range {
                    let e = &rows[i];
                    let selected = self.files.selected.contains(&e.path);
                    let (rect, resp) =
                        ui.allocate_exact_size(vec2(ui.available_width(), ROW_H), Sense::click_and_drag());
                    let is_cursor = cursor.as_ref() == Some(&e.path);
                    let bg = if selected {
                        p.accent_soft
                    } else if resp.hovered() {
                        p.paper2
                    } else {
                        Color32::TRANSPARENT
                    };
                    ui.painter().rect_filled(rect, CornerRadius::same(theme::RADIUS_CONTROL), bg);
                    if is_cursor {
                        ui.painter().rect_stroke(
                            rect,
                            CornerRadius::same(theme::RADIUS_CONTROL),
                            Stroke::new(1.0, p.rule2),
                            egui::StrokeKind::Inside,
                        );
                    }
                    // dropping files on a folder row moves them there
                    let hover_drop =
                        e.is_dir && resp.dnd_hover_payload::<FilesDrag>().is_some_and(|d| !d.0.contains(&e.path));
                    if hover_drop {
                        ui.painter().rect_stroke(
                            rect,
                            CornerRadius::same(theme::RADIUS_CONTROL),
                            Stroke::new(2.0, p.accent),
                            egui::StrokeKind::Inside,
                        );
                    }
                    if let Some(d) = resp.dnd_release_payload::<FilesDrag>()
                        && e.is_dir
                        && !d.0.contains(&e.path)
                    {
                        acts.push(Act::DropOn { dest: e.path.clone(), paths: d.0.clone(), copy: modifiers.command });
                    }
                    let mut cell = ui.new_child(
                        egui::UiBuilder::new()
                            .max_rect(egui::Rect::from_min_size(rect.min + vec2(6.0, 0.0), vec2(name_w - 6.0, ROW_H)))
                            .layout(egui::Layout::left_to_right(egui::Align::Center)),
                    );
                    let shown = if e.is_dir {
                        format!("{}/", e.name)
                    } else if e.is_link {
                        t!("gui.files.link_suffix", name = e.name.as_str())
                    } else {
                        e.name.clone()
                    };
                    cell.add(egui::Label::new(RichText::new(shown).color(kind_color(p, e))).truncate());
                    if let Some(root) = &root
                        && let Some(parent) = e
                            .path
                            .parent()
                            .and_then(|x| x.strip_prefix(root).ok())
                            .filter(|x| !x.as_os_str().is_empty())
                    {
                        cell.add(
                            egui::Label::new(RichText::new(format!("  {}", parent.display())).small().color(p.muted))
                                .truncate(),
                        );
                    }
                    let painter = ui.painter();
                    let font = egui::FontId::proportional(13.0);
                    let y = rect.center().y;
                    let mut x = rect.min.x + name_w;
                    let size = if e.is_dir { String::new() } else { axross_printer_core::text::human_bytes(e.size) };
                    painter.text(
                        egui::pos2(x + size_w - 10.0, y),
                        egui::Align2::RIGHT_CENTER,
                        size,
                        font.clone(),
                        p.muted,
                    );
                    x += size_w;
                    painter.text(
                        egui::pos2(x + 10.0, y),
                        egui::Align2::LEFT_CENTER,
                        e.kind.label(),
                        font.clone(),
                        p.muted,
                    );
                    x += type_w;
                    painter.text(egui::pos2(x, y), egui::Align2::LEFT_CENTER, fmt_time(e.modified), font, p.muted);
                    // click, double click, drag
                    if resp.secondary_clicked() && !selected {
                        acts.push(Act::Click { i, ctrl: false, shift: false });
                    }
                    if resp.clicked() {
                        acts.push(Act::Click { i, ctrl: modifiers.command, shift: modifiers.shift });
                    }
                    if resp.double_clicked() {
                        acts.push(Act::Open(i));
                    }
                    if resp.drag_started() {
                        let mut paths: Vec<PathBuf> = if selected {
                            rows.iter()
                                .filter(|r| self.files.selected.contains(&r.path))
                                .map(|r| r.path.clone())
                                .collect()
                        } else {
                            vec![e.path.clone()]
                        };
                        if paths.is_empty() {
                            paths.push(e.path.clone());
                        }
                        resp.dnd_set_drag_payload(FilesDrag(paths));
                        if !selected {
                            acts.push(Act::Click { i, ctrl: false, shift: false });
                        }
                    }
                    resp.context_menu(|ui| {
                        if ui.button(if e.is_dir { t!("gui.files.open") } else { t!("gui.files.print_dots") }).clicked()
                        {
                            acts.push(if e.is_dir { Act::Open(i) } else { Act::Print });
                            ui.close();
                        }
                        if !e.is_dir && ui.button(t!("gui.files.print_selected")).clicked() {
                            acts.push(Act::Print);
                            ui.close();
                        }
                        ui.separator();
                        for (l, a) in [
                            (t!("gui.files.rename"), Act::Rename),
                            (t!("gui.files.copy"), Act::Copy),
                            (t!("gui.files.cut"), Act::Cut),
                        ] {
                            if ui.button(l).clicked() {
                                acts.push(a);
                                ui.close();
                            }
                        }
                        if ui.add_enabled(clip_has, egui::Button::new(t!("gui.files.paste"))).clicked() {
                            acts.push(Act::Paste);
                            ui.close();
                        }
                        if ui.button(t!("gui.files.delete_dots")).clicked() {
                            acts.push(Act::Delete);
                            ui.close();
                        }
                        ui.separator();
                        if ui.button(t!("gui.files.reveal")).clicked() {
                            acts.push(Act::Reveal);
                            ui.close();
                        }
                        if e.is_dir && ui.button(t!("gui.files.bookmark")).clicked() {
                            acts.push(Act::Bookmark);
                            ui.close();
                        }
                    });
                }
            },
        );
        // a drag in progress: what is carried
        if let Some(d) = egui::DragAndDrop::payload::<FilesDrag>(ui.ctx())
            && let Some(pos) = pointer
        {
            egui::Area::new(egui::Id::unique("files-drag-ghost"))
                .order(egui::Order::Tooltip)
                .fixed_pos(pos + vec2(14.0, 14.0))
                .interactable(false)
                .show(ui.ctx(), |ui| {
                    egui::Frame::new()
                        .fill(p.accent_soft)
                        .stroke(Stroke::new(1.0, p.accent))
                        .corner_radius(CornerRadius::same(theme::RADIUS_CONTROL))
                        .inner_margin(Margin::symmetric(8, 3))
                        .show(ui, |ui| {
                            ui.label(RichText::new(t!("gui.files.drag", count = d.0.len())).small().color(p.ink));
                        });
                });
        }
        for a in acts {
            match a {
                Act::Click { i, ctrl, shift } => self.files.click_row(i, ctrl, shift),
                Act::Open(i) => self.open_row(i),
                Act::Print => self.print_selection(),
                Act::Rename => self.files.request_rename(),
                Act::Copy => self.files.copy_selection(false),
                Act::Cut => self.files.copy_selection(true),
                Act::Paste => self.files.paste(),
                Act::Delete => self.files.request_delete(),
                Act::Reveal => self.files.reveal(),
                Act::Bookmark => {
                    if let Some(e) = self.files.selected_entries().first().filter(|e| e.is_dir) {
                        let s = e.path.to_string_lossy().into_owned();
                        if !self.files.bookmarks.contains(&s) {
                            self.files.bookmarks.push(s);
                            self.files.settings_dirty = Some(std::time::Instant::now());
                        }
                    }
                }
                Act::DropOn { dest, paths, copy } => self.files.move_into(paths, dest, copy),
            }
        }
    }

    /// Enter or a double click on row `i`: a folder opens, a file is printed.
    pub fn open_row(&mut self, i: usize) {
        let Some(e) = self.files.rows().get(i).cloned() else { return };
        if e.is_dir {
            self.files.go(e.path);
        } else {
            self.files.select_only(&e.path);
            self.print_paths(vec![e.path], None);
        }
    }

    /// Print what is selected: files as a job or a batch, folders ask first.
    pub fn print_selection(&mut self) {
        let sel = self.files.selected_entries();
        if sel.is_empty() {
            return;
        }
        if sel.iter().any(|e| e.is_dir) {
            self.drop_paths(sel.into_iter().map(|e| e.path).collect(), None);
        } else {
            self.print_paths(sel.into_iter().map(|e| e.path).collect(), None);
        }
    }

    // ------------------------------------------------------------- keyboard

    fn modal_open(&self) -> bool {
        self.print.is_some()
            || self.add.is_some()
            || self.trust.is_some()
            || self.dynamic.is_some()
            || self.about
            || self.show_settings
            || self.files.conflict.is_some()
            || self.files.drop.is_some()
            || !matches!(self.files.dialog, FilesDialog::None)
    }

    /// The keys of the browser, only when no text field has the keyboard and
    /// no question is open.
    pub fn files_keys(&mut self, ctx: &egui::Context) {
        if self.tab != Tab::Files || self.modal_open() {
            return;
        }
        // Ctrl+F and Ctrl+L work from a text field too
        let (find, locate) = ctx.input_mut(|i| {
            (i.consume_key(egui::Modifiers::COMMAND, Key::F), i.consume_key(egui::Modifiers::COMMAND, Key::L))
        });
        if find {
            self.files.focus_filter = true;
        }
        if locate {
            self.files.focus_path = true;
        }
        if ctx.egui_wants_keyboard_input() {
            // Escape leaves the filter
            if ctx.input(|i| i.key_pressed(Key::Escape)) && ctx.text_edit_focused() {
                ctx.memory_mut(|m| m.stop_text_input());
                if !self.files.filter.is_empty() {
                    self.files.filter.clear();
                    self.files.end_search();
                    self.files.rebuild_view();
                }
            }
            return;
        }
        enum K {
            Enter,
            Up,
            Back,
            Forward,
            All,
            Copy,
            Cut,
            Paste,
            Delete,
            Rename,
            Reload,
            Esc,
            Move(isize, bool),
            Jump(bool, bool),
            NewFolder,
            Text(String),
        }
        let mut keys: Vec<K> = Vec::new();
        ctx.input_mut(|i| {
            let none = egui::Modifiers::NONE;
            let cmd = egui::Modifiers::COMMAND;
            let shift = egui::Modifiers::SHIFT;
            let alt = egui::Modifiers::ALT;
            if i.consume_key(none, Key::Enter) {
                keys.push(K::Enter);
            }
            if i.consume_key(none, Key::Backspace) || i.consume_key(alt, Key::ArrowUp) {
                keys.push(K::Up);
            }
            if i.consume_key(alt, Key::ArrowLeft) {
                keys.push(K::Back);
            }
            if i.consume_key(alt, Key::ArrowRight) {
                keys.push(K::Forward);
            }
            if i.consume_key(cmd, Key::A) {
                keys.push(K::All);
            }
            if i.consume_key(cmd, Key::C) {
                keys.push(K::Copy);
            }
            if i.consume_key(cmd, Key::X) {
                keys.push(K::Cut);
            }
            if i.consume_key(cmd, Key::V) {
                keys.push(K::Paste);
            }
            if i.consume_key(none, Key::Delete) {
                keys.push(K::Delete);
            }
            if i.consume_key(none, Key::F2) {
                keys.push(K::Rename);
            }
            if i.consume_key(none, Key::F5) || i.consume_key(cmd, Key::R) {
                keys.push(K::Reload);
            }
            if i.consume_key(cmd | shift, Key::N) {
                keys.push(K::NewFolder);
            }
            if i.consume_key(none, Key::Escape) {
                keys.push(K::Esc);
            }
            for (key, d) in [(Key::ArrowDown, 1isize), (Key::ArrowUp, -1), (Key::PageDown, 10), (Key::PageUp, -10)] {
                if i.consume_key(shift, key) {
                    keys.push(K::Move(d, true));
                }
                if i.consume_key(none, key) {
                    keys.push(K::Move(d, false));
                }
            }
            for (key, end) in [(Key::Home, false), (Key::End, true)] {
                if i.consume_key(shift, key) {
                    keys.push(K::Jump(end, true));
                }
                if i.consume_key(none, key) {
                    keys.push(K::Jump(end, false));
                }
            }
            // type-ahead: plain characters
            let typed: String = i
                .events
                .iter()
                .filter_map(|e| match e {
                    egui::Event::Text(t) => Some(t.clone()),
                    _ => None,
                })
                .collect();
            let typed: String = typed.chars().filter(|c| !c.is_control()).collect();
            if !typed.is_empty() && !i.modifiers.command {
                keys.push(K::Text(typed));
            }
        });
        for k in keys {
            match k {
                K::Enter => {
                    let sel = self.files.selected_entries();
                    match sel.as_slice() {
                        [] => {}
                        [e] if e.is_dir => self.files.go(e.path.clone()),
                        _ => self.print_selection(),
                    }
                }
                K::Up => self.files.up(),
                K::Back => self.files.go_back(),
                K::Forward => self.files.go_forward(),
                K::All => self.files.select_all(),
                K::Copy => self.files.copy_selection(false),
                K::Cut => self.files.copy_selection(true),
                K::Paste => self.files.paste(),
                K::Delete => self.files.request_delete(),
                K::Rename => self.files.request_rename(),
                K::Reload => self.files.reload(),
                K::NewFolder => self.files.request_new_folder(),
                K::Esc => {
                    if self.files.search.is_some() {
                        self.files.end_search();
                    } else if !self.files.filter.is_empty() {
                        self.files.filter.clear();
                        self.files.rebuild_view();
                    } else {
                        self.files.selected.clear();
                    }
                }
                K::Move(d, extend) => self.files.move_cursor(d, extend),
                K::Jump(end, extend) => self.files.jump_to(end, extend),
                K::Text(t) => self.files.type_ahead(&t),
            }
        }
    }

    // --------------------------------------------------------------- dialogs

    /// The questions of the browser (new folder, rename, delete, conflicts, dropped folders).
    pub fn files_dialogs(&mut self, ctx: &egui::Context) {
        let p = if self.dark { theme::DARK } else { theme::LIGHT };
        // new folder / rename
        enum D {
            None,
            Make(String),
            Rename(PathBuf, String),
            RenameAs(PathBuf, String, crate::fsops::Choice),
            Delete,
            Close,
        }
        let mut d = D::None;
        match &mut self.files.dialog {
            FilesDialog::None => {}
            FilesDialog::NewFolder(text) => {
                egui::Modal::new(egui::Id::unique("files-newfolder")).show(ctx, |ui| {
                    ui.set_width(380.0);
                    ui.label(RichText::new(t!("gui.files.new_folder")).heading().color(p.ink));
                    let r = ui.add(egui::TextEdit::singleline(text).desired_width(360.0));
                    r.request_focus();
                    let enter = r.lost_focus() && ui.input(|i| i.key_pressed(Key::Enter));
                    ui.horizontal(|ui| {
                        if ui
                            .add(
                                egui::Button::new(RichText::new(t!("gui.files.create")).color(p.accent_ink).strong())
                                    .fill(p.accent),
                            )
                            .clicked()
                            || enter
                        {
                            d = D::Make(text.clone());
                        }
                        if ui.button(t!("gui.button.cancel")).clicked() || ui.input(|i| i.key_pressed(Key::Escape)) {
                            d = D::Close;
                        }
                    });
                });
            }
            FilesDialog::Rename { path, text } => {
                egui::Modal::new(egui::Id::unique("files-rename")).show(ctx, |ui| {
                    ui.set_width(380.0);
                    ui.label(RichText::new(t!("gui.files.rename")).heading().color(p.ink));
                    let r = ui.add(egui::TextEdit::singleline(text).desired_width(360.0));
                    r.request_focus();
                    let enter = r.lost_focus() && ui.input(|i| i.key_pressed(Key::Enter));
                    ui.horizontal(|ui| {
                        if ui
                            .add(
                                egui::Button::new(RichText::new(t!("gui.files.apply")).color(p.accent_ink).strong())
                                    .fill(p.accent),
                            )
                            .clicked()
                            || enter
                        {
                            d = D::Rename(path.clone(), text.clone());
                        }
                        if ui.button(t!("gui.button.cancel")).clicked() || ui.input(|i| i.key_pressed(Key::Escape)) {
                            d = D::Close;
                        }
                    });
                });
            }
            FilesDialog::RenameTaken { path, name } => {
                egui::Modal::new(egui::Id::unique("files-rename-taken")).show(ctx, |ui| {
                    ui.set_width(420.0);
                    ui.label(RichText::new(t!("gui.files.exists_title")).heading().color(p.ink));
                    ui.label(RichText::new(name.as_str()).monospace().color(p.ink2));
                    ui.add_space(6.0);
                    ui.horizontal(|ui| {
                        if ui.button(t!("gui.files.replace")).clicked() {
                            d = D::RenameAs(path.clone(), name.clone(), crate::fsops::Choice::Replace);
                        }
                        if ui.button(t!("gui.files.keep_both")).clicked() {
                            d = D::RenameAs(path.clone(), name.clone(), crate::fsops::Choice::KeepBoth);
                        }
                        if ui.button(t!("gui.button.cancel")).clicked() || ui.input(|i| i.key_pressed(Key::Escape)) {
                            d = D::Close;
                        }
                    });
                });
            }
            FilesDialog::ConfirmDelete(paths) => {
                egui::Modal::new(egui::Id::unique("files-delete")).show(ctx, |ui| {
                    ui.set_width(460.0);
                    ui.label(RichText::new(t!("gui.files.delete_title", count = paths.len())).heading().color(p.bad));
                    ui.label(RichText::new(t!("gui.files.delete_body")).color(p.ink));
                    for x in paths.iter().take(5) {
                        ui.label(
                            RichText::new(format!(
                                "•  {}",
                                x.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default()
                            ))
                            .color(p.ink2),
                        );
                    }
                    if paths.len() > 5 {
                        ui.label(RichText::new(t!("gui.files.and_more_n", n = paths.len() - 5)).color(p.muted));
                    }
                    ui.add_space(8.0);
                    ui.horizontal(|ui| {
                        if ui
                            .add(
                                egui::Button::new(
                                    RichText::new(t!("gui.files.keep_them")).color(p.accent_ink).strong(),
                                )
                                .fill(p.accent),
                            )
                            .clicked()
                            || ui.input(|i| i.key_pressed(Key::Escape))
                        {
                            d = D::Close;
                        }
                        if ui.add(egui::Button::new(RichText::new(t!("gui.files.delete_perm")).color(p.bad))).clicked()
                        {
                            d = D::Delete;
                        }
                    });
                });
            }
        }
        match d {
            D::None => {}
            D::Close => self.files.dialog = FilesDialog::None,
            D::Make(name) => {
                let parent = self.files.cwd.clone();
                self.files.send(crate::browser::BReq::NewFolder { parent, name });
            }
            D::Rename(path, name) => self.files.send(crate::browser::BReq::Rename { path, name, choice: None }),
            D::RenameAs(path, name, c) => self.files.send(crate::browser::BReq::Rename { path, name, choice: Some(c) }),
            D::Delete => self.files.confirm_delete(),
        }
        // a name conflict during a copy or a move
        if let Some(c) = self.files.conflict.as_mut() {
            let mut answer: Option<Option<Answer>> = None;
            egui::Modal::new(egui::Id::unique("files-conflict")).show(ctx, |ui| {
                ui.set_width(480.0);
                let name = c.dest.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
                ui.label(RichText::new(t!("gui.files.exists_title")).heading().color(p.ink));
                ui.label(RichText::new(name).monospace().color(p.ink2));
                ui.label(
                    RichText::new(c.dest.parent().map(|x| x.to_string_lossy().into_owned()).unwrap_or_default())
                        .small()
                        .color(p.muted),
                );
                ui.checkbox(&mut c.all, t!("gui.files.conflict_all"));
                ui.add_space(6.0);
                ui.horizontal(|ui| {
                    let all = c.all;
                    if ui.button(t!("gui.files.replace")).clicked() {
                        answer = Some(Some(Answer { choice: Choice::Replace, all }));
                    }
                    if ui
                        .add(
                            egui::Button::new(RichText::new(t!("gui.files.keep_both")).color(p.accent_ink).strong())
                                .fill(p.accent),
                        )
                        .clicked()
                    {
                        answer = Some(Some(Answer { choice: Choice::KeepBoth, all }));
                    }
                    if ui.button(t!("gui.files.skip")).clicked() {
                        answer = Some(Some(Answer { choice: Choice::Skip, all }));
                    }
                    if ui.button(t!("gui.files.stop")).clicked() {
                        answer = Some(None);
                    }
                });
            });
            if let Some(a) = answer {
                self.files.answer_conflict(a);
            }
        }
        self.drop_dialog(ctx, &p);
    }

    /// Folders in a drop: print the printable files inside? (not their subfolders, unless ticked)
    fn drop_dialog(&mut self, ctx: &egui::Context, p: &Palette) {
        let Some(dd) = self.files.drop.as_mut() else { return };
        let mut go = false;
        let mut cancel = false;
        let mut recurse: Option<bool> = None;
        egui::Modal::new(egui::Id::unique("files-drop")).show(ctx, |ui| {
            ui.set_width(520.0);
            ui.label(RichText::new(t!("gui.files.drop_title")).heading().color(p.ink));
            if !dd.files.is_empty() {
                ui.label(RichText::new(t!("gui.files.drop_files", count = dd.files.len())).color(p.ink2));
            }
            ui.add_space(4.0);
            for (i, d) in dd.dirs.iter().enumerate() {
                ui.horizontal(|ui| {
                    ui.add_enabled(!d.files.is_empty(), egui::Checkbox::without_text(&mut dd.include[i]));
                    let name = d
                        .path
                        .file_name()
                        .map(|n| n.to_string_lossy().into_owned())
                        .unwrap_or_else(|| d.path.display().to_string());
                    ui.label(RichText::new(format!("{name}/")).color(p.cool));
                    let count = match (&d.error, d.files.len()) {
                        (Some(e), _) => t!("gui.files.drop_unreadable", error = e.to_string()),
                        (None, 0) => t!("gui.files.drop_none"),
                        (None, n) => {
                            format!(
                                "{}{}",
                                t!("gui.files.drop_printable", count = n),
                                if d.truncated { t!("gui.files.drop_truncated") } else { String::new() }
                            )
                        }
                    };
                    let count = if d.skipped_links > 0 {
                        t!("gui.files.drop_links", text = count.as_str(), count = d.skipped_links)
                    } else {
                        count
                    };
                    ui.label(RichText::new(count).small().color(p.muted));
                });
            }
            ui.add_space(4.0);
            let mut rec = dd.recursive;
            if ui.add_enabled(!dd.busy, egui::Checkbox::new(&mut rec, t!("gui.files.recursive"))).changed() {
                recurse = Some(rec);
            }
            if dd.busy {
                ui.spinner();
            }
            let total: usize = dd.files.len()
                + dd.dirs.iter().zip(&dd.include).filter(|(_, inc)| **inc).map(|(d, _)| d.files.len()).sum::<usize>();
            ui.add_space(6.0);
            ui.horizontal(|ui| {
                let label = t!("gui.files.print_total", count = total);
                if ui
                    .add_enabled(
                        total > 0 && !dd.busy,
                        egui::Button::new(RichText::new(label).color(p.accent_ink).strong()).fill(p.accent),
                    )
                    .clicked()
                {
                    go = true;
                }
                if ui.button(t!("gui.button.cancel")).clicked() {
                    cancel = true;
                }
            });
        });
        if let Some(r) = recurse
            && let Some((paths, printer)) = self.files.drop.as_mut().map(|dd| {
                dd.busy = true;
                (dd.dirs.iter().map(|d| d.path.clone()).collect::<Vec<PathBuf>>(), dd.printer.clone())
            })
        {
            let id = self.id();
            self.files.send(crate::browser::BReq::Classify { id, paths, recursive: r, printer });
        }
        if go && let Some(dd) = self.files.drop.take() {
            let mut from_dirs = Vec::new();
            for (d, inc) in dd.dirs.iter().zip(&dd.include) {
                if *inc {
                    from_dirs.extend(d.files.iter().cloned());
                }
            }
            self.finish_drop(dd.printer, dd.files, from_dirs, dd.errors);
        } else if cancel {
            self.files.drop = None;
        }
    }

    // ------------------------------------------------------------ the queue

    /// The batch queue: one row per file with its own state, progress, warnings and Cancel.
    pub fn queue_panel(&mut self, ui: &mut egui::Ui) {
        let p = *theme::of(ui);
        let (done, failed, cancelled, open) = self.queue_counts();
        let mut cancel_all = false;
        let mut clear = false;
        ui.add_space(2.0);
        ui.horizontal(|ui| {
            ui.label(RichText::new(t!("gui.queue.title")).small().color(p.muted).strong());
            ui.label(
                RichText::new(t!("gui.queue.counts", done = done, failed = failed, cancelled = cancelled, open = open))
                    .small()
                    .color(if failed > 0 { p.bad } else { p.muted }),
            );
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                if ui
                    .add_enabled(
                        self.queue.iter().any(|i| i.state.finished()),
                        egui::Button::new(t!("gui.queue.clear_finished")),
                    )
                    .clicked()
                {
                    clear = true;
                }
                if ui.add_enabled(open > 0, egui::Button::new(t!("gui.queue.cancel_all"))).clicked() {
                    cancel_all = true;
                }
            });
        });
        let mut cancel: Option<u64> = None;
        let mut toggle: Option<u64> = None;
        egui::ScrollArea::vertical().id_salt("queue").max_height(190.0).auto_shrink([false, true]).show(ui, |ui| {
            for it in &self.queue {
                ui.horizontal(|ui| {
                    let (word, color) = match it.state {
                        ItemState::Waiting => (it.state.word(), p.muted),
                        ItemState::Scanning | ItemState::Sending => (it.state.word(), p.cool),
                        ItemState::Asking => (it.state.word(), p.accent),
                        ItemState::Done => (it.state.word(), p.ok),
                        ItemState::Failed => (it.state.word(), p.bad),
                        ItemState::Cancelled => (it.state.word(), p.muted),
                    };
                    ui.allocate_ui_with_layout(
                        vec2(280.0, 20.0),
                        egui::Layout::left_to_right(egui::Align::Center),
                        |ui| {
                            ui.set_min_width(280.0);
                            ui.add(egui::Label::new(RichText::new(&it.name).color(p.ink)).truncate());
                        },
                    );
                    ui.allocate_ui_with_layout(
                        vec2(110.0, 20.0),
                        egui::Layout::left_to_right(egui::Align::Center),
                        |ui| {
                            ui.set_min_width(110.0);
                            ui.add(egui::Label::new(RichText::new(&it.printer).small().color(p.muted)).truncate());
                        },
                    );
                    ui.allocate_ui_with_layout(
                        vec2(78.0, 20.0),
                        egui::Layout::left_to_right(egui::Align::Center),
                        |ui| {
                            ui.set_min_width(78.0);
                            ui.label(RichText::new(word).monospace().color(color));
                        },
                    );
                    if it.state.active() || it.state == ItemState::Done {
                        ui.add(
                            egui::ProgressBar::new(it.fraction.clamp(0.0, 1.0))
                                .desired_width(120.0)
                                .desired_height(8.0)
                                .fill(color),
                        );
                    } else {
                        ui.add_space(128.0);
                    }
                    match it.as_is {
                        Some(true) => theme::chip(ui, t!("gui.queue.as_is"), p.cool, p.cool_soft),
                        Some(false) => theme::chip(ui, t!("gui.queue.rendered"), p.muted, p.paper2),
                        None => ui.label(""),
                    };
                    ui.add(
                        egui::Label::new(RichText::new(&it.note).small().color(if it.state == ItemState::Failed {
                            p.bad
                        } else {
                            p.muted
                        }))
                        .truncate(),
                    );
                    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                        if !it.state.finished() && ui.small_button(t!("gui.button.cancel")).clicked() {
                            cancel = Some(it.id);
                        }
                    });
                });
                if !it.warnings.is_empty() {
                    let mut details = it.details;
                    crate::dialogs::scan_banner(ui, &p, &it.warnings, &mut details);
                    if details != it.details {
                        toggle = Some(it.id);
                    }
                }
            }
        });
        if let Some(id) = cancel {
            self.queue_cancel(id);
        }
        if let Some(id) = toggle
            && let Some(it) = self.queue.iter_mut().find(|i| i.id == id)
        {
            it.details = !it.details;
        }
        if cancel_all {
            self.queue_cancel_all();
        }
        if clear {
            self.queue_clear_finished();
        }
        let _ = Req::History;
    }

    /// Files dropped on the window: onto a printer's row they go to that
    /// printer, anywhere else to the selected one.
    pub fn os_drop(&mut self, ctx: &egui::Context) {
        let dropped: Vec<PathBuf> = ctx.input(|i| {
            i.raw.dropped_files.iter().map(|f| f.path().to_path_buf()).filter(|p| !p.as_os_str().is_empty()).collect()
        });
        if dropped.is_empty() {
            return;
        }
        let pos = ctx.input(|i| i.pointer.hover_pos().or(i.pointer.latest_pos()));
        let target =
            pos.and_then(|pos| self.printer_rects.iter().find(|(_, r)| r.contains(pos)).map(|(n, _)| n.clone()));
        self.drop_paths(dropped, target);
    }
}
