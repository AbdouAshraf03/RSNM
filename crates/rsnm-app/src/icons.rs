//! Crisp HiDPI procedural vector icons painted directly with `egui::Painter`.

use egui::{Color32, Painter, Pos2, Rect, Stroke, Vec2};
use rsnm_protocol::{ModuleKind, OsKind};

/// Small action glyph variants used across headers, cards, and drawers.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ActionIcon {
    Play,
    Stop,
    Refresh,
    Plus,
    Minus,
    FitScreen,
    Search,
    DragGrip,
    Warning,
    Copy,
    ChevronDown,
    ChevronRight,
    Terminal,
}

/// Paints the 3-node triangle mesh logo from the Stitch top bar.
pub fn paint_mesh_logo(painter: &Painter, rect: Rect, color: Color32) {
    let w = rect.width();
    let h = rect.height();
    let tl = rect.min + Vec2::new(w * 0.22, h * 0.26);
    let tr = rect.min + Vec2::new(w * 0.78, h * 0.26);
    let bt = rect.min + Vec2::new(w * 0.50, h * 0.78);
    let line = Stroke::new(1.3_f32, color);

    painter.line_segment([tl, tr], line);
    painter.line_segment([tl, bt], line);
    painter.line_segment([tr, bt], line);

    for p in [tl, tr, bt] {
        painter.circle_filled(p, w * 0.12, crate::theme::SURFACE_LOW);
        painter.circle_stroke(p, w * 0.12, Stroke::new(1.4_f32, color));
    }
}

/// Paints an OS or Mini-PC badge icon inside a machine card header.
pub fn paint_os_icon(painter: &Painter, rect: Rect, os: OsKind, is_mini: bool, color: Color32) {
    if is_mini {
        // Mini PC chassis glyph
        let body = Rect::from_min_max(
            rect.min + Vec2::new(rect.width() * 0.1, rect.height() * 0.25),
            rect.max - Vec2::new(rect.width() * 0.1, rect.height() * 0.25),
        );
        painter.rect_stroke(body, 2.0, Stroke::new(1.3_f32, color), egui::StrokeKind::Middle);
        painter.circle_filled(
            Pos2::new(body.min.x + body.width() * 0.25, body.center().y),
            1.5,
            color,
        );
        painter.line_segment(
            [
                Pos2::new(body.min.x + body.width() * 0.52, body.center().y),
                Pos2::new(body.max.x - body.width() * 0.16, body.center().y),
            ],
            Stroke::new(1.3_f32, color),
        );
        return;
    }

    match os {
        OsKind::Windows => {
            // Classic 4-pane grid
            let gap = 1.5;
            let hw = (rect.width() - gap) * 0.5;
            let hh = (rect.height() - gap) * 0.5;
            for (cx, cy) in [(0.0, 0.0), (hw + gap, 0.0), (0.0, hh + gap), (hw + gap, hh + gap)] {
                let pane = Rect::from_min_size(rect.min + Vec2::new(cx, cy), Vec2::new(hw, hh));
                painter.rect_filled(pane, 1.0, color);
            }
        }
        OsKind::Android => {
            // Smartphone silhouette with indicator dot
            let phone = Rect::from_min_max(
                rect.min + Vec2::new(rect.width() * 0.22, rect.height() * 0.06),
                rect.max - Vec2::new(rect.width() * 0.22, rect.height() * 0.06),
            );
            painter.rect_stroke(phone, 2.5, Stroke::new(1.3_f32, color), egui::StrokeKind::Middle);
            painter.circle_filled(
                Pos2::new(phone.center().x, phone.max.y - phone.height() * 0.16),
                1.2,
                color,
            );
        }
        OsKind::Linux | OsKind::MacOs | OsKind::Unknown => {
            // Terminal window `>_`
            painter.rect_stroke(rect.shrink(0.5), 2.0, Stroke::new(1.3_f32, color), egui::StrokeKind::Middle);
            let s = Stroke::new(1.3_f32, color);
            let x1 = rect.min.x + rect.width() * 0.26;
            let x2 = rect.min.x + rect.width() * 0.44;
            let y1 = rect.min.y + rect.height() * 0.34;
            let ym = rect.center().y;
            let y2 = rect.min.y + rect.height() * 0.66;
            painter.line_segment([Pos2::new(x1, y1), Pos2::new(x2, ym)], s);
            painter.line_segment([Pos2::new(x2, ym), Pos2::new(x1, y2)], s);
            painter.line_segment(
                [
                    Pos2::new(rect.min.x + rect.width() * 0.54, y2),
                    Pos2::new(rect.max.x - rect.width() * 0.22, y2),
                ],
                s,
            );
        }
    }
}

