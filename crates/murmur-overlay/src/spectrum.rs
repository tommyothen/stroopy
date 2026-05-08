//! Custom canvas widget that draws the bubble + spectrum bars + mic icon.

use iced::mouse;
use iced::widget::canvas::{self, Frame, Geometry, Path, Stroke};
use iced::{Color, Point, Rectangle, Renderer, Size, Theme as IcedTheme, Vector};
use murmur_core::theme::Theme;

use crate::app::{Message, OverlayState};

const BUBBLE_WIDTH: f32 = 260.0;
const BUBBLE_HEIGHT: f32 = 52.0;
const ICON_RIGHT_PAD: f32 = 12.0;
const ICON_SIZE: f32 = 14.0;
const ICON_BARS_GAP: f32 = 6.0;

pub struct SpectrumProgram {
    pub state: OverlayState,
    pub bands: Vec<f32>,
    pub anim_phase: f32,
    pub theme: Theme,
}

impl canvas::Program<Message> for SpectrumProgram {
    type State = ();

    fn draw(
        &self,
        _state: &Self::State,
        renderer: &Renderer,
        _theme: &IcedTheme,
        bounds: Rectangle,
        _cursor: mouse::Cursor,
    ) -> Vec<Geometry> {
        let mut frame = Frame::new(renderer, bounds.size());

        if matches!(self.state, OverlayState::Hidden) {
            return vec![frame.into_geometry()];
        }

        let bg = parse_hex(&self.theme.colors.background, 0.82);
        let accent = parse_hex(&self.theme.colors.accent, 1.0);
        let muted = parse_hex(&self.theme.colors.muted, 1.0);
        let bar_color = parse_hex(&self.theme.colors.accent, 0.88);

        // Pill: clamp radius to half-height so the ends are perfectly round.
        let bubble_w = BUBBLE_WIDTH.min(bounds.width - 24.0);
        let bubble_h = BUBBLE_HEIGHT.min(bounds.height);
        let radius = (self.theme.overlay.border_radius).min(bubble_h / 2.0);
        let bubble_x = (bounds.width - bubble_w) / 2.0;
        let bubble_y = (bounds.height - bubble_h) / 2.0;

        // Subtle drop shadow first
        let shadow_path = rounded_rect(
            Point::new(bubble_x, bubble_y + 4.0),
            Size::new(bubble_w, bubble_h),
            radius,
        );
        frame.fill(&shadow_path, Color { r: 0.0, g: 0.0, b: 0.0, a: 0.35 });

        // Bubble body
        let bubble_path = rounded_rect(
            Point::new(bubble_x, bubble_y),
            Size::new(bubble_w, bubble_h),
            radius,
        );
        frame.fill(&bubble_path, bg);

        // Soft accent border — more visible per recent feedback
        let mut border = accent;
        border.a = 0.28 + self.theme.overlay.glow.clamp(0.0, 1.0) * 0.35;
        frame.stroke(
            &bubble_path,
            Stroke::default().with_color(border).with_width(1.4),
        );

        let padding = self.theme.overlay.padding;

        // Reserve room on the right for the mic icon, but keep the gap tight.
        let icon_box_w = ICON_RIGHT_PAD + ICON_SIZE + ICON_BARS_GAP;
        let inner_x = bubble_x + padding;
        let inner_y = bubble_y + padding;
        let inner_w = bubble_w - padding * 2.0 - icon_box_w;
        let inner_h = bubble_h - padding * 2.0;

        match self.state {
            OverlayState::Recording => {
                draw_spectrum(
                    &mut frame, inner_x, inner_y, inner_w, inner_h,
                    &self.bands, &self.theme, bar_color,
                );
            }
            OverlayState::Processing => {
                draw_processing(
                    &mut frame, inner_x, inner_y, inner_w, inner_h,
                    self.anim_phase, accent, muted,
                );
            }
            OverlayState::Hidden => unreachable!(),
        }

        // Mic icon on the right (centered vertically), gentle pulse while recording
        let pulse = match self.state {
            OverlayState::Recording => 0.85 + 0.15 * (self.anim_phase * 2.0).sin().abs(),
            _ => 0.85,
        };
        let mut mic_color = accent;
        mic_color.a = pulse;
        let mic_cx = bubble_x + bubble_w - ICON_RIGHT_PAD - ICON_SIZE / 2.0;
        let mic_cy = bubble_y + bubble_h / 2.0;
        draw_mic(&mut frame, Point::new(mic_cx, mic_cy), ICON_SIZE, mic_color);

        vec![frame.into_geometry()]
    }
}

fn draw_spectrum(
    frame: &mut Frame,
    x0: f32,
    y0: f32,
    w: f32,
    h: f32,
    bands: &[f32],
    theme: &Theme,
    color: Color,
) {
    let n = bands.len().max(1);
    let spacing = theme.overlay.bar_spacing;
    let bar_w = ((w - spacing * (n as f32 - 1.0)) / n as f32).max(1.0);
    let bar_radius = theme.overlay.bar_radius.min(bar_w / 2.0);
    let min_h = theme.overlay.bar_min_height;
    let cy = y0 + h / 2.0;

    for (i, level) in bands.iter().enumerate() {
        let bar_h = (level.clamp(0.0, 1.0).powf(0.85) * h).max(min_h);
        let bx = x0 + i as f32 * (bar_w + spacing);
        let by = cy - bar_h / 2.0;
        let path = rounded_rect(
            Point::new(bx, by),
            Size::new(bar_w, bar_h),
            bar_radius,
        );
        frame.fill(&path, color);
    }
}

