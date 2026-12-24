//! Panel views: a floating Maps-style inspector over the full-canvas sheet,
//! plus the view bar and the import sheet. All chrome is drawn from `theme`.

use eframe::egui::{
    self, Align, Align2, Color32, CornerRadius, Layout, Margin, Rect, Stroke, StrokeKind,
};

use std::time::{Duration, Instant};

use crate::{
    App, CARD_H_MM, CARD_W_MM, CardEntry, HoverTarget, LooseArt, SlotSrc, open_file, theme,
    updater,
};
use leylineprint::mpcfill_groups;

const CARD_GAP: f32 = 30.0;

/// OS file drags: image files become loose art slots after the deck-list cards.
pub fn add_dropped(app: &mut App, files: Vec<egui::DroppedFileHandle>) {
    for f in files {
        let path = f.path().to_owned();
        let Some(name) = path.file_name().map(|n| n.to_string_lossy().into_owned()) else {
            continue;
        };
        let is_art = path
            .extension()
            .and_then(|e| e.to_str())
            .map(|e| e.to_ascii_lowercase())
            .is_some_and(|e| {
                matches!(
                    e.as_str(),
                    "png" | "jpg" | "jpeg" | "webp" | "bmp" | "gif" | "tif" | "tiff"
                )
            });
        if !is_art {
            app.log.push((false, format!("{name}: not an image file")));
            continue;
        }
        match std::fs::read(&path) {
            Ok(bytes) => {
                app.log.push((true, format!("✓ {name}")));
                app.loose.push(LooseArt {
                    name,
                    bytes,
                    qty: 1,
                });
            }
            Err(e) => app.log.push((false, format!("read {name}: {e}"))),
        }
    }
}

// ---------- floating chrome ----------

pub fn sidebar_area(app: &mut App, ctx: &egui::Context) {
    let top = if cfg!(target_os = "macos") {
        46.0
    } else {
        16.0
    };
    let screen = ctx.content_rect();
    let w = theme::sidebar_width(screen.width());
    // the card runs top to bottom even when its contents are short
    let h = (screen.height() - top - theme::SIDEBAR_MARGIN).max(240.0);
    egui::Area::new(egui::Id::unique("inspector"))
        .order(egui::Order::Foreground)
        .fixed_pos(egui::pos2(theme::SIDEBAR_MARGIN, top))
        .show(ctx, |ui| {
            ui.set_max_width(w);
            sidebar(app, ui, w, h);
        });
}

pub fn view_bar_area(app: &mut App, ctx: &egui::Context) {
    egui::Area::new(egui::Id::unique("view_bar"))
        .order(egui::Order::Foreground)
        .anchor(Align2::RIGHT_TOP, [-theme::SIDEBAR_MARGIN, 16.0])
        .show(ctx, |ui| {
            let p = theme::palette(ui.ctx());
            theme::card_frame(&p)
                .inner_margin(Margin::symmetric(8, 6))
                .show(ui, |ui| view_bar(app, ui));
        });
}

/// The floating inspector: search, printing picker or deck, then actions.
fn sidebar(app: &mut App, ui: &mut egui::Ui, w: f32, h: f32) {
    let p = theme::palette(ui.ctx());
    theme::card_frame(&p)
        .inner_margin(Margin::same(16))
        .show(ui, |ui| {
            ui.set_width(w - 32.0);
            ui.set_min_height(h - 32.0);

            // Wordmark in New York; the only "logo" the app needs.
            ui.label(
                egui::RichText::new("Leyline Print")
                    .font(theme::beleren(24.0))
                    .color(p.text),
            );
            ui.add_space(8.0);

            search_field(app, ui);
            ui.add_space(6.0);
            mpc_search_field(app, ui);
            ui.add_space(8.0);

            let picking = app.selected.is_some();
            let has_results = !app.query.is_empty()
                && (app.searching || !app.card_hits.is_empty() || !app.token_hits.is_empty());
            let mpc_active =
                !app.mpc_query.is_empty() && (app.mpc_searching || !app.mpc_hits.is_empty());

            if has_results {
                search_results(app, ui);
            } else if mpc_active {
                // fill the card down to the footer: panel height minus the
                // content already laid out and the footer's reserve. Measure
                // from the cursor: min_rect includes the forced min height.
                let used = ui.cursor().min.y - ui.min_rect().top();
                // 100 reserves the copies stepper + Add row below the grid
                let flex_h = (h - 32.0 - used - 100.0).max(120.0);
                mpc_results(app, ui, flex_h);
            } else if picking {
                // grid fills the card above the stepper row and the footer
                let used = ui.cursor().min.y - ui.min_rect().top();
                let flex_h = (h - 32.0 - used - 100.0).max(120.0);
                printing_picker(app, ui, flex_h);
            } else {
                deck_section(app, ui);
            }

            ui.add_space(6.0);
            theme::separator(ui);
            footer(app, ui);
        });
}

// ---------- search ----------

/// Rounded macOS search field with a painted magnifier and clear button.
fn search_field(app: &mut App, ui: &mut egui::Ui) -> egui::Response {
    search_box(app, ui, false)
}

/// Second search box: community artwork from the MPC Fill database.
fn mpc_search_field(app: &mut App, ui: &mut egui::Ui) -> egui::Response {
    search_box(app, ui, true)
}

fn search_box(app: &mut App, ui: &mut egui::Ui, mpc: bool) -> egui::Response {
    let p = theme::palette(ui.ctx());
    let (rect, bg_resp) =
        ui.allocate_exact_size(egui::vec2(ui.available_width(), 32.0), egui::Sense::click());
    let painter = ui.painter();
    painter.rect_filled(rect, CornerRadius::same(9), p.field);

    // magnifier glyph
    let c = egui::pos2(rect.left() + 15.0, rect.center().y - 1.0);
    painter.circle_stroke(c, 4.5, Stroke::new(1.4, p.weak));
    painter.line_segment(
        [c + egui::vec2(3.2, 3.2), c + egui::vec2(7.0, 7.0)],
        Stroke::new(1.4, p.weak),
    );

    let query_empty = if mpc {
        app.mpc_query.is_empty()
    } else {
        app.query.is_empty()
    };
    let clear_w = if query_empty { 8.0 } else { 30.0 };
    // singleline TextEdit lays its glyphs top-aligned, so the rect sits
    // slightly low to optically centre the text in the 32px field
    let text_rect = Rect::from_min_max(
        egui::pos2(rect.left() + 32.0, rect.top() + 7.0),
        egui::pos2(rect.right() - clear_w, rect.bottom() - 5.0),
    );
    let hint = if mpc {
        "Search MPC Fill artwork"
    } else {
        "Search cards and tokens"
    };
    let salt = if mpc {
        "mpc_search_input"
    } else {
        "search_input"
    };
    let resp = if mpc {
        ui.put(
            text_rect,
            egui::TextEdit::singleline(&mut app.mpc_query)
                .id_salt(salt)
                .frame(egui::Frame::NONE)
                .margin(Margin::ZERO)
                .desired_width(f32::INFINITY)
                .font(theme::beleren(13.0))
                .hint_text(
                    egui::RichText::new(hint)
                        .font(theme::beleren(13.0))
                        .color(p.weak),
                ),
        )
    } else {
        ui.put(
            text_rect,
            egui::TextEdit::singleline(&mut app.query)
                .id_salt(salt)
                .frame(egui::Frame::NONE)
                .margin(Margin::ZERO)
                .desired_width(f32::INFINITY)
                .font(theme::beleren(13.0))
                .hint_text(
                    egui::RichText::new(hint)
                        .font(theme::beleren(13.0))
                        .color(p.weak),
                ),
        )
    };

    if bg_resp.clicked() {
        resp.request_focus();
    }
    let query_len = if mpc {
        app.mpc_query.len()
    } else {
        app.query.len()
    };
    if resp.changed() && query_len < 2 {
        if mpc {
            clear_mpc_results(app);
        } else {
            clear_results(app);
        }
    }
    if !mpc && ui.input(|i| i.modifiers.command && i.key_pressed(egui::Key::F)) {
        resp.request_focus();
    }
    if resp.has_focus() && ui.input(|i| i.key_pressed(egui::Key::Escape)) {
        if mpc {
            clear_mpc_search(app);
        } else {
            clear_search(app);
        }
        resp.surrender_focus();
    }

    if !query_empty {
        let close_rect = Rect::from_center_size(
            egui::pos2(rect.right() - 16.0, rect.center().y),
            egui::vec2(18.0, 18.0),
        );
        let close_salt = if mpc {
            "mpc_search_clear"
        } else {
            "search_clear"
        };
        let close = ui.interact(
            close_rect,
            ui.scope_id().with(close_salt),
            egui::Sense::click(),
        );
        let col = if close.hovered() { p.text } else { p.weak };
        if close.hovered() {
            ui.painter()
                .circle_filled(close_rect.center(), 9.0, p.hover);
        }
        let r = close_rect.shrink(6.0);
        ui.painter()
            .line_segment([r.left_top(), r.right_bottom()], Stroke::new(1.4, col));
        ui.painter()
            .line_segment([r.right_top(), r.left_bottom()], Stroke::new(1.4, col));
        if close.clicked() {
            if mpc {
                clear_mpc_search(app);
            } else {
                clear_search(app);
            }
            resp.request_focus();
        }
        close.on_hover_text("Clear search");
    }

    resp
}

