//! macOS-flavoured design system: neutral vibrancy materials, SF Pro for
//! interface text and New York for editorial display type.
//!
//! The window is a single full-bleed canvas (the sheet is the content); every
//! control lives on a floating translucent card, the way Maps floats its
//! search sheet over the map. Nothing here paints the old "dashboard" chrome.

use eframe::egui::{
    self, Color32, CornerRadius, FontFamily, FontId, Shadow, Stroke, Theme, ThemePreference,
    Visuals,
};

pub const CARD_RADIUS: u8 = 16;
pub const CONTROL_RADIUS: u8 = 10;
pub const SIDEBAR_WIDTH: f32 = 348.0;
pub const SIDEBAR_MARGIN: f32 = 16.0;

/// Inspector width scales with the window so it stays proportionate when
/// fullscreen, capped so it never eats the sheet area.
pub fn sidebar_width(screen_w: f32) -> f32 {
    (screen_w * 0.35).clamp(SIDEBAR_WIDTH, 620.0)
}

/// Colors for widgets that paint outside egui's own visuals (list rows, cards,
/// paper, status lines). Derived from the currently active OS appearance.
pub struct Palette {
    pub accent: Color32,
    pub accent_text: Color32,
    pub accent_soft: Color32,
    /// Neutral translucent desk behind the paper; lets the OS blur through.
    pub canvas: Color32,
    /// Floating panel material.
    pub card: Color32,
    /// Near-opaque material for modal sheets.
    pub sheet: Color32,
    pub card_stroke: Color32,
    /// Fill for controls (search field, secondary buttons, segments).
    pub field: Color32,
    pub field_hover: Color32,
    pub field_active: Color32,
    /// Raised thumb on a segmented control.
    pub segment: Color32,
    pub text: Color32,
    pub weak: Color32,
    pub tertiary: Color32,
    pub hairline: Color32,
    pub hover: Color32,
    pub paper: Color32,
    pub paper_edge: Color32,
    pub slot_guide: Color32,
    pub shadow: Color32,
    pub ok: Color32,
    pub err: Color32,
}

fn light_palette() -> Palette {
    let text = Color32::from_rgb(28, 28, 30);
    Palette {
        accent: Color32::from_rgb(0, 122, 255), // systemBlue (light)
        accent_text: Color32::WHITE,
        accent_soft: Color32::from_rgba_unmultiplied(0, 122, 255, 34),
        canvas: Color32::from_rgba_unmultiplied(242, 242, 245, 176),
        card: Color32::from_rgba_unmultiplied(252, 252, 253, 214),
        sheet: Color32::from_rgba_unmultiplied(250, 250, 252, 248),
        card_stroke: Color32::from_rgba_unmultiplied(0, 0, 0, 22),
        field: Color32::from_rgba_unmultiplied(120, 120, 128, 22),
        field_hover: Color32::from_rgba_unmultiplied(120, 120, 128, 36),
        field_active: Color32::from_rgba_unmultiplied(120, 120, 128, 52),
        segment: Color32::from_rgba_unmultiplied(255, 255, 255, 236),
        text,
        weak: Color32::from_rgba_unmultiplied(60, 60, 67, 150), // secondaryLabel
        tertiary: Color32::from_rgba_unmultiplied(60, 60, 67, 86),
        hairline: Color32::from_rgba_unmultiplied(60, 60, 67, 40),
        hover: Color32::from_rgba_unmultiplied(120, 120, 128, 24),
        paper: Color32::WHITE,
        paper_edge: Color32::from_rgba_unmultiplied(0, 0, 0, 28),
        slot_guide: Color32::from_rgba_unmultiplied(60, 60, 67, 26),
        shadow: Color32::from_rgba_unmultiplied(0, 0, 0, 34),
        ok: Color32::from_rgb(36, 138, 61),  // systemGreen (light)
        err: Color32::from_rgb(255, 59, 48), // systemRed (light)
    }
}

