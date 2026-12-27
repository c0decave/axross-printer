//! The dialogs: print (with the page preview), add a printer, the
//! certificate question, the plain-IPP warning and the file browser.

use crate::app::{AddTab, App, Browse};
use crate::theme;
use crate::worker::Req;
use axross_printer_core::job::{Color, Duplex, Orientation, Quality, Scaling};
use axross_printer_core::{Language, Scheme};
use egui::{Color32, CornerRadius, Margin, RichText, Stroke, vec2};

/// A short name for a PWG media keyword.
pub fn media_label(name: &str) -> String {
    let short = |n: &str| -> Option<&'static str> {
        Some(match n {
            "iso_a3_297x420mm" => "A3",
            "iso_a4_210x297mm" => "A4",
            "iso_a5_148x210mm" => "A5",
            "iso_a6_105x148mm" => "A6",
            "iso_b5_176x250mm" => "B5",
            "na_letter_8.5x11in" => "Letter",
            "na_legal_8.5x14in" => "Legal",
            "na_ledger_11x17in" => "Tabloid",
            "na_executive_7.25x10.5in" => "Executive",
            _ => return None,
        })
    };
    match short(name) {
        Some(s) => format!("{s}  ({name})"),
        None => name.to_string(),
    }
}

fn field(ui: &mut egui::Ui, label: &str, add: impl FnOnce(&mut egui::Ui)) {
    let p = *theme::of(ui);
    ui.label(RichText::new(label).color(p.muted));
    add(ui);
    ui.end_row();
}

fn is_printable(name: &str) -> bool {
    let l = name.to_lowercase();
    [".pdf", ".png", ".jpg", ".jpeg", ".txt", ".ps", ".pcl", ".prn", ".pwg", ".urf", ".log", ".md"]
        .iter()
        .any(|e| l.ends_with(e))
}

/// The scanner's warning, not a stop: a line, and a "details" link with the reasons.
pub fn scan_banner(
    ui: &mut egui::Ui,
    p: &theme::Palette,
    w: &[axross_printer_engine::ScanWarning],
    details: &mut bool,
) {
    egui::Frame::new()
        .fill(p.accent_soft)
        .stroke(Stroke::new(1.0, p.accent))
        .corner_radius(CornerRadius::same(theme::RADIUS_CONTROL))
        .inner_margin(Margin::symmetric(10, 6))
        .show(ui, |ui| {
            ui.set_width(ui.available_width());
            ui.horizontal_wrapped(|ui| {
                let n = w.len();
                let control = w.iter().any(|x| x.control);
                ui.label(
                    RichText::new(if control {
                        "Warning: this file contains commands that control the printer. It is sent anyway."
                    } else {
                        "Warning: the printer will run code from this file that cannot be checked. It is sent anyway."
                    })
                    .color(p.ink),
                );
                if ui.link(if *details { "hide details" } else { "details" }).clicked() {
                    *details = !*details;
                }
                let _ = n;
            });
            if *details {
                for x in w {
                    for r in &x.reasons {
                        ui.label(RichText::new(format!("•  {r}")).small().monospace().color(p.ink2));
                    }
                    if x.more > 0 {
                        ui.label(RichText::new(format!("and {} more", x.more)).small().color(p.muted));
                    }
                }
                ui.label(
                    RichText::new("A heuristic, not a verdict: many drivers write files like this (docs/SCANNER.md).")
                        .small()
                        .color(p.muted),
                );
            }
        });
}

/// The notices of the bundled fonts (also LICENSE-FONTS.txt at the root of the repository).
pub const FONT_LICENSES: &str = include_str!("../LICENSE-FONTS.txt");

impl App {
    pub fn dialogs(&mut self, ctx: &egui::Context) {
        // files dropped from the file manager: onto a printer, or onto the window
        self.os_drop(ctx);
        self.files_dialogs(ctx);
        if self.print.is_some() {
            self.print_dialog(ctx);
        }
        if self.add.is_some() {
            self.add_dialog(ctx);
        }
        if self.dynamic.is_some() {
            self.dynamic_dialog(ctx);
        }
        if self.trust.is_some() {
            self.trust_dialog(ctx);
        }
        if self.about {
            self.about_dialog(ctx);
        }
        if self.show_settings {
            self.settings_dialog(ctx);
        }
        self.toast_ui(ctx);
    }

    /// The About window: version, licence, and the notices the bundled fonts
    /// (egui's defaults: OFL 1.1, Ubuntu Font Licence, MIT) require.
    fn about_dialog(&mut self, ctx: &egui::Context) {
        let p = if self.dark { theme::DARK } else { theme::LIGHT };
        let mut open = true;
        egui::Window::new("About axross-printer")
            .collapsible(false)
            .resizable(true)
            .open(&mut open)
            .anchor(egui::Align2::CENTER_CENTER, vec2(0.0, 0.0))
            .default_size(vec2(560.0, 480.0))
            .show(ctx, |ui| {
                ui.label(RichText::new(format!("axross-printer {}", env!("CARGO_PKG_VERSION"))).heading().color(p.ink));
                ui.label(RichText::new("Licensed under the Apache License 2.0.").color(p.ink2));
                ui.add_space(8.0);
                ui.label(RichText::new("Fonts").strong().color(p.ink));
                for line in [
                    "Ubuntu-Light: Copyright 2010, 2011 Canonical Ltd., Ubuntu Font Licence 1.0",
                    "Noto Emoji: Copyright 2013 Google Inc., SIL Open Font License 1.1",
                    "Hack Regular: Copyright 2018 Source Foundry Authors, MIT License (DejaVu: public domain; Bitstream Vera: Copyright 2003 Bitstream Inc.)",
                    "emoji-icon-font: Copyright 2014 John Slegers, MIT License",
                ] {
                    ui.label(RichText::new(line).small().color(p.ink2));
                }
                ui.add_space(6.0);
                egui::CollapsingHeader::new("Full licence texts of the fonts").show(ui, |ui| {
                    egui::ScrollArea::vertical().max_height(260.0).show(ui, |ui| {
                        ui.add(egui::Label::new(RichText::new(FONT_LICENSES).monospace().small().color(p.muted)).wrap());
                    });
                });
            });
        if !open {
            self.about = false;
        }
    }

