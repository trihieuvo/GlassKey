//! Pure Achromatic Optical Liquid Glass UI view, state updates, and runner entry points.

use std::time::Instant;

use glasskey_core::{KeyDef, KeyKind, Layer, ModState, Modifier, OskState, layout::rows};
use iced::{
    Alignment, Color, Element, Font, Length, Padding, Task, Theme, font,
    widget::{button, column, container, row, stack, text},
};

use crate::{
    icons,
    io::{self, IoHandle},
    layer_host,
    message::{DaemonStatus, ImInfo, Message, RenderCaps},
    theme::{self, KeyStyleKind},
};

const FONT_MEDIUM: Font = Font {
    weight: font::Weight::Medium,
    ..Font::DEFAULT
};
const FONT_SEMIBOLD: Font = Font {
    weight: font::Weight::Semibold,
    ..Font::DEFAULT
};
const FONT_BOLD: Font = Font {
    weight: font::Weight::Bold,
    ..Font::DEFAULT
};

pub struct GlassKeyUi {
    osk: OskState,
    im: Option<ImInfo>,
    daemon_status: DaemonStatus,
    render_caps: RenderCaps,
    io: Option<IoHandle>,
    layer_shell_mode: bool,
}

impl GlassKeyUi {
    fn new(layer_shell_mode: bool) -> Self {
        let daemon_status = if io::is_no_daemon() {
            DaemonStatus::Preview
        } else {
            DaemonStatus::Connecting
        };
        Self {
            osk: OskState::new(),
            im: None,
            daemon_status,
            render_caps: RenderCaps {
                is_gpu: false,
                blur_available: false,
            },
            io: io::handle(),
            layer_shell_mode,
        }
    }

    fn new_floating() -> Self {
        Self::new(false)
    }

    fn new_layer_shell() -> Self {
        Self::new(true)
    }
}

fn update(ui: &mut GlassKeyUi, message: Message) -> Task<Message> {
    match message {
        Message::KeyPressed(r, c) => {
            let events = ui.osk.press_key(r, c, Instant::now());
            if !events.is_empty()
                && let Some(io) = ui.io.as_ref()
            {
                io.send_keys(events);
            }
            Task::none()
        }
        Message::SwitchLayer(layer) => {
            ui.osk.set_layer(layer);
            Task::none()
        }
        Message::CycleInputMethod => {
            if let Some(io) = ui.io.as_ref() {
                io.cycle_im();
            }
            Task::none()
        }
        Message::CloseRequested | Message::RemoteClose => {
            ui.osk.reset_modifiers();
            if let Some(io) = ui.io.as_ref() {
                io.shutdown_sync();
            }
            iced::exit()
        }
        Message::RenderCaps(caps) => {
            ui.render_caps = caps;
            Task::none()
        }
        Message::DaemonStatus(status) => {
            ui.daemon_status = status;
            Task::none()
        }
        Message::FcitxChanged(info) => {
            ui.im = info;
            Task::none()
        }
    }
}

fn subscription(_ui: &GlassKeyUi) -> iced::Subscription<Message> {
    iced::Subscription::batch([
        io::subscription(),
        iced::window::close_requests().map(|_| Message::RemoteClose),
    ])
}

fn layer_style(_ui: &GlassKeyUi, _theme: &Theme) -> iced::theme::Style {
    iced::theme::Style {
        background_color: Color::TRANSPARENT,
        text_color: theme::TEXT_PRIMARY,
    }
}

fn app_theme(_ui: &GlassKeyUi) -> Theme {
    Theme::Dark
}

fn window_title(_ui: &GlassKeyUi) -> String {
    "GlassKey".to_owned()
}

