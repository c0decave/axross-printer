//! What the window shows: the printer list, the selected printer's status,
//! supplies and queue. The Hallmark "Console" look (theme.rs): amber is you
//! (the selection, the Print button, your jobs), cool blue is the instrument
//! (what the printer reports); the font for a person is proportional, the
//! font for what the printer reports is monospace.

use crate::app::{App, PrinterRow};
use crate::theme::{self, Palette};
use crate::worker::{Req, Trust};
use axross_printer_core::Scheme;
use axross_printer_core::caps::{JobState, PrinterState, Supply};
use egui::{Color32, CornerRadius, Margin, RichText, Sense, Stroke, vec2};

pub fn state_color(p: &Palette, row: &PrinterRow) -> Color32 {
    if row.error.is_some() && row.status.is_none() {
        return p.bad;
    }
    match row.state() {
        Some(PrinterState::Idle) => p.ok,
        Some(PrinterState::Processing) => p.cool,
        Some(PrinterState::Stopped) => p.bad,
        _ => p.muted,
    }
}

pub fn state_word(row: &PrinterRow) -> String {
    if row.error.is_some() && row.status.is_none() {
        return t!("gui.state.offline");
    }
    match row.state() {
        Some(PrinterState::Idle) => t!("gui.state.ready"),
        Some(PrinterState::Processing) => t!("gui.state.printing"),
        Some(PrinterState::Stopped) => t!("gui.state.attention"),
        _ => {
            if row.loading {
                t!("gui.state.checking")
            } else {
                t!("gui.state.unknown")
            }
        }
    }
}

pub fn dot(ui: &mut egui::Ui, color: Color32) {
    let (r, _) = ui.allocate_exact_size(vec2(12.0, 12.0), Sense::hover());
    ui.painter().circle_filled(r.center(), 5.0, color);
}

/// A panel with a title, like the cards of the other axross tools.
pub fn card(ui: &mut egui::Ui, title: String, add: impl FnOnce(&mut egui::Ui)) {
    let p = *theme::of(ui);
    egui::Frame::new()
        .fill(p.paper2)
        .stroke(Stroke::new(1.0, p.rule))
        .corner_radius(CornerRadius::same(theme::RADIUS_PANEL))
        .inner_margin(Margin::symmetric(16, 12))
        .show(ui, |ui| {
            ui.set_width(ui.available_width());
            ui.spacing_mut().item_spacing.y = 4.0;
            ui.label(RichText::new(title.to_uppercase()).small().color(p.muted).strong());
            add(ui);
        });
}

pub fn transport_chip(ui: &mut egui::Ui, scheme: Scheme, allow_plain: bool) {
    let p = *theme::of(ui);
    let plain = scheme == Scheme::Ipp;
    let (fg, bg) = if plain { (p.accent, p.accent_soft) } else { (p.cool, p.cool_soft) };
    let r = theme::chip(ui, scheme.badge(), fg, bg);
    if plain {
        r.on_hover_text(if allow_plain { t!("gui.view.plain_allowed") } else { t!("gui.view.plain_chip") });
    }
}

pub fn supply_bar(ui: &mut egui::Ui, s: &Supply) {
    let p = *theme::of(ui);
    ui.horizontal(|ui| {
        ui.allocate_ui_with_layout(vec2(170.0, 18.0), egui::Layout::left_to_right(egui::Align::Center), |ui| {
            ui.set_min_size(vec2(170.0, 18.0));
            ui.add(egui::Label::new(RichText::new(&s.name).color(p.ink2)).truncate());
        });
        let (r, resp) =
            ui.allocate_exact_size(vec2((ui.available_width() - 70.0).clamp(80.0, 320.0), 12.0), Sense::hover());
        ui.painter().rect_filled(r, 3.0, p.paper3);
        ui.painter().rect_stroke(r, 3.0, Stroke::new(1.0, p.rule), egui::StrokeKind::Inside);
        if let Some(l) = s.level {
            let c = s.color.as_deref().and_then(parse_hex).map(|c| contrast_for(&p, c)).unwrap_or(p.cool);
            let w = (r.width() * l as f32 / 100.0).max(2.0);
            ui.painter().rect_filled(egui::Rect::from_min_size(r.min, vec2(w, r.height())), 3.0, c);
        }
        resp.on_hover_text(format!(
            "{} {}",
            s.kind,
            s.level.map(|l| format!("{l}%")).unwrap_or_else(|| t!("gui.view.level_unknown"))
        ));
        let t = s.level.map(|l| format!("{l:>3}%")).unwrap_or_else(|| "  ?".into());
        ui.label(RichText::new(t).monospace().color(if s.low { p.bad } else { p.muted }));
        if s.low {
            ui.label(RichText::new(t!("gui.view.low")).small().color(p.bad));
        }
    });
}

