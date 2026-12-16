//! Small vector icons for the title bar, drawn on a canvas so they look the
//! same on every Windows font.

use iced::mouse;
use iced::widget::canvas::{self, Fill, Frame, Geometry, Path, Stroke};
use iced::{Color, Point, Rectangle, Renderer, Size, Theme};

#[derive(Clone, Copy)]
pub enum Glyph {
    /// A slim window with narrow strips.
    Compact,
    /// Two stacked windows: the window stays on top.
    Pin,
    /// A small window with a corner arrow (mini mode).
    Mini,
    /// A loudspeaker with sound waves (Windows sound).
    Speaker,
    /// A bookmark (presets).
    Bookmark,
    /// Three sliders (devices).
    Sliders,
    /// A half-filled disc (design).
    Disc,
    /// A music note (soundboard).
    Note,
    /// A microphone, a globe (browser), a gamepad and a speech bubble (chat):
    /// the symbols in the strip head.
    Mic,
    Globe,
    Pad,
    Chat,
    /// Window buttons: minimise, maximise, close.
    WinMin,
    WinMax,
    WinRestore,
    WinClose,
}

pub struct Icon {
    pub glyph: Glyph,
    pub color: Color,
    /// Drawn filled (the option is on).
    pub on: bool,
}

impl<M> canvas::Program<M> for Icon {
    type State = ();