fn clear_results(app: &mut App) {
    app.card_hits.clear();
    app.token_hits.clear();
    app.fired.clear();
    app.searching = false;
}

fn clear_search(app: &mut App) {
    app.query.clear();
    clear_results(app);
}

fn clear_mpc_results(app: &mut App) {
    app.mpc_hits.clear();
    app.mpc_group = None;
    app.mpc_pick = None;
    app.mpc_searching = false;
}

fn clear_mpc_search(app: &mut App) {
    app.mpc_query.clear();
    app.mpc_fired.clear();
    clear_mpc_results(app);
}

fn search_results(app: &mut App, ui: &mut egui::Ui) {
    let p = theme::palette(ui.ctx());
    let mut picked: Option<(String, Option<String>)> = None; // (name, oracle)

    egui::Frame::new()
        .fill(p.field)
        .corner_radius(CornerRadius::same(10))
        .inner_margin(Margin::symmetric(4, 4))
        .show(ui, |ui| {
            ui.set_width(ui.available_width());
            egui::ScrollArea::vertical()
                .id_salt("search_results")
                .max_height(210.0)
                .auto_shrink([false, false])
                .show(ui, |ui| {
                    for name in app.card_hits.clone() {
                        if hit_row(ui, &name, "") {
                            picked = Some((name, None));
                        }
                    }
                    for hit in app.token_hits.clone() {
                        let mut meta = String::from("Token");
                        if !hit.pt.is_empty() {
                            meta.push_str(&format!(" · {}", hit.pt));
                        }
                        if !hit.colors.is_empty() {
                            meta.push_str(&format!(" · {}", hit.colors));
                        }
                        if hit_row(ui, &hit.name, &meta) {
                            picked = Some((hit.name, Some(hit.oracle)));
                        }
                    }
                    if app.searching && app.card_hits.is_empty() && app.token_hits.is_empty() {
                        ui.horizontal(|ui| {
                            ui.add(egui::Spinner::new().size(13.0).color(p.weak));
                            ui.label(
                                egui::RichText::new("Searching…")
                                    .font(theme::beleren(12.0))
                                    .color(p.weak),
                            );
                        });
                    }
                });
        });

    if let Some((name, oracle)) = picked {
        clear_search(app);
        match oracle {
            Some(o) => app.pick_token(&name, &o),
            None => app.pick_card(&name),
        }
    }
}

/// MPC Fill art results, two stages like the Scryfall search: a vertical
/// list of matching card names, then — on click — a grid of that card's
/// artworks. Clicking an artwork only selects it (highlighted, like a
/// printing); the copies stepper + Add to Deck row below the grid then
/// downloads and crops it once, as `qty` duplicates.
fn mpc_results(app: &mut App, ui: &mut egui::Ui, flex_h: f32) {
    let p = theme::palette(ui.ctx());
    let mut picked_group: Option<String> = None;
    let mut picked_art: Option<String> = None; // identifier to select
    let mut add: Option<(String, u32)> = None; // (identifier, copies)
    let mut hover_info: Option<(String, String, String)> = None;
    let mut back = false;

    // a group opened for an older search no longer matches any hit
    let group = app
        .mpc_group
        .clone()
        .filter(|g| app.mpc_hits.iter().any(|h| &h.searchq == g));

    egui::Frame::new()
        .fill(p.field)
        .corner_radius(CornerRadius::same(10))
        .inner_margin(Margin::symmetric(4, 4))
        .show(ui, |ui| {
            ui.set_width(ui.available_width());
            if app.mpc_searching && app.mpc_hits.is_empty() {
                ui.horizontal(|ui| {
                    ui.add(egui::Spinner::new().size(13.0).color(p.weak));
                    ui.label(
                        egui::RichText::new("Searching MPC Fill…")
                            .font(theme::beleren(12.0))
                            .color(p.weak),
                    );
                });
            } else if let Some(g) = group {
                let hits: Vec<_> = app.mpc_hits.iter().filter(|h| h.searchq == g).collect();

                // header: card name, with a way back to the name list
                ui.horizontal(|ui| {
                    if let Some(first) = hits.first() {
                        ui.add(
                            egui::Label::new(
                                egui::RichText::new(&first.name)
                                    .font(theme::beleren(16.0))
                                    .color(p.text),
                            )
                            .truncate(),
                        );
                    }
                    ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                        if theme::glyph_button(ui, theme::Glyph::Close, "Back to results").clicked()
                        {
                            back = true;
                        }
                    });
                });
                if !app.mpc_art_inflight.is_empty() {
                    ui.horizontal(|ui| {
                        ui.add(egui::Spinner::new().size(12.0).color(p.weak));
                        ui.label(
                            egui::RichText::new("Cropping artwork…")
                                .font(theme::beleren(11.5))
                                .color(p.weak),
                        );
                    });
                }

                // columns track the sidebar width: 3 small, 4 mid, 5 fullscreen
                let avail = ui.available_width();
                let cols = ((avail / 110.0).round() as usize).clamp(3, 5);
                const GAP: f32 = 6.0;
                let card_w = (avail - GAP * (cols as f32 - 1.0)) / cols as f32;
                let thumb_h = card_w * 88.0 / 63.0;
                let row_h = thumb_h + 30.0;

                egui::ScrollArea::vertical()
                    .id_salt("mpc_grid")
                    .max_height(flex_h)
                    .auto_shrink([false, true])
                    .show(ui, |ui| {
                        // packed rows, not egui::Grid: Grid spreads columns
                        // across the requested width and blew the spacing
                        for row in hits.chunks(cols) {
                            ui.horizontal(|ui| {
                                ui.spacing_mut().item_spacing.x = GAP;
                                for hit in row {
                                    let downloading =
                                        app.mpc_art_inflight.contains(&hit.identifier);
                                    let selected =
                                        app.mpc_pick.as_deref() == Some(hit.identifier.as_str());
                                    let (rect, resp) = ui.allocate_exact_size(
                                        egui::vec2(card_w, row_h),
                                        egui::Sense::click(),
                                    );
                                    let hovered = resp.hovered();
                                    if hovered || selected {
                                        ui.painter().rect_filled(
                                            rect,
                                            CornerRadius::same(9),
                                            if selected { p.accent_soft } else { p.hover },
                                        );
                                    }
                                    let thumb =
                                        Rect::from_min_size(rect.min, egui::vec2(card_w, thumb_h));
                                    match app.mpc_thumbs.get(&hit.identifier) {
                                        Some(tex) => {
                                            ui.put(
                                                thumb,
                                                egui::Image::from_texture(tex)
                                                    .fit_to_exact_size(thumb.size())
                                                    .corner_radius(CornerRadius::same(5)),
                                            );
                                        }
                                        None => {
                                            ui.painter().rect_filled(
                                                thumb,
                                                CornerRadius::same(5),
                                                p.field_hover,
                                            );
                                            if downloading {
                                                ui.put(
                                                    thumb,
                                                    egui::Spinner::new().size(12.0).color(p.weak),
                                                );
                                            }
                                        }
                                    }
                                    ui.painter().rect_stroke(
                                        thumb,
                                        CornerRadius::same(5),
                                        Stroke::new(
                                            if selected { 2.0 } else { 0.5 },
                                            if selected { p.accent } else { p.hairline },
                                        ),
                                        StrokeKind::Inside,
                                    );
                                    let cap = Rect::from_min_max(
                                        egui::pos2(rect.left(), thumb.bottom() + 3.0),
                                        egui::pos2(rect.right(), rect.bottom()),
                                    );
                                    let cap_painter = ui.painter().with_clip_rect(cap);
                                    cap_painter.text(
                                        cap.left_top(),
                                        Align2::LEFT_TOP,
                                        &hit.name,
                                        theme::beleren(10.0),
                                        if selected || hovered { p.text } else { p.weak },
                                    );
                                    cap_painter.text(
                                        cap.left_top() + egui::vec2(0.0, 13.0),
                                        Align2::LEFT_TOP,
                                        &format!("{} · {}", hit.source, hit.dpi),
                                        theme::beleren(9.5),
                                        p.tertiary,
                                    );
                                    if hovered {
                                        hover_info = Some((
                                            hit.identifier.clone(),
                                            hit.name.clone(),
                                            format!("{} · {} DPI", hit.source, hit.dpi),
                                        ));
                                    }
                                    if resp.clicked() {
                                        picked_art = Some(hit.identifier.clone());
                                    }
                                }
                            });
                            ui.add_space(GAP);
                        }
                    });

                // same copies stepper + Add row as the printing picker
                ui.add_space(8.0);
                let pick = app.mpc_pick.clone();
                let downloading_pick = pick
                    .as_ref()
                    .map_or(false, |id| app.mpc_art_inflight.contains(id));
                let can_add = pick.is_some() && !downloading_pick;
                ui.horizontal(|ui| {
                    qty_stepper(ui, &mut app.mpc_qty);
                    let w = ui.available_width();
                    let btn = theme::primary_button(ui.ctx(), "Add to Deck", can_add);
                    if ui
                        .add_enabled(can_add, btn.min_size(egui::vec2(w, 28.0)))
                        .clicked()
                        && let Some(id) = pick
                    {
                        add = Some((id, app.mpc_qty.max(1)));
                    }
                });
            } else {
                egui::ScrollArea::vertical()
                    .id_salt("mpc_groups")
                    .max_height(flex_h)
                    .auto_shrink([false, false])
                    .show(ui, |ui| {
                        for g in mpcfill_groups(&app.mpc_hits) {
                            let meta =
                                format!("{} art{}", g.count, if g.count == 1 { "" } else { "s" });
                            if hit_row(ui, &g.name, &meta) {
                                picked_group = Some(g.key);
                            }
                        }
                    });
            }
        });

    if back {
        app.mpc_group = None;
    }
    if let Some(key) = picked_group {
        app.mpc_group = Some(key);
        app.mpc_pick = None;
    }
    if let Some((identifier, title, sub)) = hover_info {
        app.hover_frame_target = Some(HoverTarget::Mpc(identifier));
        app.hover_frame_meta = Some((title, sub));
    }
    if let Some(identifier) = picked_art {
        // selecting only; the Add row below the grid does the download
        app.mpc_pick = Some(identifier);
    }
    if let Some((identifier, qty)) = add
        && let Some(hit) = app
            .mpc_hits
            .iter()
            .find(|h| h.identifier == identifier)
            .cloned()
    {
        app.add_mpc_art(&hit, qty);
    }
}

