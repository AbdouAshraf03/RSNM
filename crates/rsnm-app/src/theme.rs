//! Exact Google Stitch "NodeMesh Design System" color palette, typography, spacing, and components.

use egui::epaint::CornerRadius;
use egui::{Color32, Context, FontData, FontDefinitions, FontFamily, FontId, Margin, Rect, Sense, Stroke, StrokeKind, Ui, Vec2, Visuals};

// === Core Surfaces (Obsidian / Charcoal Neutrals) ===
pub const SURFACE_LOWEST: Color32 = Color32::from_rgb(0x0B, 0x0C, 0x11);
pub const SURFACE: Color32 = Color32::from_rgb(0x12, 0x13, 0x19);
pub const SURFACE_LOW: Color32 = Color32::from_rgb(0x16, 0x17, 0x1F);
pub const SURFACE_CONTAINER: Color32 = Color32::from_rgb(0x1B, 0x1C, 0x25);
pub const SURFACE_HIGH: Color32 = Color32::from_rgb(0x22, 0x23, 0x2E);
pub const SURFACE_HIGHEST: Color32 = Color32::from_rgb(0x2C, 0x2D, 0x3A);
pub const SURFACE_BRIGHT: Color32 = Color32::from_rgb(0x29, 0x29, 0x30);

// === Text & Borders ===
pub const ON_SURFACE: Color32 = Color32::from_rgb(0xE4, 0xE1, 0xEB);
pub const ON_SURFACE_MUTED: Color32 = Color32::from_rgb(0xA5, 0xA4, 0xB3);
pub const OUTLINE_VARIANT: Color32 = Color32::from_rgb(0x2C, 0x2D, 0x3A);

// === Primary / Secondary Accents ===
pub const PRIMARY: Color32 = Color32::from_rgb(0x5E, 0x6A, 0xD2);
pub const ON_PRIMARY: Color32 = Color32::from_rgb(0xFD, 0xFA, 0xFF);
pub const PRIMARY_CONTAINER: Color32 = Color32::from_rgb(0x2E, 0x3A, 0xA2);
pub const SECONDARY: Color32 = Color32::from_rgb(0xC0, 0xC3, 0xF2);

// === Semantic Operational Status Palette ===
pub const STATUS_RUNNING: Color32 = Color32::from_rgb(0x10, 0xB9, 0x81);
pub const STATUS_RUNNING_CONTAINER: Color32 = Color32::from_rgb(0x06, 0x4E, 0x3B);
pub const ON_STATUS_RUNNING: Color32 = Color32::from_rgb(0x6E, 0xE7, 0xB7);

pub const STATUS_WARNING: Color32 = Color32::from_rgb(0xF5, 0x9E, 0x0B);
pub const STATUS_WARNING_CONTAINER: Color32 = Color32::from_rgb(0x45, 0x1A, 0x03);
pub const ON_STATUS_WARNING: Color32 = Color32::from_rgb(0xFC, 0xD3, 0x4D);

pub const STATUS_ERROR: Color32 = Color32::from_rgb(0xEF, 0x44, 0x44);
pub const STATUS_ERROR_CONTAINER: Color32 = Color32::from_rgb(0x45, 0x0A, 0x0A);
pub const ON_STATUS_ERROR: Color32 = Color32::from_rgb(0xFC, 0xA5, 0xA5);

pub const STATUS_GPU: Color32 = Color32::from_rgb(0xA8, 0x55, 0xF7);
pub const STATUS_GPU_CONTAINER: Color32 = Color32::from_rgb(0x3B, 0x07, 0x64);
pub const ON_STATUS_GPU: Color32 = Color32::from_rgb(0xD8, 0xB4, 0xFE);

pub const STATUS_RUNTIME: Color32 = Color32::from_rgb(0x06, 0xB6, 0xD4);
pub const STATUS_RUNTIME_CONTAINER: Color32 = Color32::from_rgb(0x08, 0x33, 0x44);
pub const ON_STATUS_RUNTIME: Color32 = Color32::from_rgb(0x67, 0xE8, 0xF9);

pub const STATUS_IDLE: Color32 = Color32::from_rgb(0x64, 0x74, 0x8B);
pub const STATUS_IDLE_CONTAINER: Color32 = Color32::from_rgb(0x1E, 0x29, 0x3B);
pub const ON_STATUS_IDLE: Color32 = Color32::from_rgb(0x94, 0xA3, 0xB8);

// === Embedded Stitch Fonts ===
const ALATA_FONT: &[u8] = include_bytes!("../assets/fonts/Alata-Regular.ttf");
const INSTRUMENT_SANS_FONT: &[u8] = include_bytes!("../assets/fonts/InstrumentSans.ttf");
const SPLINE_SANS_MONO_FONT: &[u8] = include_bytes!("../assets/fonts/SplineSansMono.ttf");

/// Font family key for Alata panel headers and machine titles.
pub const HEADLINE_FAMILY: &str = "headline";