/// Paints a module-kind icon inside the left palette.
pub fn paint_module_icon(painter: &Painter, rect: Rect, kind: ModuleKind, color: Color32) {
    let s = Stroke::new(1.4_f32, color);
    let c = rect.center();
    let w = rect.width();
    let h = rect.height();

    match kind {
        ModuleKind::IdeEditor => {
            // `< >`
            painter.line_segment([c + Vec2::new(-w * 0.15, -h * 0.26), c + Vec2::new(-w * 0.40, 0.0)], s);
            painter.line_segment([c + Vec2::new(-w * 0.40, 0.0), c + Vec2::new(-w * 0.15, h * 0.26)], s);
            painter.line_segment([c + Vec2::new(w * 0.15, -h * 0.26), c + Vec2::new(w * 0.40, 0.0)], s);
            painter.line_segment([c + Vec2::new(w * 0.40, 0.0), c + Vec2::new(w * 0.15, h * 0.26)], s);
        }
        ModuleKind::BuildCompiler => {
            // Diagonal tool/hammer stroke
            painter.line_segment([rect.min + Vec2::splat(2.0), rect.max - Vec2::splat(2.0)], s);
            painter.circle_stroke(rect.min + Vec2::new(w * 0.3, h * 0.3), w * 0.18, s);
        }
        ModuleKind::AndroidEmulator => {
            // Smartphone silhouette
            let phone = Rect::from_center_size(c, Vec2::new(w * 0.58, h * 0.86));
            painter.rect_stroke(phone, 2.0, s, egui::StrokeKind::Middle);
            painter.circle_filled(Pos2::new(c.x, phone.max.y - 2.5), 1.0, color);
        }
        ModuleKind::DevToolsProfiler => {
            // Sparkline chart
            let pts = [
                Pos2::new(rect.min.x + 1.0, rect.max.y - 3.0),
                Pos2::new(rect.min.x + w * 0.35, c.y),
                Pos2::new(rect.min.x + w * 0.60, rect.max.y - 4.0),
                Pos2::new(rect.max.x - 1.0, rect.min.y + 2.5),
            ];
            for pair in pts.windows(2) {
                painter.line_segment([pair[0], pair[1]], s);
            }
        }
        ModuleKind::PortableService | ModuleKind::BackendServer => {
            // Stacked runtime layers / cube
            let top = Rect::from_center_size(c - Vec2::new(0.0, h * 0.18), Vec2::new(w * 0.72, h * 0.32));
            let bot = Rect::from_center_size(c + Vec2::new(0.0, h * 0.20), Vec2::new(w * 0.72, h * 0.32));
            painter.rect_stroke(top, 1.5, s, egui::StrokeKind::Middle);
            painter.rect_stroke(bot, 1.5, s, egui::StrokeKind::Middle);
        }
        ModuleKind::RemoteLlmServer | ModuleKind::GpuRpcWorker | ModuleKind::PythonMlTask => {
            // GPU chip with pins
            let chip = Rect::from_center_size(c, Vec2::splat(w * 0.56));
            painter.rect_stroke(chip, 1.5, s, egui::StrokeKind::Middle);
            painter.circle_filled(c, 1.6, color);
            for offset in [-w * 0.14, w * 0.14] {
                painter.line_segment([Pos2::new(c.x + offset, chip.min.y), Pos2::new(c.x + offset, rect.min.y)], s);
                painter.line_segment([Pos2::new(c.x + offset, chip.max.y), Pos2::new(c.x + offset, rect.max.y)], s);
                painter.line_segment([Pos2::new(chip.min.x, c.y + offset), Pos2::new(rect.min.x, c.y + offset)], s);
                painter.line_segment([Pos2::new(chip.max.x, c.y + offset), Pos2::new(rect.max.x, c.y + offset)], s);
            }
        }
        ModuleKind::CustomCommand => {
            paint_action_icon(painter, rect, ActionIcon::Terminal, color);
        }
    }
}