fn dark_palette() -> Palette {
    let text = Color32::from_rgb(245, 245, 247);
    Palette {
        accent: Color32::from_rgb(10, 132, 255), // systemBlue (dark)
        accent_text: Color32::WHITE,
        accent_soft: Color32::from_rgba_unmultiplied(10, 132, 255, 46),
        canvas: Color32::from_rgba_unmultiplied(18, 18, 20, 166),
        card: Color32::from_rgba_unmultiplied(40, 40, 43, 214),
        sheet: Color32::from_rgba_unmultiplied(42, 42, 45, 248),
        card_stroke: Color32::from_rgba_unmultiplied(255, 255, 255, 24),
        field: Color32::from_rgba_unmultiplied(120, 120, 128, 34),
        field_hover: Color32::from_rgba_unmultiplied(120, 120, 128, 50),
        field_active: Color32::from_rgba_unmultiplied(120, 120, 128, 66),
        segment: Color32::from_rgba_unmultiplied(99, 99, 102, 170),
        text,
        weak: Color32::from_rgba_unmultiplied(235, 235, 245, 152),
        tertiary: Color32::from_rgba_unmultiplied(235, 235, 245, 88),
        hairline: Color32::from_rgba_unmultiplied(255, 255, 255, 32),
        hover: Color32::from_rgba_unmultiplied(120, 120, 128, 34),
        paper: Color32::WHITE,
        paper_edge: Color32::from_rgba_unmultiplied(0, 0, 0, 60),
        slot_guide: Color32::from_rgba_unmultiplied(60, 60, 67, 34),
        shadow: Color32::from_rgba_unmultiplied(0, 0, 0, 130),
        ok: Color32::from_rgb(48, 209, 88),  // systemGreen (dark)
        err: Color32::from_rgb(255, 69, 58), // systemRed (dark)
    }
}

/// Palette matching the currently active theme.
pub fn palette(ctx: &egui::Context) -> Palette {
    match ctx.theme() {
        Theme::Light => light_palette(),
        _ => dark_palette(),
    }
}

// ---------- type ----------

/// Display type: Beleren Bold, the MTG-flavoured face bundled with the app
/// (fonts/Beleren2016-Bold.ttf, © Wizards of the Coast, non-commercial use).
pub fn beleren(size: f32) -> FontId {
    FontId::new(size, FontFamily::Name("beleren".into()))
}

// ---------- surfaces ----------

pub fn card_shadow(p: &Palette) -> Shadow {
    Shadow {
        offset: [0, 10],
        blur: 28,
        spread: 0,
        color: p.shadow,
    }
}

/// The floating material used for the sidebar and the view bar.
pub fn card_frame(p: &Palette) -> egui::Frame {
    egui::Frame::new()
        .fill(p.card)
        .stroke(Stroke::new(1.0, p.card_stroke))
        .corner_radius(CornerRadius::same(CARD_RADIUS))
        .shadow(card_shadow(p))
}

/// Near-opaque sheet material for the import dialog.
pub fn sheet_frame(p: &Palette) -> egui::Frame {
    card_frame(p).fill(p.sheet)
}

pub fn separator(ui: &mut egui::Ui) {
    ui.add_space(5.0);
    let w = ui.available_width();
    let (rect, _) = ui.allocate_exact_size(egui::vec2(w, 1.0), egui::Sense::hover());
    ui.painter()
        .rect_filled(rect, 0.0, palette(ui.ctx()).hairline);
    ui.add_space(5.0);
}

// ---------- controls ----------

/// The filled, accent-coloured action that ends a sheet (Maps' "Directions").
pub fn primary_button(ctx: &egui::Context, label: &str, enabled: bool) -> egui::Button<'static> {
    let p = palette(ctx);
    let (fill, color) = if enabled {
        (p.accent, p.accent_text)
    } else {
        (p.field, p.tertiary)
    };
    egui::Button::new(egui::RichText::new(label).font(beleren(12.5)).color(color))
        .fill(fill)
        .corner_radius(CornerRadius::same(14))
        .stroke(Stroke::NONE)
        .min_size(egui::vec2(0.0, 28.0))
}

/// Neutral, glassy secondary action.
pub fn secondary_button(ctx: &egui::Context, label: &str) -> egui::Button<'static> {
    let p = palette(ctx);
    egui::Button::new(egui::RichText::new(label).font(beleren(12.5)).color(p.text))
        .fill(p.field)
        .corner_radius(CornerRadius::same(14))
        .stroke(Stroke::NONE)
        .min_size(egui::vec2(0.0, 28.0))
}

pub fn text_button<'a>(_ctx: &egui::Context, label: &'a str, color: Color32) -> egui::Button<'a> {
    egui::Button::new(egui::RichText::new(label).font(beleren(12.0)).color(color)).frame(false)
}

/// Small square hit target that paints a plus/minus/close glyph.
pub fn glyph_button(ui: &mut egui::Ui, kind: Glyph, tooltip: &str) -> egui::Response {
    let p = palette(ui.ctx());
    let (rect, resp) = ui.allocate_exact_size(egui::vec2(20.0, 20.0), egui::Sense::click());
    if resp.hovered() {
        ui.painter()
            .rect_filled(rect, CornerRadius::same(6), p.hover);
    }
    let c = if resp.hovered() { p.text } else { p.weak };
    let stroke = Stroke::new(1.5, c);
    let r = rect.shrink(6.0);
    match kind {
        Glyph::Plus => {
            ui.painter()
                .line_segment([r.left_center(), r.right_center()], stroke);
            ui.painter()
                .line_segment([r.center_top(), r.center_bottom()], stroke);
        }
        Glyph::Minus => {
            ui.painter()
                .line_segment([r.left_center(), r.right_center()], stroke);
        }
        Glyph::Close => {
            ui.painter()
                .line_segment([r.left_top(), r.right_bottom()], stroke);
            ui.painter()
                .line_segment([r.right_top(), r.left_bottom()], stroke);
        }
    }
    resp.on_hover_text(tooltip)
}