/// Returns an Alata headline font at `size` px.
#[must_use]
pub fn headline_font(size: f32) -> FontId {
    FontId::new(size, FontFamily::Name(HEADLINE_FAMILY.into()))
}

/// Returns an Instrument Sans UI label/body font at `size` px.
#[must_use]
pub fn ui_font(size: f32) -> FontId {
    FontId::new(size, FontFamily::Proportional)
}

/// Returns a Spline Sans Mono monospace font at `size` px.
#[must_use]
pub fn mono_font(size: f32) -> FontId {
    FontId::new(size, FontFamily::Monospace)
}

/// Applies the full Stitch dark-mode theme, embedded fonts, radii, and spacing to `ctx`.
pub fn apply_stitch_theme(ctx: &Context) {
    let mut fonts = FontDefinitions::default();
    fonts.font_data.insert(
        "alata".to_owned(),
        FontData::from_static(ALATA_FONT).into(),
    );
    fonts.font_data.insert(
        "instrument_sans".to_owned(),
        FontData::from_static(INSTRUMENT_SANS_FONT).into(),
    );
    fonts.font_data.insert(
        "spline_sans_mono".to_owned(),
        FontData::from_static(SPLINE_SANS_MONO_FONT).into(),
    );

    fonts
        .families
        .entry(FontFamily::Proportional)
        .or_default()
        .insert(0, "instrument_sans".to_owned());
    fonts
        .families
        .entry(FontFamily::Monospace)
        .or_default()
        .insert(0, "spline_sans_mono".to_owned());
    fonts.families.insert(
        FontFamily::Name(HEADLINE_FAMILY.into()),
        vec!["alata".to_owned(), "instrument_sans".to_owned()],
    );
    ctx.set_fonts(fonts);

    let mut visuals = Visuals::dark();
    visuals.dark_mode = true;
    visuals.override_text_color = Some(ON_SURFACE);
    visuals.panel_fill = SURFACE_LOW;
    visuals.window_fill = SURFACE_CONTAINER;
    visuals.extreme_bg_color = SURFACE_LOWEST;
    visuals.faint_bg_color = SURFACE;
    visuals.code_bg_color = SURFACE_LOWEST;
    visuals.window_corner_radius = CornerRadius::same(10);
    visuals.window_stroke = Stroke::new(1.0_f32, OUTLINE_VARIANT);
    visuals.menu_corner_radius = CornerRadius::same(6);
    visuals.selection.bg_fill = PRIMARY.gamma_multiply(0.32);
    visuals.selection.stroke = Stroke::new(1.0_f32, PRIMARY);

    visuals.widgets.noninteractive.bg_fill = SURFACE_LOW;
    visuals.widgets.noninteractive.weak_bg_fill = SURFACE_LOW;
    visuals.widgets.noninteractive.bg_stroke = Stroke::new(1.0_f32, OUTLINE_VARIANT);
    visuals.widgets.noninteractive.fg_stroke = Stroke::new(1.0_f32, ON_SURFACE);
    visuals.widgets.noninteractive.corner_radius = CornerRadius::same(6);

    visuals.widgets.inactive.bg_fill = SURFACE_HIGH;
    visuals.widgets.inactive.weak_bg_fill = SURFACE_CONTAINER;
    visuals.widgets.inactive.bg_stroke = Stroke::new(1.0_f32, OUTLINE_VARIANT);
    visuals.widgets.inactive.fg_stroke = Stroke::new(1.0_f32, ON_SURFACE);
    visuals.widgets.inactive.corner_radius = CornerRadius::same(6);

    visuals.widgets.hovered.bg_fill = SURFACE_BRIGHT;
    visuals.widgets.hovered.weak_bg_fill = SURFACE_HIGH;
    visuals.widgets.hovered.bg_stroke = Stroke::new(1.0_f32, PRIMARY.gamma_multiply(0.7));
    visuals.widgets.hovered.fg_stroke = Stroke::new(1.0_f32, ON_SURFACE);
    visuals.widgets.hovered.corner_radius = CornerRadius::same(6);

    visuals.widgets.active.bg_fill = PRIMARY_CONTAINER;
    visuals.widgets.active.weak_bg_fill = PRIMARY_CONTAINER;
    visuals.widgets.active.bg_stroke = Stroke::new(1.0_f32, PRIMARY);
    visuals.widgets.active.fg_stroke = Stroke::new(1.0_f32, ON_PRIMARY);
    visuals.widgets.active.corner_radius = CornerRadius::same(6);

    ctx.set_visuals(visuals);

    ctx.style_mut(|style| {
        style.spacing.item_spacing = Vec2::new(8.0, 8.0);
        style.spacing.window_margin = Margin::same(12);
        style.spacing.button_padding = Vec2::new(10.0, 5.0);
        style.spacing.interact_size = Vec2::new(28.0, 24.0);
        style.spacing.scroll.bar_width = 6.0;
        style.spacing.scroll.handle_min_length = 24.0;
    });
}

