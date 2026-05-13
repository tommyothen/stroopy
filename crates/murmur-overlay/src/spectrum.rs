//! Custom canvas widget that draws the recording indicator.

use iced::mouse;
use iced::widget::canvas::{self, Frame, Geometry, Path, Stroke};
use iced::{Color, Point, Rectangle, Renderer, Size, Theme as IcedTheme};
use murmur_core::config::{OverlayAnchor, OverlayStyle};
use murmur_core::theme::Theme;

use crate::app::{Message, OverlayState};

const BUBBLE_WIDTH: f32 = 260.0;
const PULSE_WIDTH: f32 = 232.0;
const BAR_WIDTH: f32 = 190.0;
const BUBBLE_HEIGHT: f32 = 54.0;
const ICON_RIGHT_PAD: f32 = 12.0;
const ICON_SIZE: f32 = 15.0;
const ICON_BARS_GAP: f32 = 8.0;

#[derive(Clone, Copy)]
struct DrawArea {
    x: f32,
    y: f32,
    w: f32,
    h: f32,
}

pub struct SpectrumProgram {
    pub state: OverlayState,
    pub bands: Vec<f32>,
    pub anim_phase: f32,
    pub theme: Theme,
    pub style: OverlayStyle,
    pub anchor: OverlayAnchor,
    pub opacity: f32,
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

        if matches!(self.state, OverlayState::Hidden) || matches!(self.style, OverlayStyle::None) {
            return vec![frame.into_geometry()];
        }

        let opacity = self.opacity.clamp(0.0, 1.0);
        let bg = parse_hex(&self.theme.colors.background, 0.78 * opacity);
        let accent = parse_hex(&self.theme.colors.accent, opacity);
        let muted = parse_hex(&self.theme.colors.muted, opacity);
        let bar_color = parse_hex(&self.theme.colors.accent, 0.88 * opacity);

        let target_w = match self.style {
            OverlayStyle::Pulse => PULSE_WIDTH,
            OverlayStyle::Bar => BAR_WIDTH,
            OverlayStyle::Waveform | OverlayStyle::Spectrum => BUBBLE_WIDTH,
            OverlayStyle::None => BUBBLE_WIDTH,
        };
        let bubble_w = target_w.min((bounds.width - 24.0).max(1.0));
        let bubble_h = BUBBLE_HEIGHT.min(bounds.height);
        let radius = (self.theme.overlay.border_radius).min(bubble_h / 2.0);
        let bubble_x = bubble_x(bounds.width, bubble_w, self.anchor).round();
        let bubble_y = ((bounds.height - bubble_h) / 2.0).round();

        draw_panel(
            &mut frame,
            DrawArea {
                x: bubble_x,
                y: bubble_y,
                w: bubble_w,
                h: bubble_h,
            },
            radius,
            bg,
            opacity,
        );

        let padding = self.theme.overlay.padding.clamp(10.0, 16.0);

        // Reserve room on the right for the mic icon, but keep the gap tight.
        let icon_box_w = ICON_RIGHT_PAD + ICON_SIZE + ICON_BARS_GAP;
        let inner_x = bubble_x + padding;
        let inner_y = bubble_y + padding;
        let inner_w = bubble_w - padding * 2.0 - icon_box_w;
        let inner_h = bubble_h - padding * 2.0;
        let area = DrawArea {
            x: inner_x,
            y: inner_y,
            w: inner_w,
            h: inner_h,
        };

        match self.state {
            OverlayState::Recording => match self.style {
                OverlayStyle::Pulse => {
                    draw_pill_spectrum(&mut frame, area, &self.bands, 14, self.anim_phase, accent)
                }
                OverlayStyle::Waveform => {
                    draw_waveform(&mut frame, area, &self.bands, &self.theme, bar_color)
                }
                OverlayStyle::Spectrum => draw_pill_spectrum(
                    &mut frame,
                    area,
                    &self.bands,
                    self.bands.len().clamp(14, 24),
                    self.anim_phase,
                    bar_color,
                ),
                OverlayStyle::Bar => {
                    draw_level_bar(&mut frame, area, &self.bands, bar_color, muted)
                }
                OverlayStyle::None => {}
            },
            OverlayState::Processing => {
                draw_processing(&mut frame, area, self.anim_phase, accent);
            }
            OverlayState::Hidden => unreachable!(),
        }