/// One hoverable result row: title on the left, quiet metadata on the right.
fn hit_row(ui: &mut egui::Ui, title: &str, meta: &str) -> bool {
    let p = theme::palette(ui.ctx());
    let (rect, resp) =
        ui.allocate_exact_size(egui::vec2(ui.available_width(), 28.0), egui::Sense::click());
    if resp.hovered() {
        ui.painter()
            .rect_filled(rect, CornerRadius::same(7), p.hover);
    }
    let text_rect = rect.shrink2(egui::vec2(8.0, 2.0));
    let painter = ui.painter().with_clip_rect(text_rect);
    painter.text(
        egui::pos2(text_rect.left(), text_rect.center().y),
        Align2::LEFT_CENTER,
        title,
        theme::beleren(13.0),
        p.text,
    );
    if !meta.is_empty() {
        painter.text(
            egui::pos2(text_rect.right(), text_rect.center().y),
            Align2::RIGHT_CENTER,
            meta,
            theme::beleren(10.5),
            p.tertiary,
        );
    }
    resp.clicked()
}

// ---------- printing picker ----------

fn printing_picker(app: &mut App, ui: &mut egui::Ui, flex_h: f32) {
    let p = theme::palette(ui.ctx());
    let mut cancel = false;
    let mut add: Option<(String, u32, Option<String>, Option<String>)> = None;
    let mut hovered_printing: Option<(String, String, String)> = None;

    if let Some(sel) = app.selected.as_mut() {
        ui.horizontal(|ui| {
            ui.add(
                egui::Label::new(
                    egui::RichText::new(&sel.name)
                        .font(theme::beleren(18.0))
                        .color(p.text),
                )
                .truncate(),
            );
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                if theme::glyph_button(ui, theme::Glyph::Close, "Cancel").clicked() {
                    cancel = true;
                }
            });
        });

        if sel.loading {
            ui.add_space(6.0);
            ui.horizontal(|ui| {
                ui.add(egui::Spinner::new().size(13.0).color(p.weak));
                ui.label(
                    egui::RichText::new("Loading printings…")
                        .font(theme::beleren(12.0))
                        .color(p.weak),
                );
            });
        } else {
            ui.add_space(2.0);
            ui.label(
                egui::RichText::new("Choose a printing")
                    .font(theme::beleren(11.0))
                    .color(p.weak),
            );
            ui.add_space(2.0);

            // same grid as the MPC Fill results: columns track the width,
            // packed rows, scroll down for the rest
            let avail = ui.available_width();
            let cols = ((avail / 110.0).round() as usize).clamp(3, 5);
            const GAP: f32 = 6.0;
            let card_w = (avail - GAP * (cols as f32 - 1.0)) / cols as f32;
            let thumb_h = card_w * 88.0 / 63.0;
            let row_h = thumb_h + 30.0;
            let mut toggle: Option<String> = None;
            egui::ScrollArea::vertical()
                .id_salt("printings")
                .max_height(flex_h)
                .auto_shrink([false, true])
                .show(ui, |ui| {
                    for row in sel.printings.chunks(cols) {
                        ui.horizontal(|ui| {
                            ui.spacing_mut().item_spacing.x = GAP;
                            for pr in row {
                                let selected = sel.pick_coll.as_deref() == Some(pr.coll.as_str());
                                let (rect, resp) = ui.allocate_exact_size(
                                    egui::vec2(card_w, row_h),
                                    egui::Sense::click(),
                                );
                                let hovered = resp.hovered();
                                if hovered || selected {
                                    ui.painter().rect_filled(
                                        rect,
                                        CornerRadius::same(9),
                                        if selected { p.accent_soft } else { p.hover },
                                    );
                                }
                                let thumb =
                                    Rect::from_min_size(rect.min, egui::vec2(card_w, thumb_h));
                                match sel.thumbs.get(&pr.coll) {
                                    Some(tex) => {
                                        ui.put(
                                            thumb,
                                            egui::Image::from_texture(tex)
                                                .fit_to_exact_size(thumb.size())
                                                .corner_radius(CornerRadius::same(5)),
                                        );
                                    }
                                    None => {
                                        ui.painter().rect_filled(
                                            thumb,
                                            CornerRadius::same(5),
                                            p.field,
                                        );
                                        ui.painter().text(
                                            thumb.center(),
                                            Align2::CENTER_CENTER,
                                            &pr.set_name,
                                            theme::beleren(10.0),
                                            p.weak,
                                        );
                                    }
                                }
                                ui.painter().rect_stroke(
                                    thumb,
                                    CornerRadius::same(5),
                                    Stroke::new(
                                        if selected { 2.0 } else { 0.5 },
                                        if selected { p.accent } else { p.hairline },
                                    ),
                                    StrokeKind::Inside,
                                );
                                let cap = Rect::from_min_max(
                                    egui::pos2(thumb.left(), thumb.bottom() + 3.0),
                                    egui::pos2(thumb.right(), rect.bottom() - 2.0),
                                );
                                let cap_painter = ui.painter().with_clip_rect(cap);
                                cap_painter.text(
                                    cap.left_top(),
                                    Align2::LEFT_TOP,
                                    &pr.set_name,
                                    theme::beleren(10.0),
                                    if selected { p.text } else { p.weak },
                                );
                                let sub = if pr.year > 0 {
                                    format!("#{} · {}", pr.coll, pr.year)
                                } else {
                                    format!("#{}", pr.coll)
                                };
                                cap_painter.text(
                                    cap.left_top() + egui::vec2(0.0, 13.0),
                                    Align2::LEFT_TOP,
                                    sub,
                                    theme::beleren(9.5),
                                    p.tertiary,
                                );
                                if hovered {
                                    let year = if pr.year > 0 {
                                        format!(" · {}", pr.year)
                                    } else {
                                        String::new()
                                    };
                                    hovered_printing = Some((
                                        pr.coll.clone(),
                                        format!(
                                            "{} ({}{})",
                                            pr.set_name,
                                            pr.set.to_uppercase(),
                                            year
                                        ),
                                        format!("#{} — {}", pr.coll, pr.artist),
                                    ));
                                }
                                if resp.clicked() {
                                    toggle = Some(pr.coll.clone());
                                }
                            }
                        });
                        ui.add_space(GAP);
                    }
                });
            if let Some(coll) = toggle {
                sel.pick_coll = Some(coll);
            }

            ui.add_space(8.0);
            let can_add = sel.pick_coll.is_some() && !app.busy;
            ui.horizontal(|ui| {
                qty_stepper(ui, &mut sel.qty);
                let w = ui.available_width();
                let btn = theme::primary_button(ui.ctx(), "Add to Deck", can_add);
                if ui
                    .add_enabled(can_add, btn.min_size(egui::vec2(w, 28.0)))
                    .clicked()
                {
                    let coll = sel.pick_coll.clone();
                    let set = coll.as_ref().and_then(|c| {
                        sel.printings
                            .iter()
                            .find(|p| &p.coll == c)
                            .map(|p| p.set.clone())
                    });
                    add = Some((sel.name.clone(), sel.qty, set, coll));
                }
            });
        }
    }

    if let Some((coll, title, sub)) = hovered_printing {
        app.hover_frame_target = Some(HoverTarget::Printing(coll));
        app.hover_frame_meta = Some((title, sub));
    }
    if cancel {
        app.selected = None;
    }
    if let Some(line) = add {
        app.selected = None;
        app.queue_lines(vec![line]);
    }
}

fn qty_stepper(ui: &mut egui::Ui, qty: &mut u32) {
    let p = theme::palette(ui.ctx());
    egui::Frame::new()
        .fill(p.field)
        .corner_radius(CornerRadius::same(14))
        .inner_margin(Margin::symmetric(2, 2))
        .show(ui, |ui| {
            ui.spacing_mut().item_spacing.x = 0.0;
            ui.horizontal(|ui| {
                if theme::glyph_button(ui, theme::Glyph::Minus, "One fewer").clicked() {
                    *qty = (*qty).saturating_sub(1).max(1);
                }
                let (rect, _) =
                    ui.allocate_exact_size(egui::vec2(22.0, 20.0), egui::Sense::hover());
                ui.painter().text(
                    rect.center(),
                    Align2::CENTER_CENTER,
                    qty.to_string(),
                    theme::beleren(11.5),
                    p.text,
                );
                if theme::glyph_button(ui, theme::Glyph::Plus, "One more").clicked() {
                    *qty = (*qty + 1).min(99);
                }
            });
        });
}