    /// Settings: what the scanner does with documents that are sent as they are.
    fn settings_dialog(&mut self, ctx: &egui::Context) {
        let p = if self.dark { theme::DARK } else { theme::LIGHT };
        let mut open = true;
        let mut s = self.settings.clone();
        egui::Window::new("Settings")
            .collapsible(false)
            .resizable(false)
            .open(&mut open)
            .anchor(egui::Align2::CENTER_CENTER, vec2(0.0, 0.0))
            .fixed_size(vec2(560.0, 0.0))
            .show(ctx, |ui| {
                if let Some(w) = &self.settings_warning {
                    ui.label(RichText::new(w.as_str()).color(p.bad));
                    ui.add_space(6.0);
                }
                ui.label(RichText::new("DOCUMENTS SENT AS THEY ARE (PostScript, PCL, PDF)").small().color(p.muted).strong());
                ui.add_space(4.0);
                ui.add_enabled(
                    !s.strict_scan,
                    egui::Checkbox::new(
                        &mut s.scan_warnings,
                        "Warn about printer-control commands and code that cannot be checked",
                    ),
                );
                ui.label(
                    RichText::new(
                        "On by default. The file is looked through before it is sent and a warning with the reasons is shown; the file is still sent. Off: the file is not scanned and nothing is shown.",
                    )
                    .small()
                    .color(p.muted),
                );
                ui.add_space(8.0);
                ui.checkbox(&mut s.strict_scan, "Refuse files with printer-control commands (strict mode)");
                ui.label(
                    RichText::new(
                        "Off by default. On: a file with named printer-control commands is not sent, and PostScript that runs code that cannot be checked is sent only after you agree for that one file.",
                    )
                    .small()
                    .color(p.muted),
                );
                ui.add_space(4.0);
                ui.label(RichText::new("The scan is a heuristic, not a guarantee (docs/SCANNER.md).").small().color(p.muted));
                ui.add_space(10.0);
                ui.label(RichText::new("CONVERSION").small().color(p.muted).strong());
                ui.add_space(4.0);
                ui.checkbox(&mut s.as_is, "Always send files as they are when possible");
                ui.label(
                    RichText::new(
                        "Off by default. On: a file in a format the printer takes (a PDF to a PDF printer, PostScript to a PostScript printer) goes out byte for byte, with no rendering here and no PJL wrapper. A printer can have its own choice (printer page). Other files are converted as usual.",
                    )
                    .small()
                    .color(p.muted),
                );
                ui.add_space(6.0);
                ui.horizontal(|ui| {
                    ui.label("Files sent at the same time in an \"all at once\" batch:");
                    ui.add(egui::DragValue::new(&mut s.parallel_jobs).range(1..=axross_printer_core::Settings::MAX_PARALLEL));
                });
                ui.label(
                    RichText::new(
                        "Each job holds its file in memory and a printer takes only a few jobs at a time; the rest of the batch waits for a free place.",
                    )
                    .small()
                    .color(p.muted),
                );
                ui.add_space(10.0);
                ui.label(RichText::new("PROTOCOLS").small().color(p.muted).strong());
                ui.add_space(4.0);
                ui.checkbox(&mut s.auto_upgrade_ipps, "Automatically switch to IPPS when the same printer offers it");
                ui.label(
                    RichText::new(
                        "Off by default: a better protocol is only suggested on the printer's page. On: a printer proven to be the same device is switched to IPPS by itself (the old address is kept as a fallback). A certificate seen for the first time is still confirmed by you; plain ipp:// is never chosen this way.",
                    )
                    .small()
                    .color(p.muted),
                );
            });
        if s != self.settings {
            self.settings = s.clone();
            // saving replaces the damaged file: the warning is done
            self.settings_warning = None;
            self.send(Req::SaveSettings(s));
        }
        if !open {
            self.show_settings = false;
        }
    }

    fn toast_ui(&mut self, ctx: &egui::Context) {
        let Some((ok, text, _)) = self.toast.clone() else { return };
        let p = if self.dark { theme::DARK } else { theme::LIGHT };
        egui::Area::new(egui::Id::unique("toast"))
            .anchor(egui::Align2::CENTER_BOTTOM, vec2(0.0, -16.0))
            .order(egui::Order::Foreground)
            .show(ctx, |ui| {
                egui::Frame::new()
                    .fill(if ok { p.ok_soft } else { p.bad_soft })
                    .stroke(Stroke::new(1.0, if ok { p.ok } else { p.bad }))
                    .corner_radius(CornerRadius::same(theme::RADIUS_CONTROL))
                    .inner_margin(Margin::symmetric(14, 8))
                    .show(ui, |ui| {
                        ui.horizontal(|ui| {
                            ui.label(RichText::new(&text).color(p.ink));
                            if ui.small_button("x").clicked() {
                                self.toast = None;
                            }
                        });
                    });
            });
    }