fn parse_hex(s: &str) -> Option<Color32> {
    let b = s.strip_prefix('#')?;
    let v = u32::from_str_radix(b, 16).ok()?;
    Some(Color32::from_rgb((v >> 16) as u8, (v >> 8) as u8, v as u8))
}

/// The printer's marker colour, nudged so it is visible on the palette's ground
/// (black toner on a graphite background would vanish).
pub fn contrast_for(p: &Palette, c: Color32) -> Color32 {
    let lum = |c: Color32| 0.2126 * c.r() as f32 + 0.7152 * c.g() as f32 + 0.0722 * c.b() as f32;
    let ground = lum(p.paper3);
    let mut c = c;
    for _ in 0..6 {
        if (lum(c) - ground).abs() >= 70.0 {
            break;
        }
        // away from the ground
        let up = ground < 128.0;
        let f = |v: u8| if up { v.saturating_add(40) } else { v.saturating_sub(40) };
        c = Color32::from_rgb(f(c.r()), f(c.g()), f(c.b()));
    }
    c
}

impl App {
    pub fn top_bar(&mut self, ui: &mut egui::Ui) {
        let p = *theme::of(ui);
        let mut quit = false;
        ui.horizontal(|ui| {
            ui.label(RichText::new("axross-printer").strong().color(p.ink));
            ui.label(RichText::new(t!("gui.view.tagline")).small().color(p.muted));
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                // (Quit: the window's close, as its button - the question first while jobs are not finished)
                let keys = ui.ctx().format_shortcut(&crate::quit::QUIT);
                if ui.button(t!("gui.view.quit")).on_hover_text(t!("gui.view.quit_tip", keys = keys)).clicked() {
                    quit = true;
                }
                let mode = if self.dark { t!("gui.view.theme_paper") } else { t!("gui.view.theme_graphite") };
                if ui.button(mode).clicked() {
                    self.dark = !self.dark;
                    theme::apply(ui.ctx(), self.dark);
                }
                if ui.button(t!("gui.view.about")).clicked() {
                    self.about = true;
                }
                if ui.selectable_label(self.show_settings, t!("gui.view.settings")).clicked() {
                    self.show_settings = !self.show_settings;
                }
                if ui.selectable_label(self.show_history, t!("gui.view.history")).clicked() {
                    self.show_history = !self.show_history;
                }
                if ui.add(egui::Button::new(RichText::new(t!("gui.view.add_printer")).color(p.ink))).clicked() {
                    self.open_add(None);
                }
            });
        });
        if quit {
            self.request_quit(&ui.ctx().clone());
        }
    }

    pub fn printer_list(&mut self, ui: &mut egui::Ui) {
        let p = *theme::of(ui);
        ui.add_space(4.0);
        ui.label(RichText::new(t!("gui.view.section_printers")).small().color(p.muted).strong());
        ui.add_space(4.0);
        let mut select: Option<String> = None;
        // files dropped on a printer: from the file manager (hover) or from the browser (drag)
        let mut rects: Vec<(String, egui::Rect)> = Vec::new();
        let mut dropped: Option<(String, Vec<std::path::PathBuf>)> = None;
        let os_hover = ui.ctx().input(|i| !i.raw.hovered_files.is_empty());
        let pointer = ui.ctx().pointer_latest_pos();
        egui::ScrollArea::vertical().id_salt("printers").max_height((ui.available_height() - 210.0).max(120.0)).show(
            ui,
            |ui| {
                if self.printers.is_empty() {
                    ui.label(RichText::new(t!("gui.view.no_printers")).color(p.muted));
                }
                // (a selectable label would take the click that selects the row)
                ui.style_mut().interaction.selectable_labels = false;
                for row in &self.printers {
                    let selected = self.selected.as_deref() == Some(row.saved.name.as_str());
                    let (rect, resp) = ui.allocate_exact_size(vec2(ui.available_width(), 52.0), Sense::click());
                    let bg = if selected {
                        p.accent_soft
                    } else if resp.hovered() {
                        p.paper2
                    } else {
                        Color32::TRANSPARENT
                    };
                    ui.painter().rect_filled(rect, CornerRadius::same(theme::RADIUS_CONTROL), bg);
                    rects.push((row.saved.name.clone(), rect));
                    let target = (os_hover && pointer.is_some_and(|pos| rect.contains(pos)))
                        || resp.dnd_hover_payload::<crate::files::FilesDrag>().is_some();
                    if target {
                        ui.painter().rect_stroke(
                            rect,
                            CornerRadius::same(theme::RADIUS_CONTROL),
                            Stroke::new(2.0, p.accent),
                            egui::StrokeKind::Inside,
                        );
                    }
                    if let Some(d) = resp.dnd_release_payload::<crate::files::FilesDrag>() {
                        dropped = Some((row.saved.name.clone(), d.0.clone()));
                    }
                    if selected {
                        ui.painter().rect_filled(
                            egui::Rect::from_min_size(rect.min + vec2(0.0, 6.0), vec2(3.0, rect.height() - 12.0)),
                            2.0,
                            p.accent,
                        );
                    }
                    let mut inner = ui.new_child(
                        egui::UiBuilder::new()
                            .max_rect(rect.shrink2(vec2(12.0, 6.0)))
                            .layout(egui::Layout::left_to_right(egui::Align::Center)),
                    );
                    dot(&mut inner, state_color(&p, row));
                    inner.vertical(|ui| {
                        ui.spacing_mut().item_spacing.y = 1.0;
                        ui.label(RichText::new(&row.saved.name).color(p.ink).strong());
                        let sub = row
                            .info
                            .as_ref()
                            .map(|i| i.caps.make_model.clone())
                            .filter(|m| !m.is_empty())
                            .unwrap_or_else(|| row.saved.uri.clone());
                        ui.add(
                            egui::Label::new(
                                RichText::new(format!("{}  {}", state_word(row), sub)).small().color(p.muted),
                            )
                            .truncate(),
                        );
                    });
                    inner.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                        transport_chip(ui, row.scheme(), row.saved.allow_plain_ipp);
                    });
                    if resp.clicked() {
                        select = Some(row.saved.name.clone());
                    }
                    ui.add_space(2.0);
                }
            },
        );
        ui.add_space(8.0);
        ui.separator();
        ui.horizontal(|ui| {
            ui.label(RichText::new(t!("gui.view.section_network")).small().color(p.muted).strong());
            if self.scanning {
                ui.spinner();
            }
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                if ui.add_enabled(!self.scanning, egui::Button::new(t!("gui.view.scan"))).clicked() {
                    self.start_scan();
                }
            });
        });
        let known: Vec<String> = self.printers.iter().map(|r| r.saved.uri.clone()).collect();
        let mut add: Option<String> = None;
        egui::ScrollArea::vertical().id_salt("found").max_height(130.0).show(ui, |ui| {
            let mut any = false;
            for d in &self.discovered {
                let Some(best) = d.uris.first() else { continue };
                if d.uris.iter().any(|u| known.contains(&u.to_string())) {
                    continue;
                }
                any = true;
                ui.horizontal(|ui| {
                    ui.vertical(|ui| {
                        ui.spacing_mut().item_spacing.y = 0.0;
                        ui.add(egui::Label::new(RichText::new(&d.name).color(p.ink2)).truncate());
                        ui.add(
                            egui::Label::new(
                                RichText::new(if d.off_network {
                                    t!("gui.view.found_ipv6", addr = best.to_string())
                                } else if d.make_model.is_empty() {
                                    best.to_string()
                                } else {
                                    d.make_model.clone()
                                })
                                .small()
                                .color(p.muted),
                            )
                            .truncate(),
                        );
                    });
                    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                        if ui.small_button(t!("gui.view.add")).clicked() {
                            add = Some(best.to_string());
                        }
                        transport_chip(ui, best.scheme, false);
                    });
                });
            }
            if !any && !self.scanning {
                ui.label(
                    RichText::new(self.scan_note.clone().unwrap_or_else(|| t!("gui.view.nothing_new")))
                        .small()
                        .color(p.muted),
                );
            }
        });
        self.printer_rects = rects;
        if let Some((printer, paths)) = dropped {
            self.drop_paths(paths, Some(printer));
        }
        if let Some(n) = select {
            self.selected = Some(n.clone());
            if self.row(&n).is_some_and(|r| r.info.is_none() && !r.loading) {
                self.refresh(&n);
            }
        }
        if let Some(a) = add {
            self.open_add(Some(a.clone()));
            self.probe(a);
        }
    }

    /// "This printer also speaks IPPS (encrypted, ...) - switch?": a notice on
    /// the printer, never a dialog. Switch keeps the old profile as the
    /// fallback; Not now hides this one for a week; Never stops it for this printer.
    fn upgrade_banner(
        &mut self,
        ui: &mut egui::Ui,
        name: &str,
        advice: Option<&axross_printer_engine::upgrade::Advice>,
        fallback: Option<&axross_printer_core::SavedPrinter>,
    ) {
        use crate::worker::UpgradeChoice;
        let p = *theme::of(ui);
        if let Some(s) = advice.and_then(|a| a.suggestion.as_ref()) {
            egui::Frame::new()
                .fill(p.cool_soft)
                .stroke(Stroke::new(1.0, p.cool))
                .corner_radius(CornerRadius::same(theme::RADIUS_CONTROL))
                .inner_margin(Margin::symmetric(12, 8))
                .show(ui, |ui| {
                    ui.set_width(ui.available_width());
                    ui.label(RichText::new(t!("gui.view.switch_q", headline = s.headline())).color(p.ink).strong());
                    ui.label(
                        RichText::new(t!(
                            "gui.view.switch_detail",
                            target = s.target.as_str(),
                            proof = if s.proof.is_empty() { t!("upgrade.its_answers") } else { s.proof.clone() },
                            trust =
                                if s.needs_trust { format!("{} ", t!("gui.view.needs_trust")) } else { String::new() }
                        ))
                        .small()
                        .color(p.muted),
                    );
                    ui.horizontal(|ui| {
                        if ui
                            .add(
                                egui::Button::new(RichText::new(t!("gui.view.switch")).color(p.accent_ink).strong())
                                    .fill(p.accent),
                            )
                            .clicked()
                        {
                            self.send(Req::Switch {
                                printer: name.to_string(),
                                target: s.target.clone(),
                                trust: Trust::default(),
                            });
                        }
                        if ui.button(t!("gui.view.not_now")).clicked() {
                            self.send(Req::UpgradeChoice {
                                printer: name.to_string(),
                                choice: UpgradeChoice::NotNow(s.target.clone()),
                            });
                            if let Some(r) = self.row_mut(name)
                                && let Some(a) = r.advice.as_mut()
                            {
                                a.suggestion = None;
                            }
                        }
                        if ui.button(t!("gui.view.never")).clicked() {
                            self.send(Req::UpgradeChoice { printer: name.to_string(), choice: UpgradeChoice::Never });
                            if let Some(r) = self.row_mut(name) {
                                r.advice = None;
                                r.saved.upgrade_never = true;
                            }
                        }
                    });
                });
            ui.add_space(8.0);
        }
        if let Some(a) = advice {
            for n in a.notes.iter().take(3) {
                ui.label(RichText::new(n).small().color(p.muted));
            }
        }
        if let Some(f) = fallback {
            ui.horizontal(|ui| {
                ui.label(RichText::new(t!("gui.view.before_switch", uri = f.uri.as_str())).small().color(p.muted));
                if ui.small_button(t!("gui.view.switch_back")).clicked() {
                    self.send(Req::UpgradeChoice { printer: name.to_string(), choice: UpgradeChoice::Revert });
                    if let Some(r) = self.row_mut(name) {
                        r.advice = None;
                        r.info = None;
                    }
                }
            });
            ui.add_space(6.0);
        }
    }

    pub fn detail(&mut self, ui: &mut egui::Ui) {
        let p = *theme::of(ui);
        let Some(row) = self.selected_row() else {
            ui.add_space(80.0);
            ui.vertical_centered(|ui| {
                ui.label(RichText::new(t!("gui.view.no_selected")).heading().color(p.ink));
                ui.label(RichText::new(t!("gui.view.add_hint")).color(p.muted));
                ui.add_space(12.0);
                if ui
                    .add(
                        egui::Button::new(RichText::new(t!("gui.view.add_printer")).color(p.accent_ink).strong())
                            .fill(p.accent),
                    )
                    .clicked()
                {
                    self.open_add(None);
                }
            });
            return;
        };
        let name = row.saved.name.clone();
        let uri = row.saved.uri.clone();
        let scheme = row.scheme();
        let plain = row.saved.allow_plain_ipp;
        let loading = row.loading;
        let color = state_color(&p, row);
        let word = state_word(row);
        let status = row.status().cloned();
        let error = row.error.clone();
        let caps = row.caps().cloned();
        let jobs = row.jobs.clone();
        let make = row.info.as_ref().map(|i| i.caps.make_model.clone()).unwrap_or_default();
        let is_ipp = matches!(scheme, Scheme::Ipp | Scheme::Ipps);
        let langs: Vec<_> = row.info.as_ref().map(|i| i.languages.clone()).unwrap_or_default();
        let saved_printer = row.saved.clone();
        let advice = row.advice.clone();

        ui.horizontal(|ui| {
            dot(ui, color);
            ui.label(RichText::new(&name).heading().color(p.ink));
            transport_chip(ui, scheme, plain);
            ui.label(RichText::new(word).color(color));
            if loading {
                ui.spinner();
            }
        });
        ui.horizontal(|ui| {
            ui.label(RichText::new(&uri).monospace().color(p.muted));
            if !make.is_empty() {
                ui.label(RichText::new(format!("  {make}")).color(p.ink2));
            }
        });
        ui.add_space(6.0);
        // (wraps: German and Polish texts are longer than English)
        ui.horizontal_wrapped(|ui| {
            let print =
                egui::Button::new(RichText::new(t!("gui.view.print_dots")).color(p.accent_ink).strong()).fill(p.accent);
            if ui.add(print).clicked() {
                self.open_print(None);
            }
            if ui.add_enabled(!loading, egui::Button::new(t!("gui.view.refresh"))).clicked() {
                self.refresh(&name);
            }
            if ui
                .add_enabled(is_ipp, egui::Button::new(t!("gui.view.identify")))
                .on_hover_text(t!("gui.view.identify_tip"))
                .clicked()
            {
                self.send(Req::Identify { printer: name.clone(), trust: Trust::default() });
            }
            // this printer's own choice about files that could go out as they are
            let mut as_is = saved_printer.as_is;
            egui::ComboBox::from_id_salt("printer-as-is")
                .selected_text(match as_is {
                    None => t!("gui.view.files_setting"),
                    Some(true) => t!("gui.view.files_asis"),
                    Some(false) => t!("gui.view.files_converted"),
                })
                .show_ui(ui, |ui| {
                    ui.selectable_value(&mut as_is, None, t!("gui.view.as_setting"));
                    ui.selectable_value(&mut as_is, Some(true), t!("gui.view.send_asis"));
                    ui.selectable_value(&mut as_is, Some(false), t!("gui.view.always_convert"));
                })
                .response
                .on_hover_text(t!("gui.view.asis_tip"));
            if as_is != saved_printer.as_is {
                let mut s = saved_printer.clone();
                s.as_is = as_is;
                self.send(Req::Save(Box::new(s)));
            }
            // "do not probe": this printer gets no traffic to look for other protocols
            let mut look = !saved_printer.no_probe && !saved_printer.upgrade_never;
            if ui.checkbox(&mut look, t!("gui.view.look_better")).on_hover_text(t!("gui.view.look_tip")).changed() {
                let mut s = saved_printer.clone();
                s.no_probe = !look;
                s.upgrade_never = false;
                if look {
                    // (asked again at once)
                    if let Some(r) = self.row_mut(&name) {
                        r.upgrade_asked = None;
                    }
                }
                self.send(Req::Save(Box::new(s)));
            }
            ui.add_space(12.0);
            if self.confirm_remove.as_deref() == Some(name.as_str()) {
                if ui.button(RichText::new(t!("gui.view.really_remove", name = name.as_str())).color(p.bad)).clicked() {
                    self.send(Req::Remove(name.clone()));
                    self.confirm_remove = None;
                }
                if ui.button(t!("gui.view.keep")).clicked() {
                    self.confirm_remove = None;
                }
            } else if ui.button(t!("gui.view.remove")).clicked() {
                self.confirm_remove = Some(name.clone());
            }
        });
        ui.add_space(8.0);
        self.upgrade_banner(ui, &name, advice.as_ref(), saved_printer.fallback.as_deref());
        egui::ScrollArea::vertical().id_salt("detail").auto_shrink([false, false]).show(ui, |ui| {
            if let Some(e) = &error
                && status.is_none()
            {
                egui::Frame::new()
                    .fill(p.bad_soft)
                    .stroke(Stroke::new(1.0, p.bad))
                    .corner_radius(CornerRadius::same(theme::RADIUS_CONTROL))
                    .inner_margin(Margin::symmetric(12, 8))
                    .show(ui, |ui| {
                        ui.label(RichText::new(t!("gui.view.unreachable", error = e.to_string())).color(p.ink));
                    });
                ui.add_space(8.0);
            }
            if let Some(st) = &status {
                card(ui, t!("gui.view.card_status"), |ui| {
                    egui::Grid::new("status").num_columns(2).spacing([16.0, 2.0]).show(ui, |ui| {
                        ui.label(RichText::new(t!("gui.view.f_state")).color(p.muted));
                        ui.horizontal(|ui| {
                            ui.label(RichText::new(st.state.label()).monospace().color(p.cool));
                            ui.label(
                                RichText::new(t!("gui.view.from_sources", sources = st.sources.join(", ")))
                                    .small()
                                    .color(p.muted),
                            );
                        });
                        ui.end_row();
                        if !st.reasons.is_empty() && st.reasons != ["none"] {
                            ui.label(RichText::new(t!("gui.view.f_reasons")).color(p.muted));
                            ui.label(
                                RichText::new(
                                    st.reasons
                                        .iter()
                                        .map(|r| match axross_printer_core::caps::reason_description(r) {
                                            Some(d) => format!("{r} ({d})"),
                                            None => r.clone(),
                                        })
                                        .collect::<Vec<_>>()
                                        .join(", "),
                                )
                                .monospace()
                                .color(p.cool),
                            );
                            ui.end_row();
                        }
                        if !st.message.is_empty() {
                            ui.label(RichText::new(t!("gui.view.f_message")).color(p.muted));
                            ui.label(RichText::new(&st.message).color(p.ink2));
                            ui.end_row();
                        }
                        if let Some(n) = st.page_count {
                            ui.label(RichText::new(t!("gui.view.f_printed")).color(p.muted));
                            ui.label(RichText::new(t!("gui.view.pages_n", count = n)).monospace().color(p.cool));
                            ui.end_row();
                        }
                    });
                });
                ui.add_space(8.0);
                if !st.supplies.is_empty() {
                    card(ui, t!("gui.view.card_supplies"), |ui| {
                        for s in &st.supplies {
                            supply_bar(ui, s);
                        }
                    });
                    ui.add_space(8.0);
                }
            }
            if let Some(c) = &caps {
                card(ui, t!("gui.view.card_paper"), |ui| {
                    egui::Grid::new("caps").num_columns(2).spacing([16.0, 2.0]).show(ui, |ui| {
                        if !c.media_ready.is_empty() {
                            ui.label(RichText::new(t!("gui.view.f_loaded")).color(p.muted));
                            ui.label(
                                RichText::new(
                                    c.media_ready
                                        .iter()
                                        .map(|m| crate::dialogs::media_label(m))
                                        .collect::<Vec<_>>()
                                        .join(", "),
                                )
                                .color(p.ink2),
                            );
                            ui.end_row();
                        }
                        if !c.sides.is_empty() {
                            ui.label(RichText::new(t!("gui.view.f_sides")).color(p.muted));
                            ui.label(RichText::new(c.sides.join(", ")).monospace().color(p.cool));
                            ui.end_row();
                        }
                        ui.label(RichText::new(t!("gui.view.f_takes")).color(p.muted));
                        ui.horizontal_wrapped(|ui| {
                            for l in c.languages() {
                                theme::chip(ui, l.name(), p.cool, p.cool_soft);
                            }
                        });
                        ui.end_row();
                    });
                });
                ui.add_space(8.0);
            } else if !langs.is_empty() {
                card(ui, t!("gui.view.card_speaks"), |ui| {
                    ui.horizontal_wrapped(|ui| {
                        for (l, src) in &langs {
                            theme::chip(ui, format!("{} ({src})", l.name()), p.cool, p.cool_soft);
                        }
                    });
                });
                ui.add_space(8.0);
            }
            if is_ipp {
                card(ui, t!("gui.view.card_queue"), |ui| {
                    if jobs.is_empty() {
                        ui.label(RichText::new(t!("gui.view.no_printer_jobs")).color(p.muted));
                    }
                    for j in &jobs {
                        ui.horizontal(|ui| {
                            let name_w = (ui.available_width() - 40.0 - 100.0 - 150.0 - 40.0).max(80.0);
                            ui.allocate_ui_with_layout(
                                vec2(40.0, 18.0),
                                egui::Layout::right_to_left(egui::Align::Center),
                                |ui| {
                                    ui.set_min_width(40.0);
                                    ui.label(RichText::new(j.id.to_string()).monospace().color(p.muted));
                                },
                            );
                            let c = match j.state {
                                JobState::Processing => p.cool,
                                JobState::Completed => p.ok,
                                JobState::Aborted | JobState::Canceled => p.bad,
                                _ => p.ink2,
                            };
                            ui.allocate_ui_with_layout(
                                vec2(100.0, 18.0),
                                egui::Layout::left_to_right(egui::Align::Center),
                                |ui| {
                                    ui.set_min_width(100.0);
                                    ui.label(RichText::new(j.state.label()).monospace().color(c));
                                },
                            );
                            ui.allocate_ui_with_layout(
                                vec2(name_w, 18.0),
                                egui::Layout::left_to_right(egui::Align::Center),
                                |ui| {
                                    ui.set_min_width(name_w);
                                    ui.add(egui::Label::new(RichText::new(&j.name).color(p.ink)).truncate());
                                },
                            );
                            ui.allocate_ui_with_layout(
                                vec2(150.0, 18.0),
                                egui::Layout::right_to_left(egui::Align::Center),
                                |ui| {
                                    ui.set_min_width(150.0);
                                    if !j.state.is_final() && ui.small_button(t!("gui.button.cancel")).clicked() {
                                        self.send(Req::CancelPrinterJob {
                                            printer: name.clone(),
                                            id: j.id,
                                            trust: Trust::default(),
                                        });
                                    }
                                    ui.label(RichText::new(&j.user).small().color(p.muted));
                                },
                            );
                        });
                    }
                });
            } else {
                card(ui, t!("gui.view.card_jobs"), |ui| {
                    ui.label(RichText::new(t!("gui.view.no_joblist")).color(p.muted));
                });
            }
        });
    }

    pub fn history_panel(&mut self, ui: &mut egui::Ui) {
        let p = *theme::of(ui);
        ui.horizontal(|ui| {
            ui.label(RichText::new(t!("gui.view.section_history")).small().color(p.muted).strong());
            ui.label(RichText::new(t!("gui.view.history_note")).small().color(p.muted));
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                if ui.small_button(t!("gui.view.clear")).clicked() {
                    self.send(Req::ClearHistory);
                }
            });
        });
        egui::ScrollArea::vertical().id_salt("history").max_height(150.0).show(ui, |ui| {
            for e in self.history.iter().rev().take(60) {
                ui.horizontal(|ui| {
                    ui.label(RichText::new(format!("{:<14}", e.printer)).monospace().color(p.cool));
                    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                        ui.label(
                            RichText::new(t!(
                                "gui.view.history_row",
                                pages = e.pages,
                                result = if e.result == "sent" { t!("history.sent") } else { e.result.clone() }
                            ))
                            .small()
                            .color(if e.result == "sent" { p.ok } else { p.bad }),
                        );
                        ui.add(egui::Label::new(RichText::new(&e.name).color(p.ink2)).truncate());
                    });
                });
            }
            if self.history.is_empty() {
                ui.label(RichText::new(t!("gui.view.no_jobs_yet")).color(p.muted));
            }
        });
    }
}