        // Mic icon on the right (centered vertically), gentle pulse while recording
        let pulse = match self.state {
            OverlayState::Recording => 0.85 + 0.15 * (self.anim_phase * 2.0).sin().abs(),
            _ => 0.85,
        };
        let mut mic_color = mix(accent, muted, 0.28);
        mic_color.a = pulse;
        let mic_cx = bubble_x + bubble_w - ICON_RIGHT_PAD - ICON_SIZE / 2.0;
        let mic_cy = bubble_y + bubble_h / 2.0;
        draw_mic(&mut frame, Point::new(mic_cx, mic_cy), ICON_SIZE, mic_color);

        vec![frame.into_geometry()]
    }
}

fn draw_panel(frame: &mut Frame, rect: DrawArea, radius: f32, bg: Color, opacity: f32) {
    let shadow = rgba(0.0, 0.0, 0.0, 0.16 * opacity);
    frame.fill(
        &rounded_rect(
            Point::new(rect.x - 2.0, rect.y + 3.0),
            Size::new(rect.w + 4.0, rect.h + 4.0),
            radius + 2.0,
        ),
        shadow,
    );

    let body = rounded_rect(
        Point::new(rect.x, rect.y),
        Size::new(rect.w, rect.h),
        radius,
    );
    frame.fill(&body, bg);

    let border = rgba(1.0, 1.0, 1.0, 0.09 * opacity);
    frame.stroke(&body, Stroke::default().with_color(border).with_width(1.0));
}

fn bubble_x(bounds_w: f32, bubble_w: f32, anchor: OverlayAnchor) -> f32 {
    let pad = 12.0;
    match anchor {
        OverlayAnchor::TopLeft | OverlayAnchor::BottomLeft => pad,
        OverlayAnchor::TopRight | OverlayAnchor::BottomRight => {
            (bounds_w - bubble_w - pad).max(pad)
        }
        OverlayAnchor::TopCenter | OverlayAnchor::BottomCenter | OverlayAnchor::Center => {
            (bounds_w - bubble_w) / 2.0
        }
    }
}

fn draw_pill_spectrum(
    frame: &mut Frame,
    area: DrawArea,
    bands: &[f32],
    target_bars: usize,
    phase: f32,
    accent: Color,
) {
    let n = target_bars.clamp(8, 24);
    let levels = resample_levels(bands, n);
    let spacing = 4.0;
    let bar_w = ((area.w - spacing * (n as f32 - 1.0)) / n as f32).clamp(5.5, 9.0);
    let spectrum_w = bar_w * n as f32 + spacing * (n as f32 - 1.0);
    let x0 = area.x + (area.w - spectrum_w).max(0.0) / 2.0;
    let cy = area.y + area.h / 2.0;
    let min_h = 7.0;
    let max_h = area.h.min(31.0).max(min_h);

    for (i, level) in levels.iter().enumerate() {
        let idle = 0.10 + 0.035 * ((phase + i as f32 * 0.47).sin() + 1.0);
        let shaped = (level.max(idle * 0.35)).clamp(0.0, 1.0).powf(0.68);
        let bar_h = (min_h + shaped * (max_h - min_h)).clamp(min_h, max_h);
        let x = (x0 + i as f32 * (bar_w + spacing)).round();
        let y = (cy - bar_h / 2.0).round();
        let radius = bar_w / 2.0;

        let mut color = mix(accent, rgba(1.0, 1.0, 1.0, 1.0), 0.06 + shaped * 0.10);
        color.a = 0.46 + shaped * 0.46;
        frame.fill(
            &rounded_rect(Point::new(x, y), Size::new(bar_w, bar_h), radius),
            color,
        );
    }
}

fn draw_waveform(frame: &mut Frame, area: DrawArea, bands: &[f32], theme: &Theme, color: Color) {
    let n = bands.len().max(2);
    let step = area.w / (n - 1) as f32;
    let cy = area.y + area.h / 2.0;
    let amp = area.h / 2.0;

    let path = Path::new(|b| {
        for (i, level) in bands.iter().enumerate() {
            let x = area.x + i as f32 * step;
            let phase = if i % 2 == 0 { -1.0 } else { 1.0 };
            let y = cy + phase * level.clamp(0.0, 1.0).powf(0.8) * amp;
            if i == 0 {
                b.move_to(Point::new(x, y));
            } else {
                b.line_to(Point::new(x, y));
            }
        }
    });

    frame.stroke(
        &path,
        Stroke::default()
            .with_color(color)
            .with_width(theme.overlay.bar_radius.max(1.6)),
    );
}