/// Paints a crisp hug-content status pill badge (rounded-full or 4px micro-badge) with optional leading dot.
pub fn pill_badge(
    ui: &mut Ui,
    text: &str,
    bg: Color32,
    fg: Color32,
    border: Color32,
    dot: Option<Color32>,
    pill_full: bool,
) {
    let font = ui_font(11.0);
    let galley = ui.painter().layout_no_wrap(text.to_owned(), font, fg);
    let dot_space = if dot.is_some() { 11.0 } else { 0.0 };
    let pad_x = 8.0;
    let width = galley.size().x + dot_space + pad_x * 2.0;
    let height = (galley.size().y + 6.0).max(19.0);

    let (rect, _) = ui.allocate_exact_size(Vec2::new(width, height), Sense::hover());
    if !ui.is_rect_visible(rect) {
        return;
    }

    let rounding = if pill_full {
        CornerRadius::same(10)
    } else {
        CornerRadius::same(4)
    };
    let painter = ui.painter();
    painter.rect_filled(rect, rounding, bg);
    painter.rect_stroke(rect, rounding, Stroke::new(1.0_f32, border), StrokeKind::Inside);

    let mut text_x = rect.min.x + pad_x;
    if let Some(dot_color) = dot {
        painter.circle_filled(egui::Pos2::new(text_x + 3.0, rect.center().y), 3.0, dot_color);
        text_x += dot_space;
    }
    painter.galley(
        egui::Pos2::new(text_x, rect.center().y - galley.size().y * 0.5),
        galley,
        fg,
    );
}

/// Paints a slim Stitch resource progress bar (`height = 6px`, rounded-full track + fill).
pub fn resource_bar(ui: &mut Ui, width: f32, fraction: f32, fill_color: Color32) {
    let (rect, _) = ui.allocate_exact_size(Vec2::new(width.max(24.0), 6.0), Sense::hover());
    let painter = ui.painter();
    let radius = CornerRadius::same(3);
    painter.rect_filled(rect, radius, SURFACE_HIGHEST);
    let clamped = fraction.clamp(0.0, 1.0);
    if clamped > 0.005 {
        let fill_rect = Rect::from_min_size(rect.min, Vec2::new(rect.width() * clamped, rect.height()));
        painter.rect_filled(fill_rect, radius, fill_color);
    }
}

/// Styled primary indigo button (`Start Session`).
pub fn primary_button(ui: &mut Ui, label: &str) -> egui::Response {
    let btn = egui::Button::new(
        egui::RichText::new(label)
            .font(ui_font(12.5))
            .color(ON_PRIMARY),
    )
    .fill(PRIMARY)
    .stroke(Stroke::new(1.0_f32, PRIMARY))
    .corner_radius(CornerRadius::same(6))
    .min_size(Vec2::new(0.0, 28.0));
    ui.add(btn)
}

/// Styled secondary surface button (`+ Add Machine`, `Test Connection`).
pub fn secondary_button(ui: &mut Ui, label: &str) -> egui::Response {
    let btn = egui::Button::new(
        egui::RichText::new(label)
            .font(ui_font(12.5))
            .color(ON_SURFACE),
    )
    .fill(SURFACE_HIGH)
    .stroke(Stroke::new(1.0_f32, OUTLINE_VARIANT))
    .corner_radius(CornerRadius::same(6))
    .min_size(Vec2::new(0.0, 28.0));
    ui.add(btn)
}

/// Styled destructive crimson button (`Stop All`).
pub fn destructive_button(ui: &mut Ui, label: &str) -> egui::Response {
    let btn = egui::Button::new(
        egui::RichText::new(label)
            .font(ui_font(12.5))
            .color(ON_STATUS_ERROR),
    )
    .fill(STATUS_ERROR_CONTAINER)
    .stroke(Stroke::new(1.0_f32, STATUS_ERROR.gamma_multiply(0.45)))
    .corner_radius(CornerRadius::same(6))
    .min_size(Vec2::new(0.0, 28.0));
    ui.add(btn)
}

/// Paints a small interactive square icon button with hover highlight.
pub fn square_icon_button(
    ui: &mut Ui,
    size: f32,
    tooltip: &str,
    paint_fn: impl FnOnce(&egui::Painter, Rect, Color32),
) -> egui::Response {
    let (rect, response) = ui.allocate_exact_size(Vec2::splat(size), Sense::click());
    if ui.is_rect_visible(rect) {
        let hovered = response.hovered();
        if hovered {
            ui.painter()
                .rect_filled(rect, CornerRadius::same(4), SURFACE_BRIGHT);
        }
        let color = if hovered {
            ON_SURFACE
        } else {
            ON_SURFACE_MUTED
        };
        paint_fn(ui.painter(), rect.shrink(3.5), color);
    }
    response.on_hover_text(tooltip)
}

/// Helper for subtle 1px border strokes.
pub fn stroke_rect(painter: &egui::Painter, rect: Rect, rounding: u8, color: Color32) {
    painter.rect_stroke(
        rect,
        CornerRadius::same(rounding),
        Stroke::new(1.0_f32, color),
        StrokeKind::Inside,
    );
}