#[derive(Clone, Copy)]
pub enum Glyph {
    Plus,
    Minus,
    Close,
}

/// The theme a click should switch to: the opposite of the active one.
pub fn toggled_preference(current: Theme) -> ThemePreference {
    if matches!(current, Theme::Dark) {
        ThemePreference::Light
    } else {
        ThemePreference::Dark
    }
}

/// Moon (dark mode) / sun (light mode) toggle at the right end of the view
/// bar. Overrides the OS appearance until clicked again; `apply` registers
/// visuals for both themes, so `set_theme` swaps the whole palette at once.
pub fn theme_toggle_button(ui: &mut egui::Ui) {
    let p = palette(ui.ctx());
    let dark = matches!(ui.ctx().theme(), Theme::Dark);
    let (rect, resp) = ui.allocate_exact_size(egui::vec2(28.0, 24.0), egui::Sense::click());
    if resp.hovered() {
        ui.painter()
            .rect_filled(rect, CornerRadius::same(6), p.hover);
    }
    let c = if resp.hovered() { p.text } else { p.weak };
    let stroke = Stroke::new(1.5, c);
    let center = rect.center();
    if dark {
        // sun: circle + eight rays
        ui.painter().circle_stroke(center, 5.0, stroke);
        for i in 0..8 {
            let a = (i as f32 / 8.0) * std::f32::consts::TAU;
            let (sin, cos) = a.sin_cos();
            ui.painter().line_segment(
                [
                    center + egui::vec2(cos * 7.5, sin * 7.5),
                    center + egui::vec2(cos * 10.0, sin * 10.0),
                ],
                stroke,
            );
        }
    } else {
        // crescent: two sampled arcs joined at their ends (egui has no arc
        // primitive), inner arc offset up-right to carve the bite.
        // sweep 45° -> 315° (the long way, through the left side, in
        // y-down screen coordinates)
        let arc = |c: egui::Pos2, r: f32| -> Vec<egui::Pos2> {
            (0..=12)
                .map(|i| {
                    let rad = (45.0 + (i as f32 / 12.0) * 270.0).to_radians();
                    c + egui::vec2(rad.cos() * r, rad.sin() * r)
                })
                .collect()
        };
        let outer = arc(center, 5.5);
        let inner = arc(center + egui::vec2(2.2, -1.6), 4.6);
        let mut pts = outer;
        pts.extend(inner.into_iter().rev());
        ui.painter().line(pts, stroke);
    }
    if resp.clicked() {
        ui.ctx().set_theme(toggled_preference(ui.ctx().theme()));
    }
    resp.on_hover_text(if dark {
        "Switch to light mode"
    } else {
        "Switch to dark mode"
    });
}

// ---------- theme application ----------

fn widgets(p: &Palette) -> egui::style::Widgets {
    let mut w = egui::style::Widgets::default();
    let r = CornerRadius::same(CONTROL_RADIUS);

    w.noninteractive.bg_fill = p.field;
    w.noninteractive.weak_bg_fill = Color32::TRANSPARENT;
    w.noninteractive.bg_stroke = Stroke::new(1.0, p.hairline);
    w.noninteractive.fg_stroke = Stroke::new(1.0, p.text);
    w.noninteractive.corner_radius = r;
    w.noninteractive.expansion = 0.0;

    w.inactive.bg_fill = p.field;
    w.inactive.weak_bg_fill = p.field;
    w.inactive.bg_stroke = Stroke::NONE;
    w.inactive.fg_stroke = Stroke::new(1.0, p.text);
    w.inactive.corner_radius = r;
    w.inactive.expansion = 0.0;

    w.hovered.bg_fill = p.field_hover;
    w.hovered.weak_bg_fill = p.field_hover;
    w.hovered.bg_stroke = Stroke::NONE;
    w.hovered.fg_stroke = Stroke::new(1.0, p.text);
    w.hovered.corner_radius = r;
    w.hovered.expansion = 0.0;

    w.active.bg_fill = p.field_active;
    w.active.weak_bg_fill = p.field_active;
    w.active.bg_stroke = Stroke::NONE;
    w.active.fg_stroke = Stroke::new(1.0, p.text);
    w.active.corner_radius = r;
    w.active.expansion = 0.0;

    w.open.bg_fill = p.field;
    w.open.weak_bg_fill = p.field;
    w.open.bg_stroke = Stroke::NONE;
    w.open.fg_stroke = Stroke::new(1.0, p.text);
    w.open.corner_radius = r;
    w.open.expansion = 0.0;

    w
}

