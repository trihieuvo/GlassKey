//! Crisp vector icons, modifier state dots, and universal directional specular glass rim
//! drawn with `iced::widget::canvas` (works identically on `wgpu` and `tiny-skia`).

use iced::{
    Color, Element, Length, Point, Rectangle, Renderer, Size, Theme, border, mouse,
    widget::canvas::{self, Frame, Geometry, LineCap, LineJoin, Path, Stroke, gradient::Linear},
};

use crate::{message::Message, theme};

/// Universal directional 1.25 px white specular bevel rim + subtle top optical sheen.
pub fn glass_specular_rim<'a>(radius: f32) -> Element<'a, Message> {
    canvas::Canvas::new(GlassSpecularRimProgram { radius })
        .width(Length::Fill)
        .height(Length::Fill)
        .into()
}

struct GlassSpecularRimProgram {
    radius: f32,
}

impl canvas::Program<Message> for GlassSpecularRimProgram {
    type State = ();

    fn draw(
        &self,
        _state: &Self::State,
        renderer: &Renderer,
        _theme: &Theme,
        bounds: Rectangle,
        _cursor: mouse::Cursor,
    ) -> Vec<Geometry<Renderer>> {
        let mut frame = Frame::new(renderer, bounds.size());
        let w = bounds.width.max(2.0);
        let h = bounds.height.max(2.0);
        let r = self.radius.min(w * 0.5).min(h * 0.5);

        // Subtle top-edge optical glass sheen (fades to transparent over top 56 px)
        let sheen_h = 56.0_f32.min(h * 0.22);
        let sheen_rect = Path::rounded_rectangle(
            Point::new(1.0, 1.0),
            Size::new((w - 2.0).max(0.0), sheen_h),
            border::Radius {
                top_left: (r - 1.0).max(0.0),
                top_right: (r - 1.0).max(0.0),
                bottom_right: 0.0,
                bottom_left: 0.0,
            },
        );
        let sheen_grad = Linear::new(Point::new(0.0, 1.0), Point::new(0.0, 1.0 + sheen_h))
            .add_stop(0.0, theme::rgba(255, 255, 255, 0.06))
            .add_stop(0.35, theme::rgba(255, 255, 255, 0.02))
            .add_stop(1.0, theme::rgba(255, 255, 255, 0.0));
        frame.fill(&sheen_rect, sheen_grad);

        // Crisp 1 px top inner catch-light line
        if w > r * 2.0 + 4.0 {
            let top_catch = Path::line(Point::new(r * 0.85, 1.5), Point::new(w - r * 0.85, 1.5));
            let catch_grad = Linear::new(Point::new(r * 0.85, 1.5), Point::new(w - r * 0.85, 1.5))
                .add_stop(0.0, theme::rgba(255, 255, 255, 0.34))
                .add_stop(0.5, theme::rgba(255, 255, 255, 0.20))
                .add_stop(1.0, theme::rgba(255, 255, 255, 0.08));
            frame.stroke(
                &top_catch,
                Stroke {
                    style: canvas::Style::Gradient(catch_grad.into()),
                    width: 1.0,
                    line_cap: LineCap::Round,
                    ..Stroke::default()
                },
            );
        }

        // Directional 1.25 px specular bevel perimeter
        let rim_path = Path::rounded_rectangle(
            Point::new(0.65, 0.65),
            Size::new((w - 1.3).max(0.0), (h - 1.3).max(0.0)),
            border::Radius::new((r - 0.65).max(0.5)),
        );
        let rim_grad = Linear::new(Point::new(0.0, 0.0), Point::new(w, h))
            .add_stop(0.0, theme::rgba(255, 255, 255, 0.56))
            .add_stop(0.26, theme::rgba(255, 255, 255, 0.17))
            .add_stop(0.62, theme::rgba(255, 255, 255, 0.04))
            .add_stop(1.0, theme::rgba(255, 255, 255, 0.25));
        frame.stroke(
            &rim_path,
            Stroke {
                style: canvas::Style::Gradient(rim_grad.into()),
                width: 1.25,
                ..Stroke::default()
            },
        );

        vec![frame.into_geometry()]
    }
}