fn view(ui: &GlassKeyUi) -> Element<'_, Message> {
    let is_gpu = ui.layer_shell_mode && ui.render_caps.is_gpu;
    let blur_active = is_gpu && ui.render_caps.blur_available;

    let top_bar = utility_bar(ui);
    let key_grid = key_grid(ui);

    let inner_content = column![top_bar, key_grid]
        .spacing(theme::SECTION_GAP)
        .width(Length::Fill)
        .height(Length::Fill);

    let dock_inner = container(inner_content)
        .padding(theme::DOCK_PAD)
        .width(Length::Fill)
        .height(Length::Fill)
        .style(theme::dock_inner_style(blur_active));

    let dock_layered: Element<'_, Message> = stack![
        dock_inner,
        PassiveOverlay::new(icons::glass_specular_rim(theme::RADIUS_DOCK)),
    ]
    .width(Length::Fill)
    .height(Length::Fill)
    .into();

    let dock = container(dock_layered)
        .width(Length::Fill)
        .height(Length::Fill)
        .style(theme::dock_outer_style(is_gpu));

    let outer_pad = if is_gpu {
        Padding {
            top: theme::SHADOW_PAD_TOP,
            right: theme::SHADOW_PAD_RIGHT,
            bottom: theme::SHADOW_PAD_BOTTOM,
            left: theme::SHADOW_PAD_LEFT,
        }
    } else {
        Padding::ZERO
    };

    container(dock)
        .width(Length::Fill)
        .height(Length::Fill)
        .padding(outer_pad)
        .style(|_theme| container::Style {
            background: None,
            text_color: Some(theme::TEXT_PRIMARY),
            ..container::Style::default()
        })
        .into()
}

fn utility_bar(ui: &GlassKeyUi) -> Element<'_, Message> {
    // Left slot: subtle GlassKey brand + Fcitx5 IM switcher + compact offline/preview banner
    let brand = text("GlassKey")
        .size(12.5)
        .font(FONT_SEMIBOLD)
        .color(theme::TEXT_MUTED);

    let mut left = row![brand].spacing(8.0).align_y(Alignment::Center);

    if let Some(im) = ui.im.as_ref() {
        let im_btn = button(
            row![
                icons::globe_icon(13.0, theme::TEXT_SECONDARY),
                text(&im.label).size(12.0).font(FONT_MEDIUM),
            ]
            .spacing(5.0)
            .align_y(Alignment::Center),
        )
        .padding([4.0, 9.0])
        .style(theme::utility_pill_style(false))
        .on_press(Message::CycleInputMethod);
        left = left.push(im_btn);
    }

    match &ui.daemon_status {
        DaemonStatus::Offline(_) => {
            let banner = container(text("glasskeyd offline").size(11.0).font(FONT_MEDIUM))
                .padding([3.0, 8.0])
                .style(theme::status_banner_style(false));
            left = left.push(banner);
        }
        DaemonStatus::Preview => {
            let banner = container(text("preview").size(11.0).font(FONT_MEDIUM))
                .padding([3.0, 8.0])
                .style(theme::status_banner_style(true));
            left = left.push(banner);
        }
        DaemonStatus::Connecting | DaemonStatus::Online => {}
    }

    // Center slot: recessed smoked track layer switcher (ABC | SYM & Fn)
    let layer = ui.osk.layer();
    let abc_btn = button(text("ABC").size(12.0).font(FONT_SEMIBOLD))
        .padding([4.0, 12.0])
        .style(theme::segment_button_style(layer == Layer::Main))
        .on_press(Message::SwitchLayer(Layer::Main));

    let sym_btn = button(text("SYM & Fn").size(12.0).font(FONT_SEMIBOLD))
        .padding([4.0, 12.0])
        .style(theme::segment_button_style(layer == Layer::SymFn))
        .on_press(Message::SwitchLayer(Layer::SymFn));

    let switcher = container(row![abc_btn, sym_btn].spacing(3.0).align_y(Alignment::Center))
        .padding(3.0)
        .style(theme::segmented_track_style);

    // Right slot: active sticky modifier pills + subtle glass close button
    let mut right = row![].spacing(6.0).align_y(Alignment::Center);
    for modifier in ui.osk.active_modifiers() {
        let locked = ui.osk.mod_state(modifier) == ModState::Locked;
        let name = match modifier {
            Modifier::Ctrl => "Ctrl",
            Modifier::Alt => "Alt",
            Modifier::Super => "Super",
            Modifier::Shift => "Shift",
        };
        let badge = container(text(name).size(11.0).font(FONT_SEMIBOLD))
            .padding([3.0, 7.0])
            .style(theme::mod_badge_style(locked));
        right = right.push(badge);
    }

    let close_btn = button(icons::close_icon(14.0, theme::TEXT_SECONDARY))
        .width(Length::Fixed(30.0))
        .height(Length::Fixed(28.0))
        .padding(0.0)
        .style(theme::utility_pill_style(true))
        .on_press(Message::CloseRequested);
    right = right.push(close_btn);

    let left_wrap = container(left)
        .width(Length::FillPortion(1))
        .align_x(Alignment::Start)
        .align_y(Alignment::Center);
    let center_wrap = container(switcher)
        .width(Length::Shrink)
        .align_x(Alignment::Center)
        .align_y(Alignment::Center);
    let right_wrap = container(right)
        .width(Length::FillPortion(1))
        .align_x(Alignment::End)
        .align_y(Alignment::Center);

    row![left_wrap, center_wrap, right_wrap]
        .width(Length::Fill)
        .height(Length::Fixed(theme::TOP_BAR_HEIGHT))
        .align_y(Alignment::Center)
        .into()
}