// ---------- deck ----------

#[derive(Default)]
struct DeckActions {
    qty: Option<(usize, u32)>,
    remove: Option<(usize, bool)>,
    loose: Option<usize>,
    loose_set: Option<(usize, u32)>,
}

fn deck_section(app: &mut App, ui: &mut egui::Ui) {
    let p = theme::palette(ui.ctx());
    let total: u32 = app.cards.iter().map(|c| c.qty).sum();

    ui.horizontal(|ui| {
        ui.label(
            egui::RichText::new("Deck")
                .font(theme::beleren(13.0))
                .color(p.text),
        );
        ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
            ui.label(
                egui::RichText::new(format!("{total} card{}", if total == 1 { "" } else { "s" }))
                    .font(theme::beleren(11.0))
                    .color(p.weak),
            );
        });
    });
    ui.add_space(3.0);

    let mut actions = DeckActions::default();
    if app.cards.is_empty() && app.loose.is_empty() {
        ui.add_space(10.0);
        ui.label(
            egui::RichText::new("Nothing on the sheet yet.")
                .font(theme::beleren(15.0))
                .color(p.weak),
        );
        ui.add_space(3.0);
        ui.label(
            egui::RichText::new("Search above, or import a deck list.")
                .font(theme::beleren(11.5))
                .color(p.tertiary),
        );
        ui.add_space(10.0);
    } else {
        let max_h = {
            let h = (ui.ctx().content_rect().height() - 330.0).clamp(120.0, 320.0);
            (h / 38.0).floor() * 38.0
        };
        egui::ScrollArea::vertical()
            .id_salt("deck_list")
            .max_height(max_h)
            .auto_shrink([false, false])
            .show(ui, |ui| {
                for (idx, entry) in app.cards.iter().enumerate() {
                    deck_row(ui, entry, idx, &mut actions);
                }
                if !app.loose.is_empty() {
                    ui.add_space(6.0);
                    ui.label(
                        egui::RichText::new("Artwork")
                            .font(theme::beleren(11.0))
                            .color(p.weak),
                    );
                    ui.add_space(1.0);
                    for (i, art) in app.loose.iter().enumerate() {
                        loose_row(ui, art, i, &mut actions);
                    }
                }
                ui.add_space(2.0);
            });
    }

    if let Some((idx, q)) = actions.qty
        && let Some(c) = app.cards.get_mut(idx)
    {
        c.qty = q.max(1);
        c.backs.resize(c.qty as usize, c.img_back.is_some());
        c.fronts.resize(c.qty as usize, true);
    }
    if let Some((idx, all)) = actions.remove {
        let mut del = std::collections::HashMap::new();
        let qty = app.cards.get(idx).map(|c| c.qty).unwrap_or(1);
        del.insert(idx, if all { qty } else { 1 });
        app.apply_removals(&del, &[]);
    }
    if let Some((idx, q)) = actions.loose_set
        && let Some(a) = app.loose.get_mut(idx)
    {
        a.qty = q.max(1);
    }
    if let Some(i) = actions.loose {
        app.apply_removals(&std::collections::HashMap::new(), &[i]);
    }
}

fn deck_row(ui: &mut egui::Ui, entry: &CardEntry, idx: usize, actions: &mut DeckActions) {
    let p = theme::palette(ui.ctx());
    let (rect, resp) =
        ui.allocate_exact_size(egui::vec2(ui.available_width(), 38.0), egui::Sense::hover());
    let hovered = resp.hovered();
    if hovered {
        ui.painter()
            .rect_filled(rect, CornerRadius::same(8), p.hover);
    }

    let inner = rect.shrink2(egui::vec2(6.0, 3.0));
    ui.scope_builder(
        egui::UiBuilder::new()
            // without a salt every row shares the parent id and the ×
            // widgets collide: dead clicks and flickering hover
            .id_salt(("deck_row", idx))
            .max_rect(inner)
            .layout(Layout::left_to_right(Align::Center)),
        |ui| {
            let (minus, plus, edit) = mini_stepper(ui, entry.qty);
            if minus {
                actions.remove = Some((idx, false));
            }
            if plus {
                actions.qty = Some((idx, entry.qty + 1));
            }
            if let Some(q) = edit {
                actions.qty = Some((idx, q));
            }

            let name_w = (ui.available_width() - 24.0).max(60.0);
            ui.allocate_ui_with_layout(
                egui::vec2(name_w, 32.0),
                Layout::top_down(Align::Min),
                |ui| {
                    ui.add_space(3.0);
                    ui.add(
                        egui::Label::new(
                            egui::RichText::new(&entry.name)
                                .font(theme::beleren(12.5))
                                .color(p.text),
                        )
                        .truncate(),
                    );
                    // link imports carry no requested set; show the resolved one
                    let set = entry.set.clone().or_else(|| {
                        entry
                            .card
                            .as_ref()
                            .and_then(|c| c["set"].as_str().map(str::to_string))
                    });
                    let mut meta = String::new();
                    if let Some(set) = &set {
                        meta.push_str(set);
                    }
                    if let Some(coll) = &entry.coll {
                        if !meta.is_empty() {
                            meta.push_str(" · ");
                        }
                        meta.push('#');
                        meta.push_str(coll);
                    }
                    if entry.img_back.is_some() {
                        if !meta.is_empty() {
                            meta.push_str(" · ");
                        }
                        meta.push_str("double-sided");
                    }
                    if meta.is_empty() {
                        meta.push_str("resolving…");
                    }
                    ui.add(
                        egui::Label::new(
                            egui::RichText::new(meta)
                                .font(theme::beleren(10.0))
                                .color(p.weak),
                        )
                        .truncate(),
                    );
                },
            );

            // fixed right edge so every row's × lines up in one column
            let close = ui.put(
                egui::Rect::from_center_size(
                    egui::pos2(inner.right() - 12.0, rect.center().y),
                    egui::vec2(20.0, 20.0),
                ),
                |ui: &mut egui::Ui| {
                    theme::glyph_button(ui, theme::Glyph::Close, "Remove all copies")
                },
            );
            if close.clicked() {
                actions.remove = Some((idx, true));
            }
        },
    );
}

fn mini_stepper(ui: &mut egui::Ui, qty: u32) -> (bool, bool, Option<u32>) {
    let p = theme::palette(ui.ctx());
    let mut minus = false;
    let mut plus = false;
    let mut edit = None;
    egui::Frame::new()
        .fill(p.field)
        .corner_radius(CornerRadius::same(11))
        .inner_margin(Margin::symmetric(1, 1))
        .show(ui, |ui| {
            ui.spacing_mut().item_spacing.x = 0.0;
            ui.horizontal(|ui| {
                let (rect, resp) =
                    ui.allocate_exact_size(egui::vec2(19.0, 20.0), egui::Sense::click());
                paint_mini_glyph(ui, rect, resp.hovered(), Mini::Minus, p.weak, p.text);
                minus = resp.clicked();

                // Click to type a quantity, drag to scrub — a native stepper.
                ui.scope(|ui| {
                    {
                        let w = &mut ui.style_mut().visuals.widgets;
                        w.inactive.weak_bg_fill = Color32::TRANSPARENT;
                        w.inactive.bg_fill = Color32::TRANSPARENT;
                        w.hovered.weak_bg_fill = p.hover;
                        w.hovered.bg_fill = p.hover;
                        w.active.weak_bg_fill = p.field_hover;
                        w.active.bg_fill = p.field_hover;
                    }
                    ui.style_mut().override_text_style = Some(egui::TextStyle::Small);
                    let mut q = qty;
                    let resp = ui.add_sized(
                        egui::vec2(30.0, 20.0),
                        egui::DragValue::new(&mut q)
                            .range(1..=999)
                            .speed(1.0)
                            .prefix("×"),
                    );
                    if resp.changed() {
                        edit = Some(q);
                    }
                });

                let (rect, resp) =
                    ui.allocate_exact_size(egui::vec2(19.0, 20.0), egui::Sense::click());
                paint_mini_glyph(ui, rect, resp.hovered(), Mini::Plus, p.weak, p.text);
                plus = resp.clicked();
            });
        });
    (minus, plus, edit)
}

enum Mini {
    Plus,
    Minus,
}

fn paint_mini_glyph(
    ui: &egui::Ui,
    rect: Rect,
    hovered: bool,
    kind: Mini,
    idle: Color32,
    hot: Color32,
) {
    if hovered {
        ui.painter()
            .rect_filled(rect, CornerRadius::same(8), theme::palette(ui.ctx()).hover);
    }
    let c = if hovered { hot } else { idle };
    let r = rect.shrink(7.0);
    ui.painter()
        .line_segment([r.left_center(), r.right_center()], Stroke::new(1.4, c));
    if matches!(kind, Mini::Plus) {
        ui.painter()
            .line_segment([r.center_top(), r.center_bottom()], Stroke::new(1.4, c));
    }
}