/// Crisp vector close (`✕`) icon.
pub fn close_icon<'a>(size: f32, color: Color) -> Element<'a, Message> {
    canvas::Canvas::new(CloseIconProgram { color })
        .width(Length::Fixed(size))
        .height(Length::Fixed(size))
        .into()
}

struct CloseIconProgram {
    color: Color,
}

impl canvas::Program<Message> for CloseIconProgram {
    type State = ();

    fn draw(
        &self,
        _state: &Self::State,
        renderer: &Renderer,
        _theme: &Theme,
        bounds: Rectangle,
        _cursor: mouse::Cursor,
    ) -> Vec<Geometry<Renderer>> {
        let mut frame = Frame::new(renderer, bounds.size());
        let s = bounds.width.min(bounds.height) / 24.0;
        let stroke = Stroke::default()
            .with_color(self.color)
            .with_width((1.9 * s).max(1.4))
            .with_line_cap(LineCap::Round);
        frame.stroke(
            &Path::line(Point::new(6.5 * s, 6.5 * s), Point::new(17.5 * s, 17.5 * s)),
            stroke,
        );
        frame.stroke(
            &Path::line(Point::new(17.5 * s, 6.5 * s), Point::new(6.5 * s, 17.5 * s)),
            stroke,
        );
        vec![frame.into_geometry()]
    }
}

/// Keys drawn as an icon instead of a font glyph, which varies between fonts.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum KeyGlyph {
    Backspace,
    Enter,
    Up,
    Down,
    Left,
    Right,
}

pub fn key_glyph(id: &str) -> Option<KeyGlyph> {
    Some(match id.strip_prefix("sym_").unwrap_or(id) {
        "backspace" => KeyGlyph::Backspace,
        "enter" => KeyGlyph::Enter,
        "up" => KeyGlyph::Up,
        "down" => KeyGlyph::Down,
        "left" => KeyGlyph::Left,
        "right" => KeyGlyph::Right,
        _ => return None,
    })
}

pub fn key_icon<'a>(glyph: KeyGlyph, size: f32, color: Color) -> Element<'a, Message> {
    canvas::Canvas::new(KeyIconProgram { glyph, color })
        .width(Length::Fixed(size))
        .height(Length::Fixed(size))
        .into()
}

struct KeyIconProgram {
    glyph: KeyGlyph,
    color: Color,
}

impl KeyIconProgram {
    /// Polylines on a 24×24 grid.
    fn lines(&self) -> &'static [&'static [(f32, f32)]] {
        match self.glyph {
            KeyGlyph::Backspace => &[
                &[(21.0, 6.0), (8.5, 6.0), (2.5, 12.0), (8.5, 18.0), (21.0, 18.0), (21.0, 6.0)],
                &[(11.5, 9.5), (16.5, 14.5)],
                &[(16.5, 9.5), (11.5, 14.5)],
            ],
            KeyGlyph::Enter => &[
                &[(19.0, 5.5), (19.0, 13.5), (5.0, 13.5)],
                &[(9.5, 9.0), (5.0, 13.5), (9.5, 18.0)],
            ],
            KeyGlyph::Up => &[&[(12.0, 19.0), (12.0, 5.0)], &[(6.0, 11.0), (12.0, 5.0), (18.0, 11.0)]],
            KeyGlyph::Down => &[&[(12.0, 5.0), (12.0, 19.0)], &[(6.0, 13.0), (12.0, 19.0), (18.0, 13.0)]],
            KeyGlyph::Left => &[&[(19.0, 12.0), (5.0, 12.0)], &[(11.0, 6.0), (5.0, 12.0), (11.0, 18.0)]],
            KeyGlyph::Right => &[&[(5.0, 12.0), (19.0, 12.0)], &[(13.0, 6.0), (19.0, 12.0), (13.0, 18.0)]],
        }
    }
}