fn key_grid(ui: &GlassKeyUi) -> Element<'_, Message> {
    let shift_active = ui.osk.is_shift_active();
    let caps_lock = ui.osk.caps_lock();
    let layer_rows = rows(ui.osk.layer());

    let mut col = column![]
        .spacing(theme::ROW_GAP)
        .width(Length::Fill)
        .height(Length::Fill);

    for (r_idx, key_row) in layer_rows.iter().enumerate() {
        let mut r = row![]
            .spacing(theme::KEY_GAP)
            .width(Length::Fill)
            .height(Length::Fill);

        for (c_idx, key_def) in key_row.iter().enumerate() {
            r = r.push(keycap_widget(ui, r_idx, c_idx, key_def, shift_active, caps_lock));
        }
        col = col.push(r);
    }

    col.into()
}

fn keycap_widget<'a>(
    ui: &'a GlassKeyUi,
    row_idx: usize,
    col_idx: usize,
    key: &'static KeyDef,
    shift_active: bool,
    caps_lock: bool,
) -> Element<'a, Message> {
    let (style_kind, indicator_solid) = match key.kind {
        KeyKind::Modifier(m) => match ui.osk.mod_state(m) {
            ModState::Off => (KeyStyleKind::Special, None),
            ModState::OneShot => (KeyStyleKind::ActiveCrystal, Some(false)),
            ModState::Locked => (KeyStyleKind::ActiveCrystal, Some(true)),
        },
        KeyKind::CapsLock => {
            if caps_lock {
                (KeyStyleKind::ActiveCrystal, Some(true))
            } else {
                (KeyStyleKind::Special, None)
            }
        }
        KeyKind::SwitchLayer(_) | KeyKind::Chord(_) => (KeyStyleKind::Special, None),
        KeyKind::ShiftedKey(_) => (KeyStyleKind::Alpha, None),
        KeyKind::Key(_) => {
            if is_special_key_id(key.id) {
                (KeyStyleKind::Special, None)
            } else {
                (KeyStyleKind::Alpha, None)
            }
        }
    };

    let active_crystal = style_kind == KeyStyleKind::ActiveCrystal;
    let primary_color = if active_crystal {
        theme::ON_CRYSTAL
    } else if style_kind == KeyStyleKind::Special {
        theme::TEXT_SECONDARY
    } else {
        theme::TEXT_PRIMARY
    };

    let (primary_label, hint_label) = format_key_labels(key, shift_active, caps_lock);
    let font_size = key_font_size(key, &primary_label);

    let main_text = container(
        text(primary_label)
            .size(font_size)
            .font(if active_crystal {
                FONT_BOLD
            } else if style_kind == KeyStyleKind::Alpha {
                FONT_MEDIUM
            } else {
                FONT_SEMIBOLD
            })
            .color(primary_color),
    )
    .width(Length::Fill)
    .height(Length::Fill)
    .align_x(Alignment::Center)
    .align_y(Alignment::Center);

    let content: Element<'a, Message> = if let Some(solid) = indicator_solid {
        let dot = container(icons::modifier_dot(solid, theme::ON_CRYSTAL))
            .width(Length::Fill)
            .height(Length::Fill)
            .padding(Padding {
                top: 4.0,
                right: 5.0,
                bottom: 0.0,
                left: 0.0,
            })
            .align_x(Alignment::End)
            .align_y(Alignment::Start);
        stack![main_text, dot].into()
    } else if let Some(hint) = hint_label {
        let secondary = container(
            text(hint)
                .size(10.0)
                .font(FONT_MEDIUM)
                .color(theme::TEXT_HINT),
        )
        .width(Length::Fill)
        .height(Length::Fill)
        .padding(Padding {
            top: 3.0,
            right: 5.0,
            bottom: 0.0,
            left: 0.0,
        })
        .align_x(Alignment::End)
        .align_y(Alignment::Start);
        stack![main_text, secondary].into()
    } else {
        main_text.into()
    };

    button(content)
        .width(Length::FillPortion(key.width_units))
        .height(Length::Fill)
        .padding(0.0)
        .style(theme::key_button_style(style_kind))
        .on_press(Message::KeyPressed(row_idx, col_idx))
        .into()
}