fn loose_row(ui: &mut egui::Ui, art: &LooseArt, idx: usize, actions: &mut DeckActions) {
    let p = theme::palette(ui.ctx());
    // same chrome as a deck row: height, hover fill, remove button
    let (rect, resp) =
        ui.allocate_exact_size(egui::vec2(ui.available_width(), 38.0), egui::Sense::hover());
    if resp.hovered() {
        ui.painter()
            .rect_filled(rect, CornerRadius::same(8), p.hover);
    }

    let inner = rect.shrink2(egui::vec2(6.0, 3.0));
    ui.scope_builder(
        egui::UiBuilder::new()
            .id_salt(("loose_row", idx))
            .max_rect(inner)
            .layout(Layout::left_to_right(Align::Center)),
        |ui| {
            // same quantity stepper as deck rows
            let (minus, plus, edit) = mini_stepper(ui, art.qty);
            if minus {
                if art.qty <= 1 {
                    actions.loose = Some(idx);
                } else {
                    actions.loose_set = Some((idx, art.qty - 1));
                }
            }
            if plus {
                actions.loose_set = Some((idx, art.qty + 1));
            }
            if let Some(q) = edit {
                actions.loose_set = Some((idx, q));
            }

            // name directly after the stepper, same top offset as deck rows
            let name_w = (ui.available_width() - 24.0).max(60.0);
            ui.allocate_ui_with_layout(
                egui::vec2(name_w, 32.0),
                Layout::top_down(Align::Min),
                |ui| {
                    ui.add_space(3.0);
                    ui.add(
                        egui::Label::new(
                            egui::RichText::new(&art.name)
                                .font(theme::beleren(12.5))
                                .color(p.text),
                        )
                        .truncate(),
                    );
                },
            );

            // fixed right edge so every row's × lines up in one column
            let close = ui.put(
                egui::Rect::from_center_size(
                    egui::pos2(inner.right() - 12.0, rect.center().y),
                    egui::vec2(20.0, 20.0),
                ),
                |ui: &mut egui::Ui| theme::glyph_button(ui, theme::Glyph::Close, "Remove artwork"),
            );
            if close.clicked() {
                actions.loose = Some(idx);
            }
        },
    );
}

// ---------- footer ----------

fn footer(app: &mut App, ui: &mut egui::Ui) {
    let p = theme::palette(ui.ctx());

    if let Some((done, total)) = app.import_progress {
        ui.label(
            egui::RichText::new(format!("Importing {done} of {total}…"))
                .font(theme::beleren(11.0))
                .color(p.weak),
        );
        ui.add_space(3.0);
        let (rect, _) =
            ui.allocate_exact_size(egui::vec2(ui.available_width(), 3.0), egui::Sense::hover());
        ui.painter().rect_filled(rect, 2.0, p.field);
        let filled = Rect::from_min_size(
            rect.min,
            egui::vec2(rect.width() * done as f32 / total.max(1) as f32, 3.0),
        );
        ui.painter().rect_filled(filled, 2.0, p.accent);
    } else if let Some((ok, msg)) = app.log.last() {
        let clean: String = msg
            .trim_start_matches(|c: char| c == '✓' || c == '✗' || c.is_whitespace())
            .to_owned();
        let row = ui
            .horizontal(|ui| {
                let (dot, _) = ui.allocate_exact_size(egui::vec2(7.0, 7.0), egui::Sense::hover());
                ui.painter()
                    .circle_filled(dot.center(), 3.0, if *ok { p.ok } else { p.err });
                let color = if *ok { p.weak } else { p.err };
                let w = ui.available_width();
                ui.allocate_ui_with_layout(
                    egui::vec2(w, 16.0),
                    Layout::left_to_right(Align::Center),
                    |ui| {
                        ui.add(
                            egui::Label::new(
                                egui::RichText::new(clean)
                                    .font(theme::beleren(11.0))
                                    .color(color),
                            )
                            .truncate(),
                        );
                    },
                );
            })
            .response
            .interact(egui::Sense::click());
        row.clone().on_hover_text("Show activity");

        // The whole log lives in a quiet popover, not a permanent panel.
        egui::Popup::menu(&row)
            .frame(theme::card_frame(&p).inner_margin(Margin::symmetric(12, 10)))
            .width(292.0)
            .show(|ui| {
                ui.set_width(292.0);
                ui.label(
                    egui::RichText::new("Activity")
                        .font(theme::beleren(16.0))
                        .color(p.text),
                );
                ui.add_space(4.0);
                egui::ScrollArea::vertical()
                    .id_salt("activity_log")
                    .max_height(220.0)
                    .auto_shrink([false, false])
                    .show(ui, |ui| {
                        for (entry_ok, entry) in app.log.iter().rev().take(80) {
                            let text: String = entry
                                .trim_start_matches(|c: char| {
                                    c == '✓' || c == '✗' || c.is_whitespace()
                                })
                                .to_owned();
                            ui.horizontal(|ui| {
                                let (dot, _) = ui.allocate_exact_size(
                                    egui::vec2(7.0, 7.0),
                                    egui::Sense::hover(),
                                );
                                ui.painter().circle_filled(
                                    dot.center(),
                                    2.5,
                                    if *entry_ok { p.ok } else { p.err },
                                );
                                ui.add(
                                    egui::Label::new(
                                        egui::RichText::new(text)
                                            .font(theme::beleren(11.0))
                                            .color(if *entry_ok { p.weak } else { p.err }),
                                    )
                                    .wrap(),
                                );
                            });
                        }
                    });
            });
    } else {
        ui.label(
            egui::RichText::new("Drop card images anywhere in the window.")
                .font(theme::beleren(11.0))
                .color(p.tertiary),
        );
    }

    ui.add_space(8.0);
    let has_content = !app.cards.is_empty() || !app.loose.is_empty();
    ui.horizontal(|ui| {
        if ui
            .add_sized(
                egui::vec2(84.0, 28.0),
                theme::secondary_button(ui.ctx(), "Import"),
            )
            .clicked()
        {
            app.import_open = true;
        }
        let w = ui.available_width();
        let label = if app.busy {
            "Preparing…"
        } else {
            "Export PDF"
        };
        let btn = theme::primary_button(ui.ctx(), label, !app.busy && has_content);
        if ui
            .add_enabled(!app.busy && has_content, btn.min_size(egui::vec2(w, 28.0)))
            .clicked()
        {
            app.start_generate();
        }
    });

    if let Some(path) = &app.out_path {
        ui.add_space(2.0);
        ui.horizontal(|ui| {
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                if ui
                    .add(theme::text_button(ui.ctx(), "Open PDF", p.accent))
                    .clicked()
                {
                    open_file(path);
                }
            });
        });
    }
}

// ---------- view bar ----------

fn view_bar(app: &mut App, ui: &mut egui::Ui) {
    let p = theme::palette(ui.ctx());
    ui.horizontal(|ui| {
        ui.spacing_mut().item_spacing.x = 6.0;
        layout_switch(app, ui);

        // hairline divider
        let (line, _) = ui.allocate_exact_size(egui::vec2(9.0, 18.0), egui::Sense::hover());
        ui.painter().line_segment(
            [
                egui::pos2(line.center().x, line.top() + 2.0),
                egui::pos2(line.center().x, line.bottom() - 2.0),
            ],
            Stroke::new(1.0, p.hairline),
        );

        if theme::glyph_button(ui, theme::Glyph::Minus, "Zoom out").clicked() {
            app.zoom = (app.zoom - 0.1).max(0.25);
        }
        let label = format!("{:.0}%", app.zoom * 100.0);
        let resp = ui
            .add(
                egui::Button::new(
                    egui::RichText::new(label)
                        .font(theme::beleren(11.0))
                        .color(p.weak),
                )
                .frame(false)
                .min_size(egui::vec2(42.0, 24.0)),
            )
            .on_hover_text("Fit sheet");
        if resp.clicked() {
            app.zoom = 1.0;
        }
        if theme::glyph_button(ui, theme::Glyph::Plus, "Zoom in").clicked() {
            app.zoom = (app.zoom + 0.1).min(3.0);
        }

        // hairline divider
        let (line, _) = ui.allocate_exact_size(egui::vec2(9.0, 18.0), egui::Sense::hover());
        ui.painter().line_segment(
            [
                egui::pos2(line.center().x, line.top() + 2.0),
                egui::pos2(line.center().x, line.bottom() - 2.0),
            ],
            Stroke::new(1.0, p.hairline),
        );

        update_button(app, ui);

        // hairline divider
        let (line, _) = ui.allocate_exact_size(egui::vec2(9.0, 18.0), egui::Sense::hover());
        ui.painter().line_segment(
            [
                egui::pos2(line.center().x, line.top() + 2.0),
                egui::pos2(line.center().x, line.bottom() - 2.0),
            ],
            Stroke::new(1.0, p.hairline),
        );

        theme::theme_toggle_button(ui);
    });
}