impl canvas::Program<Message> for KeyIconProgram {
    type State = ();

    fn draw(
        &self,
        _state: &Self::State,
        renderer: &Renderer,
        _theme: &Theme,
        bounds: Rectangle,
        _cursor: mouse::Cursor,
    ) -> Vec<Geometry<Renderer>> {
        let mut frame = Frame::new(renderer, bounds.size());
        let s = bounds.width.min(bounds.height) / 24.0;
        let stroke = Stroke::default()
            .with_color(self.color)
            .with_width((2.0 * s).max(1.3))
            .with_line_cap(LineCap::Round)
            .with_line_join(LineJoin::Round);
        for line in self.lines() {
            let path = Path::new(|b| {
                for (i, (x, y)) in line.iter().enumerate() {
                    let at = Point::new(x * s, y * s);
                    if i == 0 { b.move_to(at) } else { b.line_to(at) }
                }
            });
            frame.stroke(&path, stroke);
        }
        vec![frame.into_geometry()]
    }
}

/// Crisp minimal globe icon for the Fcitx5 IM switcher pill.
pub fn globe_icon<'a>(size: f32, color: Color) -> Element<'a, Message> {
    canvas::Canvas::new(GlobeIconProgram { color })
        .width(Length::Fixed(size))
        .height(Length::Fixed(size))
        .into()
}

struct GlobeIconProgram {
    color: Color,
}

impl canvas::Program<Message> for GlobeIconProgram {
    type State = ();

    fn draw(
        &self,
        _state: &Self::State,
        renderer: &Renderer,
        _theme: &Theme,
        bounds: Rectangle,
        _cursor: mouse::Cursor,
    ) -> Vec<Geometry<Renderer>> {
        let mut frame = Frame::new(renderer, bounds.size());
        let s = bounds.width.min(bounds.height) / 24.0;
        let stroke = Stroke::default()
            .with_color(self.color)
            .with_width((1.85 * s).max(1.1))
            .with_line_cap(LineCap::Round);
        let center = Point::new(12.0 * s, 12.0 * s);
        frame.stroke(&Path::circle(center, 8.8 * s), stroke);
        frame.stroke(
            &Path::line(Point::new(3.4 * s, 12.0 * s), Point::new(20.6 * s, 12.0 * s)),
            stroke,
        );
        frame.stroke(
            &Path::line(Point::new(12.0 * s, 3.2 * s), Point::new(12.0 * s, 20.8 * s)),
            stroke,
        );
        frame.stroke(
            &Path::rounded_rectangle(
                Point::new(7.6 * s, 3.2 * s),
                Size::new(8.8 * s, 17.6 * s),
                border::Radius::new(4.4 * s),
            ),
            stroke,
        );
        vec![frame.into_geometry()]
    }
}

/// Subtle indicator dot distinguishing `Locked` (solid) from `OneShot` (hollow ring).
pub fn modifier_dot<'a>(solid: bool, color: Color) -> Element<'a, Message> {
    canvas::Canvas::new(ModifierDotProgram { solid, color })
        .width(Length::Fixed(10.0))
        .height(Length::Fixed(10.0))
        .into()
}

struct ModifierDotProgram {
    solid: bool,
    color: Color,
}

impl canvas::Program<Message> for ModifierDotProgram {
    type State = ();

    fn draw(
        &self,
        _state: &Self::State,
        renderer: &Renderer,
        _theme: &Theme,
        bounds: Rectangle,
        _cursor: mouse::Cursor,
    ) -> Vec<Geometry<Renderer>> {
        let mut frame = Frame::new(renderer, bounds.size());
        let center = Point::new(bounds.width * 0.5, bounds.height * 0.5);
        let r = bounds.width.min(bounds.height) * 0.34;
        let path = Path::circle(center, r);
        if self.solid {
            frame.fill(&path, self.color);
        } else {
            frame.stroke(&path, Stroke::default().with_color(self.color).with_width(1.35));
        }
        vec![frame.into_geometry()]
    }
}