fn draw_processing(
    frame: &mut Frame,
    x0: f32,
    y0: f32,
    w: f32,
    h: f32,
    phase: f32,
    accent: Color,
    _muted: Color,
) {
    // Three pulsing dots, phase-shifted
    let cy = y0 + h / 2.0;
    let cx = x0 + w / 2.0;
    let dot_radius = 3.0;
    let spacing = 12.0;

    for i in 0..3 {
        let off = (i as f32 - 1.0) * spacing;
        let local_phase = phase + i as f32 * 0.7;
        let alpha = 0.25 + 0.75 * ((local_phase.sin() + 1.0) / 2.0);
        let mut color = accent;
        color.a = alpha;
        let center = Point::new(cx + off, cy);
        frame.fill(&Path::circle(center, dot_radius), color);
    }
}

/// A small stylized microphone, drawn with paths so we don't need a font.
fn draw_mic(frame: &mut Frame, center: Point, size: f32, color: Color) {
    // Capsule
    let cap_w = size * 0.55;
    let cap_h = size * 0.95;
    let cap = rounded_rect(
        Point::new(center.x - cap_w / 2.0, center.y - cap_h / 2.0 - size * 0.12),
        Size::new(cap_w, cap_h),
        cap_w / 2.0,
    );
    frame.fill(&cap, color);

    // U-shaped cradle below
    let cradle_w = size * 0.95;
    let cradle_h = size * 0.32;
    let cradle_x = center.x - cradle_w / 2.0;
    let cradle_y = center.y + size * 0.18;
    let cradle = Path::new(|b| {
        b.move_to(Point::new(cradle_x, cradle_y));
        b.quadratic_curve_to(
            Point::new(cradle_x + cradle_w / 2.0, cradle_y + cradle_h * 1.2),
            Point::new(cradle_x + cradle_w, cradle_y),
        );
    });
    let mut stroke = color;
    stroke.a *= 0.85;
    frame.stroke(
        &cradle,
        Stroke::default().with_color(stroke).with_width(1.4),
    );

    // Stand line
    let stand = Path::new(|b| {
        b.move_to(Point::new(center.x, center.y + size * 0.42));
        b.line_to(Point::new(center.x, center.y + size * 0.62));
    });
    frame.stroke(
        &stand,
        Stroke::default().with_color(color).with_width(1.4),
    );

    // Base
    let base = Path::new(|b| {
        b.move_to(Point::new(center.x - size * 0.3, center.y + size * 0.62));
        b.line_to(Point::new(center.x + size * 0.3, center.y + size * 0.62));
    });
    frame.stroke(
        &base,
        Stroke::default().with_color(color).with_width(1.4),
    );

    let _ = Vector::new(0.0, 0.0); // keep the import alive for future use
}

fn rounded_rect(top_left: Point, size: Size, radius: f32) -> Path {
    let r = radius.min(size.width / 2.0).min(size.height / 2.0).max(0.0);
    Path::new(|builder| {
        builder.move_to(Point::new(top_left.x + r, top_left.y));
        builder.line_to(Point::new(top_left.x + size.width - r, top_left.y));
        builder.arc_to(
            Point::new(top_left.x + size.width, top_left.y),
            Point::new(top_left.x + size.width, top_left.y + r),
            r,
        );
        builder.line_to(Point::new(top_left.x + size.width, top_left.y + size.height - r));
        builder.arc_to(
            Point::new(top_left.x + size.width, top_left.y + size.height),
            Point::new(top_left.x + size.width - r, top_left.y + size.height),
            r,
        );
        builder.line_to(Point::new(top_left.x + r, top_left.y + size.height));
        builder.arc_to(
            Point::new(top_left.x, top_left.y + size.height),
            Point::new(top_left.x, top_left.y + size.height - r),
            r,
        );
        builder.line_to(Point::new(top_left.x, top_left.y + r));
        builder.arc_to(
            Point::new(top_left.x, top_left.y),
            Point::new(top_left.x + r, top_left.y),
            r,
        );
        builder.close();
    })
}

fn parse_hex(s: &str, alpha: f32) -> Color {
    let s = s.trim_start_matches('#');
    if s.len() != 6 {
        return Color { r: 0.7, g: 0.7, b: 0.7, a: alpha };
    }
    let r = u8::from_str_radix(&s[0..2], 16).unwrap_or(0) as f32 / 255.0;
    let g = u8::from_str_radix(&s[2..4], 16).unwrap_or(0) as f32 / 255.0;
    let b = u8::from_str_radix(&s[4..6], 16).unwrap_or(0) as f32 / 255.0;
    Color { r, g, b, a: alpha }
}