    fn draw(
        &self,
        _state: &(),
        renderer: &Renderer,
        _theme: &Theme,
        bounds: Rectangle,
        cursor: mouse::Cursor,
    ) -> Vec<Geometry> {
        let mut f = Frame::new(renderer, bounds.size());
        // Designed on 16 x 16, centred in whatever the canvas offers.
        let window_button = matches!(
            self.glyph,
            Glyph::WinMin | Glyph::WinMax | Glyph::WinRestore | Glyph::WinClose
        );
        // Window buttons span the whole (wide) button: fixed size, white on hover.
        let k = if window_button {
            1.2
        } else {
            (bounds.width.min(bounds.height) / 16.0).max(0.1)
        };
        let hot = window_button && cursor.is_over(bounds);
        let color = if hot && matches!(self.glyph, Glyph::WinClose) {
            Color::WHITE
        } else {
            self.color
        };
        let ox = (bounds.width - 16.0 * k) / 2.0;
        let oy = (bounds.height - 16.0 * k) / 2.0;
        let p = |x: f32, y: f32| Point::new(ox + x * k, oy + y * k);
        let line = Stroke::default()
            .with_color(color)
            .with_width(if window_button { 1.7 } else { 1.5 } * k)
            .with_line_cap(canvas::LineCap::Round)
            .with_line_join(canvas::LineJoin::Round);
        match self.glyph {
            Glyph::Compact => {
                let frame = Path::rounded_rectangle(
                    p(1.5, 2.5),
                    Size::new(13.0 * k, 11.0 * k),
                    (2.0 * k).into(),
                );
                f.stroke(&frame, line);
                for x in [5.0, 9.0] {
                    let bar = Path::rounded_rectangle(
                        p(x, 5.5),
                        Size::new(2.0 * k, 5.0 * k),
                        (1.0 * k).into(),
                    );
                    f.fill(&bar, Fill::from(self.color));
                }
            }
            Glyph::Pin => {
                // Two windows: the front one stays on top of the one behind.
                let mut dim = self.color;
                dim.a *= 0.6;
                let back = Path::new(|b| {
                    b.move_to(p(2.2, 5.0));
                    b.line_to(p(2.2, 12.3));
                    b.line_to(p(3.2, 13.3));
                    b.line_to(p(10.0, 13.3));
                });
                f.stroke(&back, line.with_color(dim));
                let front = Path::rounded_rectangle(
                    p(5.5, 2.0),
                    Size::new(9.0 * k, 7.5 * k),
                    (1.8 * k).into(),
                );
                if self.on {
                    f.fill(&front, Fill::from(self.color));
                }
                f.stroke(&front, line);
            }
            Glyph::Mini => {
                let frame = Path::rounded_rectangle(
                    p(2.0, 2.0),
                    Size::new(12.0 * k, 12.0 * k),
                    (2.0 * k).into(),
                );
                f.stroke(&frame, line);
                let inner = Path::rounded_rectangle(
                    p(8.0, 8.0),
                    Size::new(4.5 * k, 4.5 * k),
                    (1.0 * k).into(),
                );
                f.fill(&inner, Fill::from(self.color));
            }
            Glyph::Speaker => {
                // Cabinet with a cone, and two waves.
                let body = Path::new(|b| {
                    b.move_to(p(1.5, 6.0));
                    b.line_to(p(4.5, 6.0));
                    b.line_to(p(8.5, 2.5));
                    b.line_to(p(8.5, 13.5));
                    b.line_to(p(4.5, 10.0));
                    b.line_to(p(1.5, 10.0));
                    b.close();
                });
                if self.on {
                    f.fill(&body, Fill::from(self.color));
                }
                f.stroke(&body, line);
                for (r, a) in [(2.6_f32, 1.0_f32), (5.2, 0.7)] {
                    let wave = Path::new(|b| {
                        b.arc(canvas::path::Arc {
                            center: p(8.5, 8.0),
                            radius: r * k,
                            start_angle: iced::Radians(-0.9),
                            end_angle: iced::Radians(0.9),
                        });
                    });
                    let mut c = self.color;
                    c.a *= a;
                    f.stroke(&wave, line.with_color(c));
                }
            }
            Glyph::Bookmark => {
                let mark = Path::new(|b| {
                    b.move_to(p(3.8, 2.0));
                    b.line_to(p(12.2, 2.0));
                    b.line_to(p(12.2, 14.0));
                    b.line_to(p(8.0, 10.4));
                    b.line_to(p(3.8, 14.0));
                    b.close();
                });
                f.stroke(&mark, line);
            }
            Glyph::Sliders => {
                for (x, y) in [(3.0, 9.0), (8.0, 4.5), (13.0, 10.5)] {
                    let rail = Path::line(p(x, 1.5), p(x, 14.5));
                    f.stroke(&rail, line);
                    let knob = Path::rounded_rectangle(
                        p(x - 2.2, y),
                        Size::new(4.4 * k, 3.4 * k),
                        (1.2 * k).into(),
                    );
                    f.fill(&knob, Fill::from(self.color));
                }
            }
            Glyph::Note => {
                let head = Path::circle(p(5.2, 12.0), 2.6 * k);
                f.fill(&head, Fill::from(self.color));
                f.stroke(&Path::line(p(7.8, 12.0), p(7.8, 2.8)), line);
                let flag = Path::new(|b| {
                    b.move_to(p(7.8, 2.8));
                    b.bezier_curve_to(p(10.5, 3.5), p(12.5, 5.0), p(12.0, 8.0));
                });
                f.stroke(&flag, line);
            }
            Glyph::Mic => {
                let capsule = Path::rounded_rectangle(
                    p(6.0, 1.5),
                    Size::new(4.0 * k, 7.0 * k),
                    (2.0 * k).into(),
                );
                f.stroke(&capsule, line);
                let cradle = Path::new(|b| {
                    b.arc(canvas::path::Arc {
                        center: p(8.0, 8.0),
                        radius: 4.6 * k,
                        start_angle: iced::Radians(0.0),
                        end_angle: iced::Radians(std::f32::consts::PI),
                    });
                });
                f.stroke(&cradle, line);
                f.stroke(&Path::line(p(8.0, 12.6), p(8.0, 14.5)), line);
                f.stroke(&Path::line(p(5.5, 14.5), p(10.5, 14.5)), line);
            }
            Glyph::Globe => {
                f.stroke(&Path::circle(p(8.0, 8.0), 6.3 * k), line);
                f.stroke(&Path::line(p(1.8, 8.0), p(14.2, 8.0)), line);
                let meridian = Path::new(|b| {
                    b.move_to(p(8.0, 1.8));
                    b.bezier_curve_to(p(11.6, 4.6), p(11.6, 11.4), p(8.0, 14.2));
                    b.bezier_curve_to(p(4.4, 11.4), p(4.4, 4.6), p(8.0, 1.8));
                });
                f.stroke(&meridian, line);
            }
            Glyph::Pad => {
                let body = Path::rounded_rectangle(
                    p(1.5, 4.5),
                    Size::new(13.0 * k, 7.5 * k),
                    (3.7 * k).into(),
                );
                f.stroke(&body, line);
                f.stroke(&Path::line(p(4.2, 8.2), p(7.4, 8.2)), line);
                f.stroke(&Path::line(p(5.8, 6.6), p(5.8, 9.8)), line);
                for (x, y) in [(10.4, 7.2), (12.2, 9.2)] {
                    f.fill(&Path::circle(p(x, y), 0.95 * k), Fill::from(self.color));
                }
            }
            Glyph::Chat => {
                let bubble = Path::new(|b| {
                    b.move_to(p(2.0, 3.0));
                    b.line_to(p(14.0, 3.0));
                    b.line_to(p(14.0, 11.0));
                    b.line_to(p(7.2, 11.0));
                    b.line_to(p(4.0, 14.0));
                    b.line_to(p(4.0, 11.0));
                    b.line_to(p(2.0, 11.0));
                    b.close();
                });
                f.stroke(&bubble, line);
            }
            Glyph::WinMin => {
                f.stroke(&Path::line(p(3.0, 8.0), p(13.0, 8.0)), line);
            }
            Glyph::WinMax => {
                let frame = Path::rounded_rectangle(
                    p(3.2, 3.2),
                    Size::new(9.6 * k, 9.6 * k),
                    (1.6 * k).into(),
                );
                f.stroke(&frame, line);
            }
            Glyph::WinRestore => {
                // Two overlapping squares, as Windows draws it.
                let back = Path::new(|b| {
                    b.move_to(p(5.6, 5.0));
                    b.line_to(p(5.6, 3.2));
                    b.line_to(p(12.8, 3.2));
                    b.line_to(p(12.8, 10.4));
                    b.line_to(p(11.0, 10.4));
                });
                f.stroke(&back, line);
                let front = Path::rounded_rectangle(
                    p(3.2, 5.6),
                    Size::new(7.2 * k, 7.2 * k),
                    (1.2 * k).into(),
                );
                f.stroke(&front, line);
            }
            Glyph::WinClose => {
                f.stroke(&Path::line(p(3.5, 3.5), p(12.5, 12.5)), line);
                f.stroke(&Path::line(p(12.5, 3.5), p(3.5, 12.5)), line);
            }
            Glyph::Disc => {
                let ring = Path::circle(p(8.0, 8.0), 6.3 * k);
                f.stroke(&ring, line);
                let half = Path::new(|b| {
                    b.arc(canvas::path::Arc {
                        center: p(8.0, 8.0),
                        radius: 6.3 * k,
                        start_angle: iced::Radians(-std::f32::consts::FRAC_PI_2),
                        end_angle: iced::Radians(std::f32::consts::FRAC_PI_2),
                    });
                    b.close();
                });
                f.fill(&half, Fill::from(self.color));
            }
        }
        vec![f.into_geometry()]
    }
}

/// The symbol for a strip: by what its name says it is.
pub fn glyph_for(label: &str, program: bool) -> Glyph {
    let l = label.to_lowercase();
    let has = |words: &[&str]| words.iter().any(|w| l.contains(w));
    if has(&["mikro", "mic", "headset", "line in", "aufnahme"]) {
        Glyph::Mic
    } else if has(&[
        "brave", "chrome", "firefox", "edge", "opera", "vivaldi", "browser", "safari",
    ]) {
        Glyph::Globe
    } else if has(&[
        "steam",
        "epic",
        "battle",
        "origin",
        "game",
        "minecraft",
        "valorant",
        "league",
        "wow",
    ]) {
        Glyph::Pad
    } else if has(&[
        "discord",
        "teams",
        "zoom",
        "skype",
        "telegram",
        "whatsapp",
        "teamspeak",
        "slack",
        "signal",
    ]) {
        Glyph::Chat
    } else if program {
        Glyph::Speaker
    } else {
        Glyph::Mic
    }
}