/// Compact update control at the right end of the view bar: checks GitHub
/// Releases on click, turns into the download offer once a newer release
/// exists, and reports progress while installing.
fn update_button(app: &mut App, ui: &mut egui::Ui) {
    let p = theme::palette(ui.ctx());
    let (label, color, fill, enabled, tip) = match &app.update {
        updater::State::Idle => (
            "Check updates".to_string(),
            p.text,
            p.field,
            true,
            "Look for a newer release on GitHub".to_string(),
        ),
        updater::State::Checking => (
            "Checking…".to_string(),
            p.tertiary,
            p.field,
            false,
            String::new(),
        ),
        updater::State::UpToDate => (
            format!("Up to date · v{}", updater::CURRENT),
            p.weak,
            p.field,
            true,
            "Check again".to_string(),
        ),
        updater::State::Available { found } => (
            format!("Update to {}", found.tag),
            p.accent_text,
            p.accent,
            true,
            format!("Download {} ({:.1} MB)", found.name, found.size as f32 / 1_048_576.0),
        ),
        updater::State::Downloading { percent, .. } => (
            format!("Updating… {percent:.0}%"),
            p.weak,
            p.field,
            false,
            String::new(),
        ),
        updater::State::Failed(e) => (
            "Update failed".to_string(),
            p.err,
            p.field,
            true,
            e.clone(),
        ),
    };
    let btn = egui::Button::new(
        egui::RichText::new(&label)
            .font(theme::beleren(11.0))
            .color(color),
    )
    .fill(fill)
    .corner_radius(CornerRadius::same(8))
    .stroke(Stroke::NONE)
    .min_size(egui::vec2(0.0, 24.0));
    let resp = ui.add_enabled(enabled, btn);
    let resp = if !tip.is_empty() { resp.on_hover_text(tip) } else { resp };
    if resp.clicked() {
        if matches!(app.update, updater::State::Available { .. }) {
            app.start_update();
        } else {
            app.check_for_update();
        }
    }
}

fn layout_switch(app: &mut App, ui: &mut egui::Ui) {
    use leylineprint::SheetLayout;
    let p = theme::palette(ui.ctx());
    let (rect, _) = ui.allocate_exact_size(egui::vec2(64.0, 26.0), egui::Sense::hover());
    ui.painter()
        .rect_filled(rect, CornerRadius::same(8), p.field);

    let options = [
        (SheetLayout::Grid3x3, 3, 3, "3 × 3 portrait sheet"),
        (SheetLayout::Landscape2x4, 4, 2, "2 × 4 landscape sheet"),
    ];
    for (i, (layout, cols, rows, tip)) in options.into_iter().enumerate() {
        let seg = Rect::from_min_size(
            egui::pos2(rect.left() + i as f32 * 32.0, rect.top()),
            egui::vec2(32.0, 26.0),
        )
        .shrink(2.0);
        let resp = ui.interact(
            seg,
            ui.scope_id().with(("layout_seg", i)),
            egui::Sense::click(),
        );
        let selected = app.layout == layout;
        if selected {
            ui.painter()
                .rect_filled(seg, CornerRadius::same(7), p.segment);
            ui.painter().rect_stroke(
                seg,
                CornerRadius::same(7),
                Stroke::new(0.5, p.hairline),
                StrokeKind::Inside,
            );
        } else if resp.hovered() {
            ui.painter()
                .rect_filled(seg, CornerRadius::same(7), p.hover);
        }
        paint_sheet_glyph(
            ui,
            seg.center(),
            cols,
            rows,
            if selected { p.text } else { p.weak },
        );
        if resp.clicked() {
            app.layout = layout;
        }
        resp.on_hover_text(tip);
    }
}

/// Miniature sheet diagram: a grid of paper slots.
fn paint_sheet_glyph(ui: &egui::Ui, center: egui::Pos2, cols: u32, rows: u32, color: Color32) {
    let cell_w = if cols >= 4 { 22.0 } else { 14.0 };
    let cell_h = if rows >= 4 { 22.0 } else { 14.0 };
    let gx = 1.6;
    let gy = 1.6;
    let total_w = cell_w;
    let total_h = cell_h;
    let origin = egui::pos2(center.x - total_w / 2.0, center.y - total_h / 2.0);
    let cw = (cell_w - gx * (cols as f32 - 1.0)) / cols as f32;
    let ch = (cell_h - gy * (rows as f32 - 1.0)) / rows as f32;
    for r in 0..rows {
        for c in 0..cols {
            let r0 = Rect::from_min_size(
                egui::pos2(
                    origin.x + c as f32 * (cw + gx),
                    origin.y + r as f32 * (ch + gy),
                ),
                egui::vec2(cw, ch),
            );
            ui.painter().rect_filled(r0, 1.0, color);
        }
    }
}

// ---------- canvas ----------

/// Full-window canvas: neutral desk, centred paper, editorial empty state.
pub fn canvas(app: &mut App, ui: &mut egui::Ui) {
    let p = theme::palette(ui.ctx());
    let full = ui.max_rect();
    ui.painter().rect_filled(full, 0.0, p.canvas);

    let all = slot_sources(app);
    let slots = app.layout.slots();
    let (pw_mm, ph_mm) = app.layout.page();

    let left = theme::SIDEBAR_MARGIN + theme::sidebar_width(full.width()) + 16.0;
    let visible_w = (full.width() - left - 24.0).max(160.0);

    if all.is_empty() {
        empty_state(app, ui, left, visible_w, full);
        return;
    }

    let pages = all.len().div_ceil(slots).max(1);
    let visible_h = (full.height() - 150.0).max(180.0);
    let fit = (visible_w / pw_mm).min(visible_h / ph_mm);
    let scale = (fit * app.zoom).clamp(0.05, 8.0);
    let (pw, ph) = (pw_mm * scale, ph_mm * scale);
    let offset = ((visible_w - pw) / 2.0).max(0.0);
    let indent = left + offset;

    let mut pending_discard: Option<usize> = None;
    let mut removal: Option<(SlotSrc, bool)> = None;

    // keep GPU memory bounded when paging through big decks
    if app.tex_cache.len() > 4 * slots * pages.max(1) {
        app.tex_cache.clear();
    }

    // Standard macOS zoom & import shortcuts
    ui.input(|i| {
        if i.modifiers.command {
            if i.key_pressed(egui::Key::Equals) || i.key_pressed(egui::Key::Plus) {
                app.zoom = (app.zoom + 0.1).min(3.0);
            } else if i.key_pressed(egui::Key::Minus) {
                app.zoom = (app.zoom - 0.1).max(0.25);
            } else if i.key_pressed(egui::Key::Num0) {
                app.zoom = 1.0;
            } else if i.key_pressed(egui::Key::I) {
                app.import_open = true;
            }
        }
    });

    egui::ScrollArea::both()
        .id_salt("sheet_scroll")
        .auto_shrink([false, false])
        .show(ui, |ui| {
            ui.add_space(50.0);
            for page in 0..pages {
                let first = page * slots;
                let page_slots: Vec<Option<SlotSrc>> =
                    (0..slots).map(|i| all.get(first + i).copied()).collect();
                update_textures(app, ui.ctx(), &page_slots);

                if page_header(app, ui, page, pages, indent, pw) {
                    pending_discard = Some(page);
                }

                ui.horizontal(|ui| {
                    ui.add_space(indent);
                    paint_page(
                        app,
                        ui,
                        page,
                        &page_slots,
                        scale,
                        pw,
                        ph,
                        ph_mm,
                        &mut removal,
                    );
                });
                ui.add_space(CARD_GAP);
            }
            ui.add_space(24.0);
        });

    if let Some(page) = pending_discard {
        app.discard_page(page);
    }
    if let Some((src, all)) = removal {
        app.remove_slot(src, all);
    }
}

fn page_header(
    app: &mut App,
    ui: &mut egui::Ui,
    page: usize,
    pages: usize,
    indent: f32,
    width: f32,
) -> bool {
    let p = theme::palette(ui.ctx());
    let armed = app
        .discard_armed
        .is_some_and(|t| t.elapsed() < std::time::Duration::from_secs(4))
        && app.discard_page_armed == Some(page);
    let mut discard = false;

    ui.horizontal(|ui| {
        ui.add_space(indent);
        ui.allocate_ui_with_layout(
            egui::vec2(width, 24.0),
            Layout::left_to_right(Align::Center),
            |ui| {
                ui.label(
                    egui::RichText::new(format!("Page {}", page + 1))
                        .font(theme::beleren(13.0))
                        .color(p.weak),
                );
                ui.label(
                    egui::RichText::new(format!("of {pages}"))
                        .font(theme::beleren(10.5))
                        .color(p.tertiary),
                );
                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                    let (label, color) = if armed {
                        ("Discard page?", p.err)
                    } else {
                        ("Discard page", p.tertiary)
                    };
                    if ui.add(theme::text_button(ui.ctx(), label, color)).clicked() {
                        if armed {
                            app.discard_armed = None;
                            app.discard_page_armed = None;
                            discard = true;
                        } else {
                            app.discard_armed = Some(std::time::Instant::now());
                            app.discard_page_armed = Some(page);
                        }
                    }
                });
            },
        );
    });
    discard
}