    // ------------------------------------------------------------ print

    fn print_dialog(&mut self, ctx: &egui::Context) {
        let p = if self.dark { theme::DARK } else { theme::LIGHT };
        let names: Vec<String> = self.printers.iter().map(|r| r.saved.name.clone()).collect();
        let Some(d) = self.print.as_mut() else { return };
        let caps = self.printers.iter().find(|r| r.saved.name == d.printer).and_then(|r| r.caps().cloned());
        let batch_ipp = self
            .printers
            .iter()
            .find(|r| r.saved.name == d.printer)
            .is_some_and(|r| matches!(r.scheme(), Scheme::Ipp | Scheme::Ipps));
        let busy = d.job.is_some();
        let mut changed = false;
        let mut close = false;
        let mut start = false;
        let mut cancel_job = None;
        let mut browse_open = false;
        let mut page_delta = 0i32;
        egui::Window::new("Print")
            .collapsible(false)
            .resizable(false)
            .anchor(egui::Align2::CENTER_CENTER, vec2(0.0, 0.0))
            .fixed_size(vec2(900.0, 620.0))
            .show(ctx, |ui| {
                ui.horizontal_top(|ui| {
                    ui.allocate_ui_with_layout(vec2(430.0, 560.0), egui::Layout::top_down(egui::Align::Min), |ui| {
                        egui::Grid::new("print-fields").num_columns(2).spacing([14.0, 9.0]).min_col_width(96.0).show(
                            ui,
                            |ui| {
                                field(ui, "File", |ui| {
                                    if let Some(b) = &d.batch {
                                        ui.vertical(|ui| {
                                            ui.label(RichText::new(format!("{} files, one job each", b.len())).color(p.ink));
                                            let names: Vec<String> = b
                                                .iter()
                                                .take(4)
                                                .map(|f| {
                                                    std::path::Path::new(f)
                                                        .file_name()
                                                        .map(|n| n.to_string_lossy().into_owned())
                                                        .unwrap_or_default()
                                                })
                                                .collect();
                                            ui.label(
                                                RichText::new(format!(
                                                    "{}{}",
                                                    names.join(", "),
                                                    if b.len() > 4 { format!(" and {} more", b.len() - 4) } else { String::new() }
                                                ))
                                                .small()
                                                .color(p.muted),
                                            );
                                            ui.label(RichText::new("The plan and the preview show the first file.").small().color(p.muted));
                                        });
                                        return;
                                    }
                                    ui.horizontal(|ui| {
                                        let r = ui.add_enabled(
                                            !busy,
                                            egui::TextEdit::singleline(&mut d.path)
                                                .hint_text("path, or drop a file here")
                                                .desired_width(250.0),
                                        );
                                        if r.changed() {
                                            d.page = 0;
                                            d.need_preview = true;
                                            changed = true;
                                        }
                                        if ui.add_enabled(!busy, egui::Button::new("Browse")).clicked() {
                                            browse_open = true;
                                        }
                                    });
                                });
                                if d.batch.is_some() {
                                    field(ui, "Send", |ui| {
                                        ui.horizontal(|ui| {
                                            ui.add_enabled_ui(!busy, |ui| {
                                                ui.selectable_value(&mut d.parallel, false, "one after the other");
                                                ui.add_enabled_ui(batch_ipp, |ui| {
                                                    ui.selectable_value(&mut d.parallel, true, "all at once")
                                                        .on_disabled_hover_text("Only IPP printers take several jobs at the same time");
                                                });
                                            });
                                        });
                                    });
                                }
                                field(ui, "Printer", |ui| {
                                    egui::ComboBox::from_id_salt("pd-printer")
                                        .selected_text(&d.printer)
                                        .width(250.0)
                                        .show_ui(ui, |ui| {
                                            for n in &names {
                                                if ui.selectable_value(&mut d.printer, n.clone(), n).changed() {
                                                    d.need_preview = true;
                                                    changed = true;
                                                }
                                            }
                                        });
                                });
                                field(ui, "Copies", |ui| {
                                    changed |= ui
                                        .add_enabled(
                                            !busy,
                                            egui::TextEdit::singleline(&mut d.copies_text).desired_width(60.0),
                                        )
                                        .changed();
                                });
                                field(ui, "Two-sided", |ui| {
                                    ui.horizontal(|ui| {
                                        for (v, l) in [
                                            (Duplex::Off, "off"),
                                            (Duplex::Long, "long edge"),
                                            (Duplex::Short, "short edge"),
                                        ] {
                                            changed |= ui
                                                .add_enabled(!busy, egui::Button::selectable(d.opts.duplex == v, l))
                                                .clicked()
                                                .then(|| d.opts.duplex = v)
                                                .is_some();
                                        }
                                    });
                                });
                                field(ui, "Paper", |ui| {
                                    let sel = if d.media.is_empty() {
                                        "printer default".to_string()
                                    } else {
                                        media_label(&d.media)
                                    };
                                    egui::ComboBox::from_id_salt("pd-media").selected_text(sel).width(250.0).show_ui(
                                        ui,
                                        |ui| {
                                            if ui
                                                .selectable_value(&mut d.media, String::new(), "printer default")
                                                .changed()
                                            {
                                                d.need_preview = true;
                                                changed = true;
                                            }
                                            let mut list: Vec<String> =
                                                caps.as_ref().map(|c| c.media.clone()).unwrap_or_default();
                                            if list.is_empty() {
                                                list = vec![
                                                    "iso_a4_210x297mm".into(),
                                                    "na_letter_8.5x11in".into(),
                                                    "na_legal_8.5x14in".into(),
                                                    "iso_a5_148x210mm".into(),
                                                ];
                                            }
                                            for m in list {
                                                if ui
                                                    .selectable_value(&mut d.media, m.clone(), media_label(&m))
                                                    .changed()
                                                {
                                                    d.need_preview = true;
                                                    changed = true;
                                                }
                                            }
                                        },
                                    );
                                });
                                field(ui, "Colour", |ui| {
                                    ui.horizontal(|ui| {
                                        for (v, l) in [
                                            (Color::Auto, "auto"),
                                            (Color::Color, "colour"),
                                            (Color::Gray, "gray"),
                                            (Color::Mono, "black and white"),
                                        ] {
                                            if ui
                                                .add_enabled(!busy, egui::Button::selectable(d.opts.color == v, l))
                                                .clicked()
                                            {
                                                d.opts.color = v;
                                                changed = true;
                                            }
                                        }
                                    });
                                });
                                field(ui, "Quality", |ui| {
                                    ui.horizontal(|ui| {
                                        for (v, l) in [
                                            (Quality::Draft, "draft"),
                                            (Quality::Normal, "normal"),
                                            (Quality::High, "high"),
                                        ] {
                                            if ui
                                                .add_enabled(!busy, egui::Button::selectable(d.opts.quality == v, l))
                                                .clicked()
                                            {
                                                d.opts.quality = v;
                                                changed = true;
                                            }
                                        }
                                    });
                                });
                                field(ui, "Pages", |ui| {
                                    changed |= ui
                                        .add_enabled(
                                            !busy,
                                            egui::TextEdit::singleline(&mut d.pages_text)
                                                .hint_text("all  (like 1-3,7)")
                                                .desired_width(160.0),
                                        )
                                        .changed();
                                    if changed {
                                        d.need_preview = d.need_preview || false;
                                    }
                                });
                                field(ui, "Scaling", |ui| {
                                    ui.horizontal(|ui| {
                                        for (v, l) in [
                                            (Scaling::Fit, "fit"),
                                            (Scaling::Fill, "fill"),
                                            (Scaling::None, "actual size"),
                                        ] {
                                            if ui
                                                .add_enabled(!busy, egui::Button::selectable(d.opts.scaling == v, l))
                                                .clicked()
                                            {
                                                d.opts.scaling = v;
                                                d.need_preview = true;
                                                changed = true;
                                            }
                                        }
                                    });
                                });
                                field(ui, "Orientation", |ui| {
                                    ui.horizontal(|ui| {
                                        for (v, l) in [
                                            (Orientation::Auto, "auto"),
                                            (Orientation::Portrait, "portrait"),
                                            (Orientation::Landscape, "landscape"),
                                        ] {
                                            if ui
                                                .add_enabled(
                                                    !busy,
                                                    egui::Button::selectable(d.opts.orientation == v, l),
                                                )
                                                .clicked()
                                            {
                                                d.opts.orientation = v;
                                                d.need_preview = true;
                                                changed = true;
                                            }
                                        }
                                    });
                                });
                                field(ui, "As it is", |ui| {
                                    ui.vertical(|ui| {
                                        if ui
                                            .add_enabled(
                                                !busy,
                                                egui::Checkbox::new(&mut d.as_is, "Send file as it is (no conversion)"),
                                            )
                                            .changed()
                                        {
                                            changed = true;
                                        }
                                        ui.label(
                                            RichText::new(if d.as_is {
                                                "The file's bytes go out unchanged: nothing is rendered or wrapped here. Options that need rendering are ignored."
                                            } else {
                                                "Off: documents are converted for this printer when it needs it."
                                            })
                                            .small()
                                            .color(p.muted),
                                        );
                                    });
                                });
                            },
                        );
                        ui.add_space(10.0);
                        // what will be sent
                        egui::Frame::new()
                            .fill(p.cool_soft)
                            .corner_radius(CornerRadius::same(theme::RADIUS_CONTROL))
                            .inner_margin(Margin::symmetric(12, 8))
                            .show(ui, |ui| {
                                ui.set_width(ui.available_width());
                                ui.label(RichText::new("WHAT WILL BE SENT").small().color(p.cool).strong());
                                match &d.plan {
                                    Some(Ok(t)) => ui.label(RichText::new(t).monospace().color(p.ink)),
                                    Some(Err(e)) => ui.label(RichText::new(e).color(p.bad)),
                                    None if d.path.trim().is_empty() => {
                                        ui.label(RichText::new("choose a file").color(p.muted))
                                    }
                                    None => ui.label(RichText::new("working it out...").color(p.muted)),
                                };
                            });
                        ui.add_space(8.0);
                        if let Some(f) = d.fraction {
                            ui.add(egui::ProgressBar::new(f).desired_height(10.0).fill(p.accent));
                        }
                        for l in d.progress.iter().rev().take(3).rev() {
                            ui.label(RichText::new(l).small().monospace().color(p.muted));
                        }
                        if !d.scan_warnings.is_empty() {
                            scan_banner(ui, &p, &d.scan_warnings, &mut d.warn_details);
                        }
                        if let Some(e) = &d.error {
                            ui.label(RichText::new(e).color(p.bad));
                        }
                        if let Some(t) = &d.done {
                            ui.label(RichText::new(t).color(p.ok).strong());
                        }
                        ui.add_space(10.0);
                        ui.horizontal(|ui| {
                            let can = !busy
                                && !d.path.trim().is_empty()
                                && d.done.is_none()
                                && !matches!(d.plan, Some(Err(_)));
                            let b = egui::Button::new(
                                RichText::new(if busy {
                                    "Printing...".to_string()
                                } else if let Some(b) = &d.batch {
                                    format!("Print {} files", b.len())
                                } else {
                                    "Print".to_string()
                                })
                                .color(p.accent_ink)
                                .strong(),
                            )
                            .fill(p.accent);
                            if ui.add_enabled(can, b).clicked() {
                                start = true;
                            }
                            if busy {
                                if ui.button("Cancel job").clicked() {
                                    cancel_job = d.job;
                                }
                            } else if ui.button(if d.done.is_some() { "Close" } else { "Cancel" }).clicked() {
                                close = true;
                            }
                        });
                    });
                    ui.separator();
                    // the preview
                    ui.vertical(|ui| {
                        ui.set_width(ui.available_width());
                        ui.horizontal(|ui| {
                            ui.label(RichText::new("PREVIEW").small().color(p.muted).strong());
                            if d.preview_busy {
                                ui.spinner();
                            }
                            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                                if ui.add_enabled(d.page + 1 < d.total, egui::Button::new(">")).clicked() {
                                    page_delta = 1;
                                }
                                ui.label(
                                    RichText::new(format!("{} / {}", d.page + 1, d.total.max(1)))
                                        .monospace()
                                        .color(p.ink2),
                                );
                                if ui.add_enabled(d.page > 0, egui::Button::new("<")).clicked() {
                                    page_delta = -1;
                                }
                            });
                        });
                        let avail = vec2(ui.available_width(), 520.0);
                        let (rect, _) = ui.allocate_exact_size(avail, egui::Sense::hover());
                        ui.painter().rect_filled(rect, CornerRadius::same(theme::RADIUS_CONTROL), p.paper3);
                        if let Some(t) = &d.texture {
                            let sz = t.size_vec2();
                            let s = (avail.x / sz.x).min(avail.y / sz.y).min(1.6);
                            let img = egui::Rect::from_center_size(rect.center(), sz * s);
                            ui.painter().rect_filled(img.expand(1.0), 0.0, p.rule2);
                            ui.painter().image(
                                t.id(),
                                img,
                                egui::Rect::from_min_max(egui::pos2(0.0, 0.0), egui::pos2(1.0, 1.0)),
                                Color32::WHITE,
                            );
                        } else {
                            let msg = d.preview_error.clone().unwrap_or_else(|| {
                                if d.path.trim().is_empty() { "No file chosen".into() } else { "...".into() }
                            });
                            ui.painter().text(
                                rect.center(),
                                egui::Align2::CENTER_CENTER,
                                msg,
                                egui::FontId::proportional(14.0),
                                if d.preview_error.is_some() { p.bad } else { p.muted },
                            );
                        }
                    });
                });
            });
        if browse_open {
            // (no file system call here: a folder that is not there shows its error)
            let dir = std::path::Path::new(&d.path)
                .parent()
                .filter(|p| !p.as_os_str().is_empty())
                .map(|p| p.to_string_lossy().into_owned())
                .or_else(|| std::env::var("HOME").ok())
                .unwrap_or_else(|| ".".into());
            d.browse = Some(Browse { dir: dir.clone(), entries: None });
            let _ = self.w.tx.send(Req::ListDir(dir));
        }
        if changed {
            d.dirty_at = Some(std::time::Instant::now());
        }
        if page_delta != 0 {
            d.page = (d.page as i32 + page_delta).max(0) as u32;
            d.need_preview = true;
            d.dirty_at = Some(std::time::Instant::now());
        }
        if let Some(j) = cancel_job {
            self.send(Req::CancelJob(j));
        }
        if close {
            self.print = None;
        } else if start {
            self.start_print();
        }
        self.browse_dialog(ctx);
    }

    fn browse_dialog(&mut self, ctx: &egui::Context) {
        let p = if self.dark { theme::DARK } else { theme::LIGHT };
        let Some(d) = self.print.as_mut() else { return };
        let Some(b) = d.browse.as_mut() else { return };
        let mut go: Option<String> = None;
        let mut pick: Option<String> = None;
        let mut close = false;
        egui::Window::new("Choose a file")
            .collapsible(false)
            .resizable(false)
            .anchor(egui::Align2::CENTER_CENTER, vec2(0.0, 0.0))
            .fixed_size(vec2(520.0, 420.0))
            .show(ctx, |ui| {
                ui.horizontal(|ui| {
                    if ui.button("Up").clicked() {
                        go = std::path::Path::new(&b.dir)
                            .parent()
                            .map(|p| p.to_string_lossy().into_owned())
                            .filter(|s| !s.is_empty())
                            .or_else(|| Some("/".into()));
                    }
                    ui.label(RichText::new(&b.dir).monospace().color(p.ink2));
                });
                ui.separator();
                egui::ScrollArea::vertical().max_height(320.0).show(ui, |ui| match &b.entries {
                    None => {
                        ui.spinner();
                    }
                    Some(Err(e)) => {
                        ui.label(RichText::new(e).color(p.bad));
                    }
                    Some(Ok(list)) => {
                        for e in list {
                            let ok = e.dir || is_printable(&e.name);
                            let label = if e.dir { format!("{}/", e.name) } else { e.name.clone() };
                            let r = ui.add_enabled(
                                ok,
                                egui::Button::selectable(
                                    false,
                                    RichText::new(label).color(if e.dir { p.cool } else { p.ink }),
                                ),
                            );
                            if r.clicked() {
                                let full = std::path::Path::new(&b.dir).join(&e.name).to_string_lossy().into_owned();
                                if e.dir {
                                    go = Some(full);
                                } else {
                                    pick = Some(full);
                                }
                            }
                        }
                    }
                });
                ui.separator();
                if ui.button("Cancel").clicked() {
                    close = true;
                }
            });
        if let Some(dir) = go {
            b.dir = dir.clone();
            b.entries = None;
            let _ = self.w.tx.send(Req::ListDir(dir));
        }
        if let Some(path) = pick {
            d.path = path;
            d.page = 0;
            d.need_preview = true;
            d.dirty_at = Some(std::time::Instant::now());
            d.browse = None;
        } else if close {
            d.browse = None;
        }
    }

    // ------------------------------------------------------------ add

    fn add_dialog(&mut self, ctx: &egui::Context) {
        let p = if self.dark { theme::DARK } else { theme::LIGHT };
        let discovered = self.discovered.clone();
        let usb = self.usb.clone();
        let scanning = self.scanning;
        let mut close = false;
        let mut probe: Option<String> = None;
        let mut save = false;
        let mut scan = false;
        let Some(a) = self.add.as_mut() else { return };
        egui::Window::new("Add a printer").collapsible(false).resizable(false).anchor(egui::Align2::CENTER_CENTER, vec2(0.0, 0.0)).fixed_size(vec2(760.0, 560.0)).show(ctx, |ui| {
            ui.horizontal(|ui| {
                for (t, l) in [(AddTab::Network, "On the network"), (AddTab::Address, "By address"), (AddTab::Usb, "USB")] {
                    if ui.selectable_label(a.tab == t, l).clicked() {
                        a.tab = t;
                    }
                }
                if a.tab != AddTab::Address {
                    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                        if ui.add_enabled(!scanning, egui::Button::new("Scan again")).clicked() {
                            scan = true;
                        }
                        if scanning {
                            ui.spinner();
                        }
                    });
                }
            });
            ui.separator();
            match a.tab {
                AddTab::Network => {
                    egui::ScrollArea::vertical().id_salt("add-net").max_height(150.0).show(ui, |ui| {
                        if discovered.is_empty() {
                            ui.label(RichText::new(if scanning { "Looking for printers..." } else { "No printer answered. Is it on this network segment? Use By address." }).color(p.muted));
                        }
                        for d in &discovered {
                            let Some(best) = d.uris.first() else { continue };
                            let sel = a.candidate.as_deref() == Some(best.to_string().as_str());
                            ui.horizontal(|ui| {
                                if ui.add(egui::Button::selectable(sel, RichText::new(&d.name).color(p.ink))).clicked() {
                                    probe = Some(best.to_string());
                                }
                                ui.label(RichText::new(&d.make_model).small().color(p.muted));
                                if d.off_network {
                                    ui.label(RichText::new("global IPv6 address: check it is your printer").small().color(p.bad));
                                }
                                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                                    for u in d.uris.iter().rev() {
                                        crate::views::transport_chip(ui, u.scheme, false);
                                    }
                                });
                            });
                        }
                    });
                }
                AddTab::Address => {
                    ui.horizontal(|ui| {
                        let r = ui.add(egui::TextEdit::singleline(&mut a.address).hint_text("ipps://printer.local/ipp/print   socket://10.0.0.5   lpd://10.0.0.5/raw").desired_width(520.0));
                        let go = ui.add_enabled(!a.address.trim().is_empty() && !a.probing, egui::Button::new("Check")).clicked() || (r.lost_focus() && ui.input(|i| i.key_pressed(egui::Key::Enter)));
                        if go {
                            probe = Some(a.address.trim().to_string());
                        }
                    });
                    ui.label(RichText::new("A host name alone is taken as ipps://host/ipp/print.").small().color(p.muted));
                }
                AddTab::Usb => {
                    egui::ScrollArea::vertical().id_salt("add-usb").max_height(150.0).show(ui, |ui| {
                        if usb.is_empty() {
                            ui.label(RichText::new("No USB printer found. On Linux the user needs access to /dev/usb/lp* or the device (docs/USB.md).").color(p.muted));
                        }
                        for u in &usb {
                            let uri = u.uri().to_string();
                            let sel = a.candidate.as_deref() == Some(uri.as_str());
                            ui.horizontal(|ui| {
                                if ui.add(egui::Button::selectable(sel, RichText::new(format!("{} {}", u.make, u.model)).color(p.ink))).clicked() {
                                    probe = Some(uri.clone());
                                }
                                ui.label(RichText::new(&u.serial).monospace().small().color(p.muted));
                                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                                    crate::views::transport_chip(ui, Scheme::Usb, false);
                                });
                            });
                        }
                    });
                }
            }
            ui.add_space(8.0);
            // the plain-ipp warning, before anything is sent unencrypted
            if a.plain_asked && !a.allow_plain {
                egui::Frame::new().fill(p.accent_soft).stroke(Stroke::new(1.0, p.accent)).corner_radius(CornerRadius::same(theme::RADIUS_CONTROL)).inner_margin(Margin::symmetric(14, 10)).show(ui, |ui| {
                    ui.set_width(ui.available_width());
                    ui.label(RichText::new("This address is plain ipp:// - not encrypted").strong().color(p.accent));
                    ui.label(RichText::new("Everything you print to this printer, and the printer's answers, can be read by anyone on the network path. Use ipps:// if the printer can do TLS. Allow plain ipp:// only for this printer and only if it cannot.").color(p.ink));
                    ui.horizontal(|ui| {
                        if ui.add(egui::Button::new(RichText::new("Use unencrypted ipp:// for this printer").color(p.accent_ink).strong()).fill(p.accent)).clicked() {
                            a.allow_plain = true;
                            a.plain_asked = false;
                            probe = a.candidate.clone();
                        }
                        if ui.button("Do not").clicked() {
                            a.plain_asked = false;
                            a.candidate = None;
                        }
                    });
                });
                ui.add_space(8.0);
            }
            ui.group(|ui| {
                ui.set_width(ui.available_width());
                if a.probing {
                    ui.horizontal(|ui| {
                        ui.spinner();
                        ui.label(RichText::new("asking the printer...").color(p.muted));
                    });
                }
                match &a.probe {
                    Some(Ok(b)) => {
                        let (info, saved) = (&b.0, &b.1);
                        ui.label(RichText::new(if info.caps.make_model.is_empty() { saved.uri.clone() } else { info.caps.make_model.clone() }).strong().color(p.ink));
                        ui.label(RichText::new(&saved.uri).monospace().color(p.muted));
                        ui.horizontal_wrapped(|ui| {
                            ui.label(RichText::new("speaks").color(p.muted));
                            for (l, src) in &info.languages {
                                theme::chip(ui, &format!("{l} ({src})"), p.cool, p.cool_soft);
                            }
                            if info.languages.is_empty() {
                                ui.label(RichText::new("nothing it told us").color(p.muted));
                            }
                        });
                        let ipp = matches!(saved.parsed_uri().map(|u| u.scheme), Ok(Scheme::Ipp | Scheme::Ipps));
                        if !ipp {
                            ui.horizontal(|ui| {
                                ui.label(RichText::new("page language").color(p.muted));
                                egui::ComboBox::from_id_salt("add-lang").selected_text(a.language.map(|l| l.name()).unwrap_or("choose...")).show_ui(ui, |ui| {
                                    for l in [Language::Pclxl, Language::Pcl, Language::PostScript, Language::Pdf, Language::Pwg, Language::Urf] {
                                        ui.selectable_value(&mut a.language, Some(l), l.name());
                                    }
                                });
                                ui.label(RichText::new("never guessed: pick what the printer speaks").small().color(p.muted));
                            });
                        }
                        ui.horizontal(|ui| {
                            ui.label(RichText::new("name").color(p.muted));
                            ui.add(egui::TextEdit::singleline(&mut a.name).desired_width(220.0));
                            ui.label(RichText::new("paper").color(p.muted));
                            ui.add(egui::TextEdit::singleline(&mut a.paper).hint_text("a4").desired_width(70.0));
                            if !ipp {
                                ui.checkbox(&mut a.duplex, "can print two-sided");
                                ui.checkbox(&mut a.color, "colour");
                            }
                        });
                    }
                    Some(Err(e)) => {
                        ui.label(RichText::new(e).color(p.bad));
                    }
                    None if !a.probing => {
                        ui.label(RichText::new("Choose a printer above, or type an address and press Check.").color(p.muted));
                    }
                    None => {}
                }
            });
            if let Some(e) = &a.error {
                ui.label(RichText::new(e).color(p.bad));
            }
            ui.add_space(8.0);
            ui.horizontal(|ui| {
                let ready = matches!(a.probe, Some(Ok(_))) && !a.name.trim().is_empty();
                if ui.add_enabled(ready, egui::Button::new(RichText::new("Save printer").color(p.accent_ink).strong()).fill(p.accent)).clicked() {
                    save = true;
                }
                if ui.button("Cancel").clicked() {
                    close = true;
                }
            });
        });
        if close {
            self.add = None;
            return;
        }
        if scan {
            self.start_scan();
        }
        if let Some(addr) = probe {
            self.probe(addr);
        }
        if save {
            self.save_added();
        }
    }

    // ------------------------------------------------------------ dynamic code

    /// The scanner could not check what this PostScript does: the printer
    /// would run arbitrary code from the file. The safe button is the default.
    fn dynamic_dialog(&mut self, ctx: &egui::Context) {
        let p = if self.dark { theme::DARK } else { theme::LIGHT };
        let (mut allow, mut cancel, mut allow_rest) = (false, false, false);
        let Some(d) = self.dynamic.as_ref() else { return };
        egui::Modal::new(egui::Id::unique("dynamic")).show(ctx, |ui| {
            ui.set_width(560.0);
            ui.label(RichText::new("The printer would run code that cannot be checked").heading().color(p.bad));
            ui.label(
                RichText::new(
                    "This PostScript file builds or looks up code while it runs. The printer will run arbitrary PostScript from this file, and no check in advance can say what it does. Many printer drivers write files like this, so it is not proof of an attack. Send it only if you made the file or trust where it came from. Printing a PDF or an image never has this problem.",
                )
                .color(p.ink),
            );
            ui.add_space(8.0);
            ui.label(RichText::new("Why this file is flagged").strong().color(p.ink));
            for r in &d.reasons {
                ui.label(RichText::new(format!("•  {r}")).color(p.ink2));
            }
            if d.more > 0 {
                ui.label(RichText::new(format!("and {} more", d.more)).color(p.muted));
            }
            ui.add_space(6.0);
            ui.label(
                RichText::new(
                    "Operations that change the printer itself (its disk, passwords, system parameters) are never sent, whatever you choose here.",
                )
                .color(p.muted),
            );
            ui.add_space(10.0);
            ui.horizontal(|ui| {
                if ui.add(egui::Button::new(RichText::new("Do not send").color(p.accent_ink).strong()).fill(p.accent)).clicked() {
                    cancel = true;
                }
                if ui.add(egui::Button::new(RichText::new("Send anyway (this file only)").color(p.bad))).clicked() {
                    allow = true;
                }
                if d.item.is_some()
                    && d.batch_remaining > 0
                    && ui
                        .add(egui::Button::new(
                            RichText::new(format!("Send this and the {} remaining files of the batch anyway", d.batch_remaining)).color(p.bad),
                        ))
                        .on_hover_text("Named printer-control operations are still refused for every file")
                        .clicked()
                {
                    allow_rest = true;
                }
            });
        });
        if allow_rest {
            self.queue_dynamic_decided(true, true);
        } else if allow {
            self.dynamic_decided(true);
        } else if cancel {
            self.dynamic_decided(false);
        }
    }

    // ------------------------------------------------------------ trust

    fn trust_dialog(&mut self, ctx: &egui::Context) {
        let p = if self.dark { theme::DARK } else { theme::LIGHT };
        let mut accept = false;
        let mut reject = false;
        let Some(t) = self.trust.as_mut() else { return };
        let changed = t.old.is_some();
        egui::Modal::new(egui::Id::unique("trust")).show(ctx, |ui| {
            ui.set_width(560.0);
            if changed {
                ui.label(RichText::new("The printer's certificate CHANGED").heading().color(p.bad));
                ui.label(RichText::new("This can be a firmware update, a replaced network card, or somebody in the way. Do not continue unless you know why.").color(p.ink));
            } else {
                ui.label(RichText::new("Trust this printer's certificate?").heading().color(p.ink));
                ui.label(RichText::new("The printer has not been seen before. Compare the fingerprint with the one on the printer's own display or web page. If they match, the certificate is pinned and checked on every later connection.").color(p.ink));
            }
            ui.add_space(8.0);
            egui::Grid::new("cert").num_columns(2).spacing([14.0, 4.0]).show(ui, |ui| {
                ui.label(RichText::new("printer").color(p.muted));
                ui.label(RichText::new(&t.cert.host).monospace().color(p.ink));
                ui.end_row();
                if let Some(old) = &t.old {
                    ui.label(RichText::new("pinned").color(p.muted));
                    ui.label(RichText::new(axross_printer_core::error::fingerprint_display(old)).monospace().color(p.ink2));
                    ui.end_row();
                }
                ui.label(RichText::new(if changed { "now" } else { "fingerprint" }).color(p.muted));
                ui.label(RichText::new(t.cert.fingerprint_display()).monospace().color(if changed { p.bad } else { p.cool }));
                ui.end_row();
                ui.label(RichText::new("subject").color(p.muted));
                ui.label(RichText::new(&t.cert.subject).color(p.ink2));
                ui.end_row();
                ui.label(RichText::new("issuer").color(p.muted));
                ui.label(RichText::new(format!("{}{}", t.cert.issuer, if t.cert.self_signed { "  (self-signed)" } else { "" })).color(p.ink2));
                ui.end_row();
                ui.label(RichText::new("valid").color(p.muted));
                ui.label(RichText::new(format!("{} to {}", t.cert.not_before, t.cert.not_after)).color(p.ink2));
                ui.end_row();
            });
            ui.add_space(10.0);
            if changed {
                ui.checkbox(&mut t.confirmed, "I compared the new fingerprint with the printer and want to replace the pin");
            }
            ui.horizontal(|ui| {
                if changed {
                    if ui.add_enabled(t.confirmed, egui::Button::new(RichText::new("Replace the pin").color(p.bad))).clicked() {
                        accept = true;
                    }
                    if ui.add(egui::Button::new(RichText::new("Keep the old pin and stop").color(p.accent_ink).strong()).fill(p.accent)).clicked() {
                        reject = true;
                    }
                } else {
                    if ui.add(egui::Button::new(RichText::new("Trust and pin").color(p.accent_ink).strong()).fill(p.accent)).clicked() {
                        accept = true;
                    }
                    if ui.button("Cancel").clicked() {
                        reject = true;
                    }
                }
            });
        });
        if accept {
            self.trust_decided(true);
        } else if reject {
            self.trust_decided(false);
        }
    }
}