/// Paints a small UI action glyph.
pub fn paint_action_icon(painter: &Painter, rect: Rect, icon: ActionIcon, color: Color32) {
    let c = rect.center();
    let w = rect.width();
    let h = rect.height();
    let s = Stroke::new(1.4_f32, color);

    match icon {
        ActionIcon::Play => {
            let pts = vec![
                Pos2::new(rect.min.x + w * 0.24, rect.min.y + h * 0.16),
                Pos2::new(rect.max.x - w * 0.16, c.y),
                Pos2::new(rect.min.x + w * 0.24, rect.max.y - h * 0.16),
            ];
            painter.add(egui::Shape::convex_polygon(pts, color, Stroke::NONE));
        }
        ActionIcon::Stop => {
            let sq = Rect::from_center_size(c, Vec2::splat(w.min(h) * 0.62));
            painter.rect_stroke(sq, 1.5, s, egui::StrokeKind::Middle);
        }
        ActionIcon::Refresh => {
            painter.circle_stroke(c, w.min(h) * 0.34, s);
            painter.line_segment(
                [Pos2::new(c.x + w * 0.2, rect.min.y + 1.5), Pos2::new(c.x + w * 0.38, c.y - 0.5)],
                s,
            );
        }
        ActionIcon::Plus => {
            painter.line_segment([Pos2::new(c.x, rect.min.y + 1.5), Pos2::new(c.x, rect.max.y - 1.5)], s);
            painter.line_segment([Pos2::new(rect.min.x + 1.5, c.y), Pos2::new(rect.max.x - 1.5, c.y)], s);
        }
        ActionIcon::Minus => {
            painter.line_segment([Pos2::new(rect.min.x + 1.5, c.y), Pos2::new(rect.max.x - 1.5, c.y)], s);
        }
        ActionIcon::FitScreen => {
            let d = w * 0.28;
            let r = rect.shrink(1.0);
            painter.line_segment([r.left_top(), r.left_top() + Vec2::new(d, 0.0)], s);
            painter.line_segment([r.left_top(), r.left_top() + Vec2::new(0.0, d)], s);
            painter.line_segment([r.right_top(), r.right_top() - Vec2::new(d, 0.0)], s);
            painter.line_segment([r.right_top(), r.right_top() + Vec2::new(0.0, d)], s);
            painter.line_segment([r.left_bottom(), r.left_bottom() + Vec2::new(d, 0.0)], s);
            painter.line_segment([r.left_bottom(), r.left_bottom() - Vec2::new(0.0, d)], s);
            painter.line_segment([r.right_bottom(), r.right_bottom() - Vec2::new(d, 0.0)], s);
            painter.line_segment([r.right_bottom(), r.right_bottom() - Vec2::new(0.0, d)], s);
        }
        ActionIcon::Search => {
            let lens_c = c - Vec2::splat(w * 0.12);
            let r = w * 0.28;
            painter.circle_stroke(lens_c, r, s);
            painter.line_segment([lens_c + Vec2::splat(r * 0.72), rect.max - Vec2::splat(1.0)], s);
        }
        ActionIcon::DragGrip => {
            for row in [-h * 0.28, 0.0, h * 0.28] {
                for col in [-w * 0.16, w * 0.16] {
                    painter.circle_filled(c + Vec2::new(col, row), 1.1, color);
                }
            }
        }
        ActionIcon::Warning => {
            let top = Pos2::new(c.x, rect.min.y + 1.0);
            let bl = Pos2::new(rect.min.x + 1.0, rect.max.y - 1.0);
            let br = Pos2::new(rect.max.x - 1.0, rect.max.y - 1.0);
            painter.line_segment([top, br], s);
            painter.line_segment([br, bl], s);
            painter.line_segment([bl, top], s);
            painter.circle_filled(Pos2::new(c.x, rect.max.y - 3.2), 0.9, color);
        }
        ActionIcon::Copy => {
            let back = Rect::from_min_size(rect.min + Vec2::new(3.0, 0.5), Vec2::new(w * 0.6, h * 0.68));
            let front = Rect::from_min_size(rect.min + Vec2::new(0.5, 3.0), Vec2::new(w * 0.6, h * 0.68));
            painter.rect_stroke(back, 1.0, s, egui::StrokeKind::Middle);
            painter.rect_filled(front, 1.0, crate::theme::SURFACE_LOWEST);
            painter.rect_stroke(front, 1.0, s, egui::StrokeKind::Middle);
        }
        ActionIcon::ChevronDown => {
            painter.line_segment([c + Vec2::new(-w * 0.28, -h * 0.14), c + Vec2::new(0.0, h * 0.18)], s);
            painter.line_segment([c + Vec2::new(0.0, h * 0.18), c + Vec2::new(w * 0.28, -h * 0.14)], s);
        }
        ActionIcon::ChevronRight => {
            painter.line_segment([c + Vec2::new(-w * 0.14, -h * 0.28), c + Vec2::new(w * 0.18, 0.0)], s);
            painter.line_segment([c + Vec2::new(w * 0.18, 0.0), c + Vec2::new(-w * 0.14, h * 0.28)], s);
        }
        ActionIcon::Terminal => {
            painter.rect_stroke(rect.shrink(0.5), 2.0, s, egui::StrokeKind::Middle);
            painter.line_segment(
                [c + Vec2::new(-w * 0.24, -h * 0.16), c + Vec2::new(-w * 0.06, 0.0)],
                s,
            );
            painter.line_segment(
                [c + Vec2::new(-w * 0.06, 0.0), c + Vec2::new(-w * 0.24, h * 0.16)],
                s,
            );
            painter.line_segment(
                [c + Vec2::new(w * 0.04, h * 0.16), c + Vec2::new(w * 0.26, h * 0.16)],
                s,
            );
        }
    }
}