fn is_special_key_id(id: &str) -> bool {
    matches!(
        id,
        "backspace"
            | "sym_backspace"
            | "tab"
            | "enter"
            | "esc"
            | "sym_esc"
            | "del"
            | "ins"
            | "home"
            | "end"
            | "pgup"
            | "pgdn"
            | "prtsc"
            | "up"
            | "down"
            | "left"
            | "right"
            | "sym_up"
            | "sym_down"
            | "sym_left"
            | "sym_right"
            | "f1"
            | "f2"
            | "f3"
            | "f4"
            | "f5"
            | "f6"
            | "f7"
            | "f8"
            | "f9"
            | "f10"
            | "f11"
            | "f12"
    )
}

fn format_key_labels(
    key: &'static KeyDef,
    shift_active: bool,
    caps_lock: bool,
) -> (String, Option<&'static str>) {
    if let Some(shift_label) = key.shift_label {
        if shift_active {
            return (shift_label.to_owned(), Some(key.label));
        }
        return (key.label.to_owned(), Some(shift_label));
    }

    if matches!(key.kind, KeyKind::Key(_))
        && key.label.len() == 1
        && key.label.as_bytes()[0].is_ascii_alphabetic()
    {
        let upper = shift_active ^ caps_lock;
        let label = if upper {
            key.label.to_ascii_uppercase()
        } else {
            key.label.to_ascii_lowercase()
        };
        return (label, None);
    }

    (key.label.to_owned(), None)
}

fn key_font_size(key: &KeyDef, label: &str) -> f32 {
    if key.id == "backspace" || key.id == "sym_backspace" || key.id == "enter" {
        16.0
    } else if label.chars().count() == 1 {
        14.5
    } else if label.chars().count() <= 4 {
        12.0
    } else {
        11.5
    }
}

/// Pure visual overlay wrapper guaranteeing zero pointer/touch interception
/// (used for the directional specular glass bevel rim).
struct PassiveOverlay<'a, Msg> {
    inner: Element<'a, Msg>,
}

impl<'a, Msg> PassiveOverlay<'a, Msg> {
    fn new(inner: impl Into<Element<'a, Msg>>) -> Self {
        Self {
            inner: inner.into(),
        }
    }
}