fn draw_level_bar(frame: &mut Frame, area: DrawArea, bands: &[f32], color: Color, muted: Color) {
    let level = bands
        .iter()
        .copied()
        .fold(0.0_f32, f32::max)
        .clamp(0.0, 1.0);
    let bar_h = area.h.clamp(4.0, 10.0);
    let y = area.y + (area.h - bar_h) / 2.0;
    let bg = rounded_rect(Point::new(area.x, y), Size::new(area.w, bar_h), bar_h / 2.0);
    frame.fill(&bg, muted);

    let fg_w = (area.w * level).max(bar_h);
    let fg = rounded_rect(
        Point::new(area.x, y),
        Size::new(fg_w.min(area.w), bar_h),
        bar_h / 2.0,
    );
    frame.fill(&fg, color);
}

fn draw_processing(frame: &mut Frame, area: DrawArea, phase: f32, accent: Color) {
    let cy = area.y + area.h / 2.0;
    let cx = area.x + area.w / 2.0;
    let dot_radius = 3.6;
    let spacing = 13.0;

    for i in 0..3 {
        let off = (i as f32 - 1.0) * spacing;
        let local_phase = phase + i as f32 * 0.7;
        let lift = ((local_phase.sin() + 1.0) / 2.0).powf(1.4);
        let alpha = 0.22 + 0.78 * lift;
        let mut color = accent;
        color.a = alpha;
        let center = Point::new((cx + off).round() + 0.5, cy.round() + 0.5);
        let mut halo = color;
        halo.a *= 0.16;
        frame.fill(&Path::circle(center, dot_radius + 4.0 + lift * 1.6), halo);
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
    let mut body = color;
    body.a *= 0.85;
    frame.fill(&cap, body);

    let mut gloss = rgba(1.0, 1.0, 1.0, 0.16 * color.a);
    gloss.a *= 0.8;
    frame.fill(
        &rounded_rect(
            Point::new(
                center.x - cap_w * 0.18,
                center.y - cap_h * 0.36 - size * 0.12,
            ),
            Size::new(cap_w * 0.22, cap_h * 0.42),
            cap_w * 0.11,
        ),
        gloss,
    );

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
    frame.stroke(&stand, Stroke::default().with_color(color).with_width(1.4));

    // Base
    let base = Path::new(|b| {
        b.move_to(Point::new(center.x - size * 0.3, center.y + size * 0.62));
        b.line_to(Point::new(center.x + size * 0.3, center.y + size * 0.62));
    });
    frame.stroke(&base, Stroke::default().with_color(color).with_width(1.4));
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
        builder.line_to(Point::new(
            top_left.x + size.width,
            top_left.y + size.height - r,
        ));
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
        return Color {
            r: 0.7,
            g: 0.7,
            b: 0.7,
            a: alpha,
        };
    }
    let r = u8::from_str_radix(&s[0..2], 16).unwrap_or(0) as f32 / 255.0;
    let g = u8::from_str_radix(&s[2..4], 16).unwrap_or(0) as f32 / 255.0;
    let b = u8::from_str_radix(&s[4..6], 16).unwrap_or(0) as f32 / 255.0;
    Color { r, g, b, a: alpha }
}

fn rgba(r: f32, g: f32, b: f32, a: f32) -> Color {
    Color { r, g, b, a }
}

fn mix(a: Color, b: Color, t: f32) -> Color {
    let t = t.clamp(0.0, 1.0);
    Color {
        r: a.r * (1.0 - t) + b.r * t,
        g: a.g * (1.0 - t) + b.g * t,
        b: a.b * (1.0 - t) + b.b * t,
        a: a.a * (1.0 - t) + b.a * t,
    }
}

fn resample_levels(src: &[f32], target: usize) -> Vec<f32> {
    if target == 0 {
        return Vec::new();
    }
    if src.is_empty() {
        return vec![0.0; target];
    }
    if src.len() == target {
        return src.to_vec();
    }

    let mut out = Vec::with_capacity(target);
    for i in 0..target {
        let pos = i as f32 * (src.len() - 1) as f32 / target.saturating_sub(1).max(1) as f32;
        let lo = pos.floor() as usize;
        let hi = (lo + 1).min(src.len() - 1);
        let t = pos - lo as f32;
        out.push(src[lo] * (1.0 - t) + src[hi] * t);
    }
    out
}