fn visuals(p: &Palette, dark: bool) -> Visuals {
    let mut v = if dark {
        Visuals::dark()
    } else {
        Visuals::light()
    };
    // Translucent, neutral materials: the OS vibrancy blur shows through.
    v.panel_fill = p.canvas;
    v.window_fill = p.card;
    v.window_stroke = Stroke::new(1.0, p.card_stroke);
    v.window_corner_radius = CornerRadius::same(CARD_RADIUS);
    v.window_shadow = card_shadow(p);
    v.popup_shadow = Shadow {
        offset: [0, 8],
        blur: 22,
        spread: 0,
        color: p.shadow,
    };
    v.menu_corner_radius = CornerRadius::same(12);
    v.faint_bg_color = p.field;
    v.extreme_bg_color = p.field;
    v.text_edit_bg_color = Some(Color32::TRANSPARENT);
    v.hyperlink_color = p.accent;
    v.warn_fg_color = Color32::from_rgb(255, 159, 10);
    v.error_fg_color = p.err;
    v.selection.bg_fill = p.accent_soft;
    v.selection.stroke = Stroke::new(1.0, p.accent);
    v.widgets = widgets(p);
    v.override_text_color = Some(p.text);
    v.weak_text_color = Some(p.weak);
    v
}

pub fn apply(ctx: &egui::Context) {
    // follow the OS appearance; egui swaps styles automatically on change
    ctx.set_theme(ThemePreference::System);

    let mut fonts = egui::FontDefinitions::default();
    let mut has_sf = false;
    if let Ok(bytes) = std::fs::read("/System/Library/Fonts/SFNS.ttf") {
        fonts.font_data.insert(
            "sf-pro".to_owned(),
            egui::FontData::from_owned(bytes).into(),
        );
        if let Some(fam) = fonts.families.get_mut(&FontFamily::Proportional) {
            fam.insert(0, "sf-pro".to_owned());
        }
        has_sf = true;
    }
    // New York: the serif Apple uses for editorial display text. Always register
    // the families, falling back to the interface font off macOS.
    let fallback = if has_sf {
        vec!["sf-pro".to_owned()]
    } else {
        vec!["Ubuntu-Light".to_owned()]
    };
    // Beleren ships with the binary, so display type is identical everywhere.
    // The face sits optically high inside egui's row boxes; nudge the glyphs
    // down without touching layout so text centres in fields and buttons.
    let beleren_family = FontFamily::Name("beleren".into());
    let mut beleren_data =
        egui::FontData::from_owned(include_bytes!("../../../fonts/Beleren2016-Bold.ttf").to_vec());
    beleren_data.tweak.y_offset_factor = 0.15;
    fonts
        .font_data
        .insert("beleren-bold".to_owned(), beleren_data.into());
    let mut fam = vec!["beleren-bold".to_owned()];
    fam.extend(fallback.iter().cloned());
    fonts.families.insert(beleren_family.clone(), fam);

    ctx.set_fonts(fonts);

    let d = dark_palette();
    let l = light_palette();
    ctx.set_visuals_of(Theme::Dark, visuals(&d, true));
    ctx.set_visuals_of(Theme::Light, visuals(&l, false));

    ctx.all_styles_mut(|s| {
        s.spacing.item_spacing = egui::vec2(8.0, 7.0);
        s.spacing.window_margin = egui::Margin::same(16);
        s.spacing.button_padding = egui::vec2(12.0, 5.0);
        s.spacing.interact_size = egui::vec2(s.spacing.interact_size.x, 24.0);
        s.spacing.scroll.bar_width = 8.0;
        s.spacing.scroll.floating = true;
        s.text_styles
            .insert(egui::TextStyle::Heading, beleren(20.0));
        s.text_styles.insert(egui::TextStyle::Body, beleren(13.0));
        s.text_styles.insert(egui::TextStyle::Button, beleren(12.5));
        s.text_styles.insert(egui::TextStyle::Small, beleren(11.0));
        s.text_styles
            .insert(egui::TextStyle::Monospace, beleren(12.0));
        s.interaction.tooltip_delay = 0.35;
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn toggle_flips_dark_and_light() {
        assert_eq!(toggled_preference(Theme::Dark), ThemePreference::Light);
        assert_eq!(toggled_preference(Theme::Light), ThemePreference::Dark);
    }
}