impl<Msg> iced_core::Widget<Msg, Theme, iced_renderer::Renderer> for PassiveOverlay<'_, Msg> {
    fn tag(&self) -> iced_core::widget::tree::Tag {
        self.inner.as_widget().tag()
    }

    fn state(&self) -> iced_core::widget::tree::State {
        self.inner.as_widget().state()
    }

    fn children(&self) -> Vec<iced_core::widget::Tree> {
        vec![iced_core::widget::Tree::new(&self.inner)]
    }

    fn diff(&self, tree: &mut iced_core::widget::Tree) {
        tree.diff_children(std::slice::from_ref(&self.inner));
    }

    fn size(&self) -> iced::Size<Length> {
        self.inner.as_widget().size()
    }

    fn layout(
        &mut self,
        tree: &mut iced_core::widget::Tree,
        renderer: &iced_renderer::Renderer,
        limits: &iced_core::layout::Limits,
    ) -> iced_core::layout::Node {
        self.inner
            .as_widget_mut()
            .layout(&mut tree.children[0], renderer, limits)
    }

    fn mouse_interaction(
        &self,
        _tree: &iced_core::widget::Tree,
        _layout: iced_core::Layout<'_>,
        _cursor: iced_core::mouse::Cursor,
        _viewport: &iced::Rectangle,
        _renderer: &iced_renderer::Renderer,
    ) -> iced_core::mouse::Interaction {
        iced_core::mouse::Interaction::None
    }

    fn draw(
        &self,
        tree: &iced_core::widget::Tree,
        renderer: &mut iced_renderer::Renderer,
        theme: &Theme,
        style: &iced_core::renderer::Style,
        layout: iced_core::Layout<'_>,
        cursor: iced_core::mouse::Cursor,
        viewport: &iced::Rectangle,
    ) {
        self.inner.as_widget().draw(
            &tree.children[0],
            renderer,
            theme,
            style,
            layout,
            cursor,
            viewport,
        );
    }
}

impl<'a, Msg: 'a> From<PassiveOverlay<'a, Msg>> for Element<'a, Msg> {
    fn from(overlay: PassiveOverlay<'a, Msg>) -> Self {
        Element::new(overlay)
    }
}

/// Floating-window entry point (GNOME, X11, VMs, or `--backend floating`).
pub fn run_floating() -> Result<(), String> {
    iced::application(GlassKeyUi::new_floating, update, view)
        .title(window_title)
        .theme(app_theme)
        .style(layer_style)
        .subscription(subscription)
        .window(iced::window::Settings {
            size: iced::Size::new(theme::FLOATING_WIDTH, theme::DOCK_HEIGHT),
            resizable: true,
            decorations: false,
            transparent: true,
            exit_on_close_request: false,
            ..iced::window::Settings::default()
        })
        .run()
        .map_err(|err| err.to_string())
}

/// Layer-shell entry point for Wayland compositors supporting `wlr-layer-shell`.
pub fn run_layer_shell() -> Result<(), String> {
    layer_host::run(layer_host::HostConfig {
        namespace: "glasskey-ui",
        boot: GlassKeyUi::new_layer_shell,
        update,
        view,
        subscription,
        style: layer_style,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn find_key(layer: Layer, id: &str) -> &'static KeyDef {
        rows(layer)
            .iter()
            .flat_map(|row| row.iter())
            .find(|k| k.id == id)
            .expect("key should exist")
    }

    #[test]
    fn letter_case_follows_shift_xor_capslock() {
        let q = find_key(Layer::Main, "q");
        assert_eq!(format_key_labels(q, false, false), ("q".into(), None));
        assert_eq!(format_key_labels(q, true, false), ("Q".into(), None));
        assert_eq!(format_key_labels(q, false, true), ("Q".into(), None));
        assert_eq!(format_key_labels(q, true, true), ("q".into(), None));
    }

    #[test]
    fn shifted_punctuation_swaps_primary_and_hint_labels() {
        let one = find_key(Layer::Main, "1");
        assert_eq!(format_key_labels(one, false, false), ("1".into(), Some("!")));
        assert_eq!(format_key_labels(one, true, false), ("!".into(), Some("1")));
    }

    #[test]
    fn special_and_alpha_keys_classify_cleanly() {
        assert!(is_special_key_id("backspace"));
        assert!(is_special_key_id("enter"));
        assert!(is_special_key_id("left"));
        assert!(is_special_key_id("f12"));
        assert!(!is_special_key_id("a"));
        assert!(!is_special_key_id("space"));
        assert!(!is_special_key_id("1"));
    }
}
