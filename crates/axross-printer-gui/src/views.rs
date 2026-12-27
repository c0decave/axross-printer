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

pub fn state_word(row: &PrinterRow) -> &'static str {
    if row.error.is_some() && row.status.is_none() {
        return "offline";
    }
    match row.state() {
        Some(PrinterState::Idle) => "ready",
        Some(PrinterState::Processing) => "printing",
        Some(PrinterState::Stopped) => "needs attention",
        _ => {
            if row.loading {
                "checking..."
            } else {
                "unknown"
            }
        }
    }
}

pub fn dot(ui: &mut egui::Ui, color: Color32) {
    let (r, _) = ui.allocate_exact_size(vec2(12.0, 12.0), Sense::hover());
    ui.painter().circle_filled(r.center(), 5.0, color);
}

/// A panel with a title, like the cards of the other axross tools.
pub fn card(ui: &mut egui::Ui, title: &str, add: impl FnOnce(&mut egui::Ui)) {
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
        r.on_hover_text(if allow_plain {
            "Unencrypted: everything printed to this printer can be read on the network."
        } else {
            "Unencrypted ipp://"
        });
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
            s.level.map(|l| format!("{l}%")).unwrap_or_else(|| "level unknown".into())
        ));
        let t = s.level.map(|l| format!("{l:>3}%")).unwrap_or_else(|| "  ?".into());
        ui.label(RichText::new(t).monospace().color(if s.low { p.bad } else { p.muted }));
        if s.low {
            ui.label(RichText::new("low").small().color(p.bad));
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
        ui.horizontal(|ui| {
            ui.label(RichText::new("axross-printer").strong().color(p.ink));
            ui.label(RichText::new("direct IPP, raw 9100, LPD and USB printing").small().color(p.muted));
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                let mode = if self.dark { "Paper" } else { "Graphite" };
                if ui.button(mode).clicked() {
                    self.dark = !self.dark;
                    theme::apply(ui.ctx(), self.dark);
                }
                if ui.button("About").clicked() {
                    self.about = true;
                }
                if ui.selectable_label(self.show_settings, "Settings").clicked() {
                    self.show_settings = !self.show_settings;
                }
                if ui.selectable_label(self.show_history, "History").clicked() {
                    self.show_history = !self.show_history;
                }
                if ui.add(egui::Button::new(RichText::new("Add printer").color(p.ink))).clicked() {
                    self.open_add(None);
                }
            });
        });
    }

    pub fn printer_list(&mut self, ui: &mut egui::Ui) {
        let p = *theme::of(ui);
        ui.add_space(4.0);
        ui.label(RichText::new("PRINTERS").small().color(p.muted).strong());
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
                    ui.label(RichText::new("No printers yet.").color(p.muted));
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
            ui.label(RichText::new("ON THIS NETWORK").small().color(p.muted).strong());
            if self.scanning {
                ui.spinner();
            }
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                if ui.add_enabled(!self.scanning, egui::Button::new("Scan")).clicked() {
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
                                    format!("{} - global IPv6 address, check it is yours", best)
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
                        if ui.small_button("Add").clicked() {
                            add = Some(best.to_string());
                        }
                        transport_chip(ui, best.scheme, false);
                    });
                });
            }
            if !any && !self.scanning {
                ui.label(
                    RichText::new(self.scan_note.clone().unwrap_or_else(|| "Nothing new found.".into()))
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
                    ui.label(RichText::new(format!("{} \u{2013} switch?", s.headline())).color(p.ink).strong());
                    ui.label(
                        RichText::new(format!(
                            "{}  (the same printer, shown by {}). {}The printer keeps its earlier address as a fallback.",
                            s.target,
                            if s.proof.is_empty() { "its answers" } else { &s.proof },
                            if s.needs_trust { "Its certificate has to be confirmed first. " } else { "" }
                        ))
                        .small()
                        .color(p.muted),
                    );
                    ui.horizontal(|ui| {
                        if ui.add(egui::Button::new(RichText::new("Switch").color(p.accent_ink).strong()).fill(p.accent)).clicked() {
                            self.send(Req::Switch {
                                printer: name.to_string(),
                                target: s.target.clone(),
                                trust: Trust::default(),
                            });
                        }
                        if ui.button("Not now").clicked() {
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
                        if ui.button("Never for this printer").clicked() {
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
                ui.label(
                    RichText::new(format!("Before the switch this printer used {}.", f.uri)).small().color(p.muted),
                );
                if ui.small_button("Switch back").clicked() {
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
                ui.label(RichText::new("No printer selected").heading().color(p.ink));
                ui.label(RichText::new("Add a printer from the network, by its address, or over USB.").color(p.muted));
                ui.add_space(12.0);
                if ui
                    .add(egui::Button::new(RichText::new("Add printer").color(p.accent_ink).strong()).fill(p.accent))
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
        ui.horizontal(|ui| {
            let print = egui::Button::new(RichText::new("Print...").color(p.accent_ink).strong()).fill(p.accent);
            if ui.add(print).clicked() {
                self.open_print(None);
            }
            if ui.add_enabled(!loading, egui::Button::new("Refresh")).clicked() {
                self.refresh(&name);
            }
            if ui
                .add_enabled(is_ipp, egui::Button::new("Identify"))
                .on_hover_text("beep and flash the printer (IPP Identify-Printer)")
                .clicked()
            {
                self.send(Req::Identify { printer: name.clone(), trust: Trust::default() });
            }
            // this printer's own choice about files that could go out as they are
            let mut as_is = saved_printer.as_is;
            egui::ComboBox::from_id_salt("printer-as-is")
                .selected_text(match as_is {
                    None => "files: as the setting says",
                    Some(true) => "files: as they are",
                    Some(false) => "files: converted",
                })
                .show_ui(ui, |ui| {
                    ui.selectable_value(&mut as_is, None, "as the setting says");
                    ui.selectable_value(&mut as_is, Some(true), "send files as they are when possible");
                    ui.selectable_value(&mut as_is, Some(false), "always convert");
                })
                .response
                .on_hover_text(
                    "Send a file as it is, without rendering it here, whenever this printer takes its format",
                );
            if as_is != saved_printer.as_is {
                let mut s = saved_printer.clone();
                s.as_is = as_is;
                self.send(Req::Save(Box::new(s)));
            }
            // "do not probe": this printer gets no traffic to look for other protocols
            let mut look = !saved_printer.no_probe && !saved_printer.upgrade_never;
            if ui
                .checkbox(&mut look, "look for better protocols")
                .on_hover_text(
                    "After a successful connection the tool checks, in the background and at most once a day, whether the same printer also speaks IPPS or another protocol that suits it better. Off: no traffic for this.",
                )
                .changed()
            {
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
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                if self.confirm_remove.as_deref() == Some(name.as_str()) {
                    if ui.button(RichText::new(format!("Really remove {name}?")).color(p.bad)).clicked() {
                        self.send(Req::Remove(name.clone()));
                        self.confirm_remove = None;
                    }
                    if ui.button("Keep it").clicked() {
                        self.confirm_remove = None;
                    }
                } else if ui.button("Remove").clicked() {
                    self.confirm_remove = Some(name.clone());
                }
            });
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
                        ui.label(RichText::new(format!("This printer cannot be reached: {e}")).color(p.ink));
                    });
                ui.add_space(8.0);
            }
            if let Some(st) = &status {
                card(ui, "Status", |ui| {
                    egui::Grid::new("status").num_columns(2).spacing([16.0, 2.0]).show(ui, |ui| {
                        ui.label(RichText::new("state").color(p.muted));
                        ui.horizontal(|ui| {
                            ui.label(
                                RichText::new(match st.state {
                                    PrinterState::Idle => "idle",
                                    PrinterState::Processing => "printing",
                                    PrinterState::Stopped => "stopped",
                                    PrinterState::Unknown => "unknown",
                                })
                                .monospace()
                                .color(p.cool),
                            );
                            ui.label(RichText::new(format!("(from {})", st.sources.join(", "))).small().color(p.muted));
                        });
                        ui.end_row();
                        if !st.reasons.is_empty() && st.reasons != ["none"] {
                            ui.label(RichText::new("reasons").color(p.muted));
                            ui.label(RichText::new(st.reasons.join(", ")).monospace().color(p.cool));
                            ui.end_row();
                        }
                        if !st.message.is_empty() {
                            ui.label(RichText::new("message").color(p.muted));
                            ui.label(RichText::new(&st.message).color(p.ink2));
                            ui.end_row();
                        }
                        if let Some(n) = st.page_count {
                            ui.label(RichText::new("printed").color(p.muted));
                            ui.label(RichText::new(format!("{n} pages")).monospace().color(p.cool));
                            ui.end_row();
                        }
                    });
                });
                ui.add_space(8.0);
                if !st.supplies.is_empty() {
                    card(ui, "Supplies", |ui| {
                        for s in &st.supplies {
                            supply_bar(ui, s);
                        }
                    });
                    ui.add_space(8.0);
                }
            }
            if let Some(c) = &caps {
                card(ui, "Paper and formats", |ui| {
                    egui::Grid::new("caps").num_columns(2).spacing([16.0, 2.0]).show(ui, |ui| {
                        if !c.media_ready.is_empty() {
                            ui.label(RichText::new("loaded").color(p.muted));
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
                            ui.label(RichText::new("sides").color(p.muted));
                            ui.label(RichText::new(c.sides.join(", ")).monospace().color(p.cool));
                            ui.end_row();
                        }
                        ui.label(RichText::new("takes").color(p.muted));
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
                card(ui, "Speaks", |ui| {
                    ui.horizontal_wrapped(|ui| {
                        for (l, src) in &langs {
                            theme::chip(ui, &format!("{} ({src})", l.name()), p.cool, p.cool_soft);
                        }
                    });
                });
                ui.add_space(8.0);
            }
            if is_ipp {
                card(ui, "Queue", |ui| {
                    if jobs.is_empty() {
                        ui.label(RichText::new("No jobs on the printer.").color(p.muted));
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
                                    ui.label(RichText::new(j.state.name()).monospace().color(c));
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
                                    if !j.state.is_final() && ui.small_button("Cancel").clicked() {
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
                card(ui, "Jobs", |ui| {
                    ui.label(
                        RichText::new("Raw, LPD and USB printers keep no job list. Jobs you sent are under History.")
                            .color(p.muted),
                    );
                });
            }
        });
    }

    pub fn history_panel(&mut self, ui: &mut egui::Ui) {
        let p = *theme::of(ui);
        ui.horizontal(|ui| {
            ui.label(RichText::new("HISTORY").small().color(p.muted).strong());
            ui.label(RichText::new("names and printers only, never the content").small().color(p.muted));
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                if ui.small_button("Clear").clicked() {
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
                            RichText::new(format!("{} p, {}", e.pages, e.result))
                                .small()
                                .color(if e.result == "sent" { p.ok } else { p.bad }),
                        );
                        ui.add(egui::Label::new(RichText::new(&e.name).color(p.ink2)).truncate());
                    });
                });
            }
            if self.history.is_empty() {
                ui.label(RichText::new("No jobs yet.").color(p.muted));
            }
        });
    }
}