#[allow(clippy::too_many_arguments)]
fn paint_page(
    app: &mut App,
    ui: &mut egui::Ui,
    page: usize,
    page_slots: &[Option<SlotSrc>],
    scale: f32,
    pw: f32,
    ph: f32,
    ph_mm: f32,
    removal: &mut Option<(SlotSrc, bool)>,
) {
    let p = theme::palette(ui.ctx());
    let (rect, _) = ui.allocate_exact_size(egui::vec2(pw, ph), egui::Sense::hover());

    // paper with a soft, deferential shadow
    ui.painter().add(
        theme::card_shadow(&p)
            .as_shape(rect.translate(egui::vec2(0.0, -4.0)), CornerRadius::same(2)),
    );
    ui.painter()
        .rect_filled(rect, CornerRadius::same(2), p.paper);
    ui.painter().rect_stroke(
        rect,
        CornerRadius::same(2),
        Stroke::new(0.5, p.paper_edge),
        StrokeKind::Inside,
    );

    let mm_to_screen = |x_mm: f32, y_mm_bottom: f32| {
        (
            rect.left() + x_mm * scale,
            rect.top() + (ph_mm - y_mm_bottom - CARD_H_MM) * scale,
        )
    };

    let slots = app.layout.slots();
    for (slot, src) in page_slots.iter().enumerate().take(slots) {
        let src = *src;
        let (x, y) = leylineprint::slot_pos(slot, app.layout);
        let pos = mm_to_screen(x, y);
        let slot_rect = Rect::from_min_size(
            egui::pos2(pos.0, pos.1),
            egui::vec2(CARD_W_MM * scale, CARD_H_MM * scale),
        );
        if let Some(key) = src.and_then(|s| slot_key(app, &s)) {
            if let Some(tex) = app.tex_cache.get(&key) {
                ui.put(
                    slot_rect,
                    egui::Image::from_texture(tex)
                        .fit_to_exact_size(slot_rect.size())
                        .corner_radius(CornerRadius::same(1)),
                );
            } else {
                ui.painter().rect_stroke(
                    slot_rect,
                    CornerRadius::same(2),
                    Stroke::new(0.5, p.slot_guide),
                    StrokeKind::Inside,
                );
            }
        } else {
            ui.painter().rect_stroke(
                slot_rect,
                CornerRadius::same(2),
                Stroke::new(0.5, p.slot_guide),
                StrokeKind::Inside,
            );
        }

        if let Some(src) = src {
            let resp = ui.interact(
                slot_rect,
                egui::Id::unique(("slot", page, slot)),
                egui::Sense::click(),
            );
            if resp.hovered() {
                ui.painter().rect_stroke(
                    slot_rect,
                    CornerRadius::same(2),
                    Stroke::new(1.5, p.accent),
                    StrokeKind::Inside,
                );
                if let Some(key) = slot_key(app, &src) {
                    let title = slot_title(app, &src).unwrap_or_default();
                    let sub = match &src {
                        SlotSrc::Card(idx, face, _) => {
                            let set = app
                                .cards
                                .get(*idx)
                                .and_then(|c| c.card.as_ref())
                                .and_then(|v| v["set"].as_str())
                                .unwrap_or("");
                            let side = if *face == 1 {
                                "Back face"
                            } else {
                                "Front face"
                            };
                            if set.is_empty() {
                                side.to_string()
                            } else {
                                format!("{} · {side}", set.to_uppercase())
                            }
                        }
                        SlotSrc::Loose(_) => "Custom artwork".to_string(),
                    };
                    app.hover_frame_target = Some(HoverTarget::Sheet(key));
                    app.hover_frame_meta = Some((title, sub));
                }
            }
            resp.context_menu(|ui| {
                let is_card = matches!(src, SlotSrc::Card(..));
                if ui
                    .add(theme::text_button(
                        ui.ctx(),
                        if is_card {
                            "Remove this face"
                        } else {
                            "Remove artwork"
                        },
                        p.text,
                    ))
                    .clicked()
                {
                    *removal = Some((src, false));
                    ui.close();
                }
                if ui
                    .add(theme::text_button(ui.ctx(), "Remove all copies", p.err))
                    .clicked()
                {
                    *removal = Some((src, true));
                    ui.close();
                }
            });
        }
    }
}

fn empty_state(app: &mut App, ui: &mut egui::Ui, left: f32, width: f32, full: Rect) {
    let p = theme::palette(ui.ctx());
    let center = egui::pos2(left + width / 2.0, full.center().y - 24.0);
    let painter = ui.painter();

    painter.text(
        center,
        Align2::CENTER_CENTER,
        "The sheet is empty",
        theme::beleren(31.0),
        p.text,
    );
    painter.text(
        center + egui::vec2(0.0, 30.0),
        Align2::CENTER_CENTER,
        "Search for a card, import a deck list, or drop artwork into the window.",
        theme::beleren(13.0),
        p.weak,
    );

    let btn = Rect::from_center_size(center + egui::vec2(0.0, 78.0), egui::vec2(156.0, 30.0));
    if ui
        .put(
            btn,
            theme::primary_button(ui.ctx(), "Import Deck List", true),
        )
        .clicked()
    {
        app.import_open = true;
    }
}

// ---------- sheet helpers ----------

fn slot_sources(app: &App) -> Vec<SlotSrc> {
    let mut all = Vec::new();
    for (idx, entry) in app
        .cards
        .iter()
        .enumerate()
        .filter(|(_, c)| c.card.is_some())
    {
        for k in 0..entry.qty as usize {
            if entry.fronts.get(k) == Some(&true) {
                all.push(SlotSrc::Card(idx, 0, k));
            }
            if entry.img_back.is_some() && entry.backs.get(k) == Some(&true) {
                all.push(SlotSrc::Card(idx, 1, k));
            }
        }
    }
    for (i, art) in app.loose.iter().enumerate() {
        for _ in 0..art.qty {
            all.push(SlotSrc::Loose(i));
        }
    }
    all
}

fn slot_title(app: &App, src: &SlotSrc) -> Option<String> {
    match src {
        SlotSrc::Card(idx, _, _) => app.cards.get(*idx).map(|c| c.name.clone()),
        SlotSrc::Loose(i) => app.loose.get(*i).map(|a| a.name.clone()),
    }
}

/// Cache key for what fills a slot, without cloning the image bytes.
fn slot_key(app: &App, src: &SlotSrc) -> Option<String> {
    match src {
        SlotSrc::Card(idx, face, _) => {
            let entry = app.cards.get(*idx)?;
            if *face == 0 {
                entry.img.as_ref()?;
            } else {
                entry.img_back.as_ref()?;
            }
            Some(format!("{}|f{face}", entry.key()))
        }
        SlotSrc::Loose(i) => {
            let art = app.loose.get(*i)?;
            Some(format!("loose|{}|{}", art.name, art.bytes.len()))
        }
    }
}

/// (cache key, image bytes) for what fills a slot, or None if empty/invalid.
fn slot_image(app: &App, src: &SlotSrc) -> Option<(String, Vec<u8>)> {
    match src {
        SlotSrc::Card(idx, face, _) => {
            let entry = app.cards.get(*idx)?;
            let bytes = if *face == 0 {
                entry.img.as_ref()?
            } else {
                entry.img_back.as_ref()?
            };
            Some((format!("{}|f{face}", entry.key()), bytes.clone()))
        }
        SlotSrc::Loose(i) => {
            let art = app.loose.get(*i)?;
            Some((
                format!("loose|{}|{}", art.name, art.bytes.len()),
                art.bytes.clone(),
            ))
        }
    }
}

/// Decode the art of the given slots into egui textures.
fn update_textures(app: &mut App, ctx: &egui::Context, slots: &[Option<SlotSrc>]) {
    for src in slots.iter().flatten() {
        let Some((key, bytes)) = slot_image(app, src) else {
            continue;
        };
        if app.tex_cache.contains_key(&key) {
            continue;
        }
        let Ok(img) = image::load_from_memory(&bytes) else {
            continue;
        };
        let rgba = img.to_rgba8();
        let (w, h) = rgba.dimensions();
        let color =
            egui::ColorImage::from_rgba_unmultiplied([w as usize, h as usize], rgba.as_raw());
        let tex = ctx.load_texture(&key, color, egui::TextureOptions::LINEAR);
        app.tex_cache.insert(key, tex);
    }
}

// ---------- import sheet ----------

pub fn import_window(app: &mut App, ctx: &egui::Context) {
    if !app.import_open {
        return;
    }
    let p = theme::palette(ctx);
    let mut close = false;

    // Dimmed backdrop so the sheet reads as modal and blocks the canvas.
    let screen = ctx.content_rect();
    egui::Area::new(egui::Id::unique("import_scrim"))
        .order(egui::Order::Foreground)
        .fixed_pos(screen.min)
        .show(ctx, |ui| {
            let (rect, _) = ui.allocate_exact_size(screen.size(), egui::Sense::click());
            ui.painter()
                .rect_filled(rect, 0.0, Color32::from_black_alpha(64));
        });

    egui::Window::new("import_sheet")
        .title_bar(false)
        .resizable(false)
        .collapsible(false)
        .movable(false)
        .order(egui::Order::Foreground)
        .anchor(Align2::CENTER_CENTER, [0.0, 0.0])
        .frame(theme::sheet_frame(&p).inner_margin(Margin::same(20)))
        .show(ctx, |ui| {
            ui.set_width(460.0);
            ui.horizontal(|ui| {
                ui.label(
                    egui::RichText::new("Import a deck list")
                        .font(theme::beleren(22.0))
                        .color(p.text),
                );
                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                    if theme::glyph_button(ui, theme::Glyph::Close, "Close").clicked() {
                        close = true;
                    }
                });
            });
            ui.add_space(2.0);
            ui.label(
                egui::RichText::new(
                    "Paste a deck export or a plain list — one card per line. \
                     mtgdecks.net blocks link import: paste its list (sideboard included)."
                )
                    .font(theme::beleren(12.0))
                    .color(p.weak),
            );
            ui.add_space(10.0);

            egui::Frame::new()
                .fill(p.field)
                .corner_radius(CornerRadius::same(10))
                .inner_margin(Margin::same(10))
                .show(ui, |ui| {
                    egui::ScrollArea::vertical()
                        .id_salt("import_paste")
                        .max_height(170.0)
                        .show(ui, |ui| {
                            ui.add(
                                egui::TextEdit::multiline(&mut app.import_text)
                                    .frame(egui::Frame::NONE)
                                    .margin(Margin::ZERO)
                                    .font(theme::beleren(12.5))
                                    .desired_width(f32::INFINITY)
                                    .hint_text(
                                        egui::RichText::new(
                                            "1 Birds of Paradise\n4 Counterspell (dsc) 83",
                                        )
                                        .color(p.tertiary),
                                    ),
                            );
                        });
                });

            ui.add_space(10.0);
            ui.horizontal(|ui| {
                let field = egui::Frame::new()
                    .fill(p.field)
                    .corner_radius(CornerRadius::same(10))
                    .inner_margin(Margin::same(8));
                field.show(ui, |ui| {
                    ui.add(
                        egui::TextEdit::singleline(&mut app.import_link_url)
                            .frame(egui::Frame::NONE)
                            .margin(Margin::ZERO)
                            .font(theme::beleren(12.5))
                            .desired_width(330.0)
                            .hint_text(
                                egui::RichText::new("https://moxfield.com/decks/…")
                                    .color(p.tertiary),
                            ),
                    );
                });
                let can = !app.import_link_url.trim().is_empty();
                let btn = theme::primary_button(ui.ctx(), "Fetch", can);
                if ui
                    .add_enabled(can, btn.min_size(egui::vec2(72.0, 28.0)))
                    .clicked()
                {
                    let url = app.import_link_url.trim().to_string();
                    match leylineprint::fetch_deck_list_text(&url) {
                        Ok(text) => {
                            app.apply_import(&text);
                            app.import_link_url.clear();
                            // stay open: progress / failures show below
                        }
                        Err(e) => app.log.push((false, format!("link import: {e}"))),
                    }
                }
            });

            ui.add_space(4.0);
            ui.label(
                egui::RichText::new(
                    "Deck links: Moxfield · Archidekt · MTGGoldfish (archetype pages)",
                )
                .font(theme::beleren(11.0))
                .color(p.tertiary),
            );

            if let Some((done, total)) = app.import_progress {
                ui.add_space(8.0);
                ui.label(
                    egui::RichText::new(format!("Importing {done} of {total}…"))
                        .font(theme::beleren(11.0))
                        .color(p.weak),
                );
                ui.add_space(3.0);
                let (rect, _) =
                    ui.allocate_exact_size(egui::vec2(ui.available_width(), 3.0), egui::Sense::hover());
                ui.painter().rect_filled(rect, 2.0, p.field);
                let filled = Rect::from_min_size(
                    rect.min,
                    egui::vec2(rect.width() * done as f32 / total.max(1) as f32, 3.0),
                );
                ui.painter().rect_filled(filled, 2.0, p.accent);
            }

            if !app.import_failures.is_empty() {
                ui.add_space(8.0);
                let err_fill = Color32::from_rgba_unmultiplied(p.err.r(), p.err.g(), p.err.b(), 28);
                let err_stroke =
                    Color32::from_rgba_unmultiplied(p.err.r(), p.err.g(), p.err.b(), 110);
                egui::Frame::new()
                    .fill(err_fill)
                    .stroke(Stroke::new(1.0, err_stroke))
                    .corner_radius(CornerRadius::same(10))
                    .inner_margin(Margin::same(10))
                    .show(ui, |ui| {
                        ui.label(
                            egui::RichText::new("We couldn't find the following cards:")
                                .font(theme::beleren(12.5))
                                .color(p.err),
                        );
                        ui.add_space(4.0);
                        egui::ScrollArea::vertical()
                            .id_salt("import_failures")
                            .max_height(110.0)
                            .auto_shrink([false, false])
                            .show(ui, |ui| {
                                for name in &app.import_failures {
                                    ui.label(
                                        egui::RichText::new(name)
                                            .font(theme::beleren(11.5))
                                            .color(p.err),
                                    );
                                }
                            });
                    });
            }

            ui.add_space(12.0);
            ui.horizontal(|ui| {
                if ui
                    .add(theme::text_button(ui.ctx(), "Open File…", p.accent))
                    .clicked()
                {
                    app.import_file();
                    // stay open: progress / failures show above
                }
                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                    let has_text = !app.import_text.trim().is_empty();
                    let btn = theme::primary_button(ui.ctx(), "Import", has_text);
                    if ui
                        .add_enabled(has_text, btn.min_size(egui::vec2(96.0, 28.0)))
                        .clicked()
                    {
                        let text = std::mem::take(&mut app.import_text);
                        app.apply_import(&text);
                        // stay open: progress / failures show above
                    }
                    if ui
                        .add_sized(
                            egui::vec2(84.0, 28.0),
                            theme::secondary_button(ui.ctx(), "Cancel"),
                        )
                        .clicked()
                    {
                        close = true;
                    }
                });
            });

            if ui.input(|i| i.key_pressed(egui::Key::Escape)) {
                close = true;
            }
        });

    if close {
        app.import_open = false;
        app.import_failures.clear();
    }
}

// ---------- delayed hover preview ----------

const HOVER_PREVIEW_DELAY: Duration = Duration::from_millis(500);

/// Show a larger floating card preview when hovering a printing or sheet slot for 0.5s.
pub fn hover_preview(app: &mut App, ctx: &egui::Context) {
    let pointer = ctx.input(|i| i.pointer.hover_pos());
    if let Some(pos) = pointer {
        app.hover_pos = pos;
    }

    if app.hover_frame_target != app.hover_target {
        app.hover_target = app.hover_frame_target.clone();
        app.hover_since = app.hover_target.as_ref().map(|_| Instant::now());
    }

    let (Some(target), Some(since)) = (app.hover_target.clone(), app.hover_since) else {
        return;
    };

    let elapsed = since.elapsed();
    if elapsed < HOVER_PREVIEW_DELAY {
        ctx.request_repaint_after(HOVER_PREVIEW_DELAY - elapsed);
        return;
    }

    if let HoverTarget::Printing(coll) = &target {
        app.fetch_preview(coll);
    }
    if let HoverTarget::Mpc(identifier) = &target {
        app.fetch_mpc_preview(identifier);
    }

    let tex: Option<egui::TextureHandle> = match &target {
        HoverTarget::Printing(coll) => app.selected.as_ref().and_then(|sel| {
            sel.previews
                .get(coll)
                .or_else(|| sel.thumbs.get(coll))
                .cloned()
        }),
        HoverTarget::Mpc(identifier) => app
            .mpc_previews
            .get(identifier)
            .or_else(|| app.mpc_thumbs.get(identifier))
            .cloned(),
        HoverTarget::Sheet(key) => app.tex_cache.get(key).cloned(),
    };

    let Some(tex) = tex else {
        return;
    };

    let p = theme::palette(ctx);
    let img_w = 240.0_f32;
    let img_h = 336.0_f32;
    let card_w = img_w + 20.0;
    let has_meta = app.hover_frame_meta.is_some();
    let card_h = img_h + 20.0 + if has_meta { 38.0 } else { 0.0 };

    let screen = ctx.content_rect();
    let desired = match &target {
        HoverTarget::Printing(_) | HoverTarget::Mpc(_) => egui::pos2(
            theme::SIDEBAR_MARGIN + theme::sidebar_width(screen.width()) + 12.0,
            app.hover_pos.y - card_h * 0.45,
        ),
        HoverTarget::Sheet(_) => {
            let mut x = app.hover_pos.x + 20.0;
            if x + card_w > screen.right() - 12.0 {
                x = app.hover_pos.x - card_w - 20.0;
            }
            egui::pos2(x, app.hover_pos.y - card_h * 0.4)
        }
    };
    let pos = egui::pos2(
        desired.x.clamp(
            screen.left() + 12.0,
            (screen.right() - card_w - 12.0).max(12.0),
        ),
        desired.y.clamp(
            screen.top() + 12.0,
            (screen.bottom() - card_h - 12.0).max(12.0),
        ),
    );

    egui::Area::new(egui::Id::unique("hover_preview"))
        .order(egui::Order::Tooltip)
        .interactable(false)
        .fixed_pos(pos)
        .show(ctx, |ui| {
            theme::card_frame(&p)
                .inner_margin(Margin::same(10))
                .show(ui, |ui| {
                    ui.set_width(img_w);
                    ui.add(
                        egui::Image::from_texture(&tex)
                            .fit_to_exact_size(egui::vec2(img_w, img_h))
                            .corner_radius(CornerRadius::same(10)),
                    );
                    if let Some((title, sub)) = &app.hover_frame_meta {
                        ui.add_space(6.0);
                        ui.add(
                            egui::Label::new(
                                egui::RichText::new(title)
                                    .font(theme::beleren(12.0))
                                    .color(p.text),
                            )
                            .truncate(),
                        );
                        ui.add(
                            egui::Label::new(
                                egui::RichText::new(sub)
                                    .font(theme::beleren(10.5))
                                    .color(p.weak),
                            )
                            .truncate(),
                        );
                    }
                });
        });
}
