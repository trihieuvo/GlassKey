//! Pure Achromatic Optical Liquid Glass UI view, state updates, and runner entry points.

use std::{sync::Arc, time::Instant};

use glasskey_core::{
    KeyDef, KeyKind, Layer, ModState, Modifier, OskState,
    keymap::{KEY_BACKSPACE, KEY_ENTER, KEY_SPACE},
    layout::rows,
};
use iced::{
    Alignment, Color, Element, Font, Length, Padding, Task, Theme, Vector, font,
    widget::{button, column, container, rich_text, row, span, stack, text},
};

use crate::{
    backdrop::BackdropImage,
    cli::OutputTarget,
    fcitx,
    gamepad::PadAction,
    glass::{self, Area, GlassScene, GlassShape, Glide, Material, Pulse, Reveal, Spring},
    icons,
    io::{self, IoHandle},
    layer_host,
    message::{DaemonStatus, ImInfo, Message, RenderCaps},
    preview::{PreviewLine, PreviewState},
    repeat::{self, PointerSource, RepeatSource, RepeatState, RepeatTarget},
    surface::{self, Glass, Group, Mark, Slide},
    theme::{self, KeyStyleKind, KeyVisual},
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

/// What is holding a key down.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Holder {
    Pointer(PointerSource),
    Pad(PadAction),
}

/// A key that is pressed, or still settling from it.
struct KeyPulse {
    key: (Layer, usize, usize),
    by: Holder,
    pulse: Pulse,
}

pub struct GlassAnim {
    /// Slides the dock in from below the screen edge and back.
    reveal: Reveal,
    /// Opacity of the key labels: they dissolve in after a layer switch.
    label_fade: Spring,
    /// The gamepad cursor.
    cursor: Glide,
    pulses: Vec<KeyPulse>,
    last_tick: Option<Instant>,
}

impl GlassAnim {
    fn new() -> Self {
        Self {
            reveal: Reveal::shown(),
            label_fade: Spring::new(1.0, 30.0, 1.0),
            cursor: Glide::new(),
            pulses: Vec::new(),
            last_tick: None,
        }
    }

    /// The glass stays put on a layer switch: only the labels fade in, and the
    /// cursor is on its new key at once instead of flying there by itself.
    fn layer_changed(&mut self) {
        if glass::motion_enabled() {
            self.label_fade.snap_to(0.0);
            self.label_fade.set_target(1.0);
        }
        self.pulses.clear();
        self.cursor.clear();
    }

    fn press(&mut self, key: (Layer, usize, usize), by: Holder) {
        if let Some(p) = self.pulses.iter_mut().find(|p| p.key == key) {
            // An auto-repeating key simply stays down.
            if !(p.by == by && p.pulse.is_held()) {
                p.by = by;
                p.pulse.press();
            }
            return;
        }
        self.pulses.push(KeyPulse { key, by, pulse: Pulse::hold() });
    }

    fn release(&mut self, matches: impl Fn(Holder) -> bool) {
        for p in self.pulses.iter_mut().filter(|p| matches(p.by)) {
            p.pulse.release();
        }
    }

    fn pulse(&self, key: (Layer, usize, usize)) -> Option<&Pulse> {
        self.pulses.iter().find(|p| p.key == key).map(|p| &p.pulse)
    }

    pub fn is_animating(&self) -> bool {
        self.reveal.is_animating()
            || !self.label_fade.is_settled()
            || self.cursor.is_animating()
            || self.pulses.iter().any(|p| p.pulse.is_animating())
    }

    fn step(&mut self, now: Instant, ready: bool) {
        let dt = self
            .last_tick
            .map_or(1.0 / 120.0, |prev| now.saturating_duration_since(prev).as_secs_f32())
            .clamp(0.0, 0.05);
        self.last_tick = Some(now);
        let dt = glass::motion_dt(dt);
        self.reveal.step(dt, ready);
        self.label_fade.step(dt);
        self.cursor.step(dt);
        self.pulses.retain_mut(|p| {
            p.pulse.step(dt);
            p.pulse.is_alive()
        });
        if !self.is_animating() {
            self.last_tick = None;
        }
    }
}

pub struct GlassKeyUi {
    osk: OskState,
    repeat: RepeatState,
    im: Option<ImInfo>,
    daemon_status: DaemonStatus,
    render_caps: RenderCaps,
    backdrop: Option<Arc<BackdropImage>>,
    capture_started: bool,
    anim: GlassAnim,
    io: Option<IoHandle>,
    layer_shell_mode: bool,
    gamepad_focus_visible: bool,
    preview: PreviewState,
}

impl GlassKeyUi {
    fn new(layer_shell_mode: bool) -> Self {
        let mut anim = GlassAnim::new();
        if layer_shell_mode && layer_host::prefers_gpu_backend() {
            anim.reveal = Reveal::hidden();
        }
        let daemon_status = if io::is_no_daemon() {
            DaemonStatus::Preview
        } else {
            DaemonStatus::Connecting
        };
        Self {
            osk: OskState::new(),
            repeat: RepeatState::new(),
            im: None,
            daemon_status,
            render_caps: RenderCaps {
                is_gpu: false,
                blur_available: false,
                surface_w: 0.0,
                surface_h: 0.0,
            },
            backdrop: None,
            capture_started: false,
            anim,
            io: io::handle(),
            layer_shell_mode,
            gamepad_focus_visible: false,
            preview: PreviewState::new(),
        }
    }

    fn new_floating() -> Self {
        Self::new(false)
    }

    fn new_layer_shell() -> Self {
        Self::new(true)
    }
}

/// Presses a key on screen; the CPU path has its own plain pressed style.
fn show_press(ui: &mut GlassKeyUi, row: usize, col: usize, by: Holder) {
    if ui.render_caps.is_gpu {
        ui.anim.press((ui.osk.layer(), row, col), by);
    }
}

fn emit_key(ui: &mut GlassKeyUi, row: usize, col: usize, by: Holder, now: Instant) {
    show_press(ui, row, col, by);
    let events = ui.osk.press_key(row, col, now);
    ui.preview.observe_events(&events);
    if !events.is_empty()
        && let Some(io) = ui.io.as_ref()
    {
        io.send_keys(events);
    }
}

/// A close is finished after this long even if the screen shows no more frames.
const LEAVE_DEADLINE: std::time::Duration = std::time::Duration::from_millis(400);

fn emit_direct_key(ui: &mut GlassKeyUi, code: u16, by: PadAction) {
    show_shortcut(ui, by, |kind| matches!(kind, KeyKind::Key(c) if c == code));
    let events = ui.osk.press_direct_key(code);
    ui.preview.observe_events(&events);
    if !events.is_empty()
        && let Some(io) = ui.io.as_ref()
    {
        io.send_keys(events);
    }
}

/// Presses the key a gamepad shortcut stands for.
fn show_shortcut(ui: &mut GlassKeyUi, by: PadAction, matches: impl Fn(KeyKind) -> bool) {
    let layer = ui.osk.layer();
    let found = rows(layer).iter().enumerate().find_map(|(r, row)| {
        row.iter().position(|key| matches(key.kind)).map(|c| (r, c))
    });
    if let Some((row, col)) = found {
        show_press(ui, row, col, Holder::Pad(by));
    }
}

fn surface_size(ui: &GlassKeyUi) -> (f32, f32) {
    let w = if ui.render_caps.surface_w > 1.0 {
        ui.render_caps.surface_w
    } else {
        1280.0
    };
    let h = if ui.render_caps.surface_h > 1.0 {
        ui.render_caps.surface_h
    } else {
        theme::LAYER_SURFACE_HEIGHT_GPU as f32
    };
    (w, h)
}

fn dock_area(ui: &GlassKeyUi) -> Area {
    let (w, h) = surface_size(ui);
    Area::new(
        theme::SHADOW_PAD_LEFT,
        theme::SHADOW_PAD_TOP,
        (w - theme::SHADOW_PAD_LEFT - theme::SHADOW_PAD_RIGHT).max(1.0),
        (h - theme::SHADOW_PAD_TOP - theme::SHADOW_PAD_BOTTOM).max(1.0),
    )
}

fn content_area(ui: &GlassKeyUi) -> Area {
    let dock = dock_area(ui);
    let pad = theme::DOCK_PAD;
    Area::new(
        dock.x + pad.left,
        dock.y + pad.top,
        (dock.w - pad.left - pad.right).max(1.0),
        (dock.h - pad.top - pad.bottom).max(1.0),
    )
}

/// Where Iced lays each key out (150-unit rows), in surface coordinates.
fn key_areas(ui: &GlassKeyUi) -> Vec<Vec<Area>> {
    let content = content_area(ui);
    let top = content.y
        + theme::PREVIEW_BAR_HEIGHT
        + theme::SECTION_GAP
        + theme::TOP_BAR_HEIGHT
        + theme::SECTION_GAP;
    let height = (content.y + content.h - top).max(1.0);
    let layer_rows = rows(ui.osk.layer());
    let row_count = layer_rows.len() as f32;
    let row_h = ((height - theme::ROW_GAP * (row_count - 1.0)) / row_count).max(1.0);
    layer_rows
        .iter()
        .enumerate()
        .map(|(r, key_row)| {
            let total: f32 = key_row.iter().map(|k| k.width_units as f32).sum();
            let gaps = theme::KEY_GAP * key_row.len().saturating_sub(1) as f32;
            let usable = (content.w - gaps).max(1.0);
            let y = top + r as f32 * (row_h + theme::ROW_GAP);
            let mut x = content.x;
            key_row
                .iter()
                .map(|key| {
                    let w = usable * (key.width_units as f32 / total.max(1.0));
                    let area = Area::new(x, y, w, row_h);
                    x += w + theme::KEY_GAP;
                    area
                })
                .collect()
        })
        .collect()
}

/// Points the gamepad cursor at the focused key.
fn sync_cursor(ui: &mut GlassKeyUi) {
    if !ui.gamepad_focus_visible || !ui.render_caps.is_gpu {
        ui.anim.cursor.clear();
        return;
    }
    let (r, c) = ui.osk.focus();
    if let Some(area) = key_areas(ui).get(r).and_then(|row| row.get(c)) {
        ui.anim.cursor.retarget(*area, theme::RADIUS_KEY);
    }
}

/// True once the cursor covers most of this key: its label then takes the
/// cursor's ink.
fn under_cursor(ui: &GlassKeyUi, key: Area) -> bool {
    ui.anim
        .cursor
        .frame()
        .is_some_and(|(cursor, _)| cursor.cover_of(key) > 0.55)
}

/// The dock slides by its own height plus its margins.
fn slide_offset(ui: &GlassKeyUi) -> f32 {
    ui.anim.reveal.away() * surface_size(ui).1
}

fn frame_hints(ui: &GlassKeyUi) -> layer_host::FrameHints {
    layer_host::FrameHints {
        animating: ui.anim.is_animating(),
        offset_y: slide_offset(ui).round() as i32,
        // With a picture of what is behind, the shader does all the frosting.
        blur: ui.backdrop.is_none() && !ui.anim.reveal.is_waiting(),
    }
}

/// Messages from someone typing or tapping, as opposed to news from elsewhere.
fn is_input(message: &Message) -> bool {
    matches!(
        message,
        Message::KeyDown(..)
            | Message::RepeatTick(_)
            | Message::SwitchLayer(_)
            | Message::CycleInputMethod
            | Message::PadDown(_)
    )
}

fn update(ui: &mut GlassKeyUi, message: Message) -> Task<Message> {
    let layer = ui.osk.layer();
    let task = apply(ui, message);
    if ui.osk.layer() != layer && ui.render_caps.is_gpu {
        ui.anim.layer_changed();
    }
    sync_cursor(ui);
    task
}

fn apply(ui: &mut GlassKeyUi, message: Message) -> Task<Message> {
    if ui.anim.reveal.is_leaving() && is_input(&message) {
        return Task::none();
    }
    match message {
        Message::KeyDown(r, c, source) => {
            ui.gamepad_focus_visible = false;
            let now = Instant::now();
            let repeatable = rows(ui.osk.layer())
                .get(r)
                .and_then(|row| row.get(c))
                .is_some_and(repeat::is_repeatable);
            // Never let a second finger steal an active hold from another source.
            if repeatable
                && ui
                    .repeat
                    .active()
                    .is_none_or(|active| active.source == RepeatSource::Pointer(source))
            {
                ui.repeat.start(ui.osk.layer(), r, c, source, now);
            }
            emit_key(ui, r, c, Holder::Pointer(source), now);
            Task::none()
        }
        Message::RepeatTick(generation) => {
            let now = Instant::now();
            let holder = ui.repeat.active().map(|active| match active.source {
                RepeatSource::Pointer(source) => Holder::Pointer(source),
                RepeatSource::PadAccept => Holder::Pad(PadAction::Accept),
                RepeatSource::PadDirect(KEY_SPACE) => Holder::Pad(PadAction::Space),
                RepeatSource::PadDirect(_) => Holder::Pad(PadAction::Backspace),
                RepeatSource::PadNav(dir) => Holder::Pad(PadAction::Nav(dir)),
            });
            if let Some(target) = ui.repeat.poll(generation, now)
                && let Some(holder) = holder
            {
                match target {
                    RepeatTarget::GridKey { layer, row, col } => {
                        if layer == ui.osk.layer() {
                            emit_key(ui, row, col, holder, now);
                        } else {
                            ui.repeat.stop();
                        }
                    }
                    RepeatTarget::DirectKey(code) => {
                        if let Holder::Pad(action) = holder {
                            emit_direct_key(ui, code, action);
                        }
                    }
                    RepeatTarget::Nav(dir) => {
                        let (dx, dy) = dir.delta();
                        ui.osk.move_focus(dx, dy);
                    }
                }
            }
            Task::none()
        }
        Message::PointerReleased(source) => {
            ui.repeat.stop_for_source(source);
            ui.anim.release(|by| by == Holder::Pointer(source));
            Task::none()
        }
        Message::CancelRepeat => {
            ui.repeat.stop();
            ui.anim.release(|_| true);
            Task::none()
        }
        Message::SwitchLayer(layer) => {
            ui.repeat.stop();
            if ui.osk.layer() != layer {
                ui.osk.set_layer(layer);
            }
            Task::none()
        }
        Message::CycleInputMethod => {
            if let Some(io) = ui.io.as_ref() {
                io.cycle_im();
            }
            Task::none()
        }
        Message::GamepadConnected(connected) => {
            ui.gamepad_focus_visible = connected;
            if !connected {
                ui.repeat.stop();
                ui.anim.release(|by| matches!(by, Holder::Pad(_)));
            }
            Task::none()
        }
        Message::PadDown(action) => {
            ui.gamepad_focus_visible = true;
            let now = Instant::now();
            match action {
                PadAction::Nav(dir) => {
                    let (dx, dy) = dir.delta();
                    ui.osk.move_focus(dx, dy);
                    ui.repeat.start_nav(dir, now);
                }
                PadAction::Accept => {
                    let (r, c) = ui.osk.focus();
                    let layer_before = ui.osk.layer();
                    let repeatable = repeat::is_repeatable(ui.osk.focused_key());
                    emit_key(ui, r, c, Holder::Pad(action), now);
                    if ui.osk.layer() != layer_before {
                        ui.repeat.stop();
                    } else if repeatable {
                        ui.repeat.start_pad_key(layer_before, r, c, now);
                    }
                }
                PadAction::Backspace => {
                    emit_direct_key(ui, KEY_BACKSPACE, action);
                    ui.repeat.start_direct_key(KEY_BACKSPACE, now);
                }
                PadAction::Space => {
                    emit_direct_key(ui, KEY_SPACE, action);
                    ui.repeat.start_direct_key(KEY_SPACE, now);
                }
                PadAction::Close => {
                    return apply(ui, Message::CloseRequested);
                }
                PadAction::Enter => {
                    ui.repeat.stop();
                    emit_direct_key(ui, KEY_ENTER, action);
                }
                PadAction::Shift => {
                    ui.repeat.stop();
                    show_shortcut(ui, action, |kind| {
                        matches!(kind, KeyKind::Modifier(Modifier::Shift))
                    });
                    ui.osk.tap_modifier(Modifier::Shift, now);
                }
                PadAction::LayerPrev => {
                    ui.repeat.stop();
                    if ui.osk.layer() != Layer::Main {
                        ui.osk.set_layer(Layer::Main);
                    }
                }
                PadAction::LayerNext => {
                    ui.repeat.stop();
                    if ui.osk.layer() != Layer::SymFn {
                        ui.osk.set_layer(Layer::SymFn);
                    }
                }
                PadAction::CycleIm => {
                    ui.repeat.stop();
                    if let Some(io) = ui.io.as_ref() {
                        io.cycle_im();
                    }
                }
            }
            Task::none()
        }
        Message::PadUp(action) => {
            ui.anim.release(|by| by == Holder::Pad(action));
            match action {
                PadAction::Nav(dir) => {
                    ui.repeat.stop_for_repeat_source(RepeatSource::PadNav(dir));
                }
                PadAction::Accept => {
                    ui.repeat.stop_for_repeat_source(RepeatSource::PadAccept);
                }
                PadAction::Backspace => {
                    ui.repeat
                        .stop_for_repeat_source(RepeatSource::PadDirect(KEY_BACKSPACE));
                }
                PadAction::Space => {
                    ui.repeat
                        .stop_for_repeat_source(RepeatSource::PadDirect(KEY_SPACE));
                }
                PadAction::Close
                | PadAction::Enter
                | PadAction::Shift
                | PadAction::LayerPrev
                | PadAction::LayerNext
                | PadAction::CycleIm => {}
            }
            Task::none()
        }
        Message::CloseRequested | Message::RemoteClose => {
            if ui.anim.reveal.is_leaving() {
                return Task::none();
            }
            ui.repeat.stop();
            ui.osk.reset_modifiers();
            let slides = ui.layer_shell_mode && ui.render_caps.is_gpu;
            if ui.anim.reveal.leave() && slides {
                // Should the screen go dark, no more frames come to end the slide.
                let (tx, rx) = futures_channel::oneshot::channel();
                std::thread::spawn(move || {
                    std::thread::sleep(LEAVE_DEADLINE);
                    let _ = tx.send(());
                });
                return Task::perform(rx, |_| Message::Quit);
            }
            apply(ui, Message::Quit)
        }
        Message::Quit => {
            if let Some(io) = ui.io.take() {
                io.shutdown_sync();
            }
            iced::exit()
        }
        Message::RenderCaps(caps) => {
            ui.render_caps = caps;
            if !caps.is_gpu && ui.anim.reveal.is_waiting() {
                ui.anim.reveal = Reveal::shown();
            }
            if caps.is_gpu && !ui.capture_started && caps.surface_w > 1.0 && caps.surface_h > 1.0 {
                ui.capture_started = true;
                crate::backdrop::spawn_surface_capture(
                    caps.surface_w,
                    caps.surface_h,
                    crate::backdrop::SurfaceAnchor::BottomFullWidth,
                    "GLASSKEY_NO_CAPTURE",
                );
            }
            Task::none()
        }
        Message::Backdrop(image) => {
            glass::adapt_tone(image.mean_luma);
            ui.backdrop = Some(image);
            Task::none()
        }
        Message::AnimTick(now) => {
            let ready = ui.backdrop.is_some() || crate::backdrop::unavailable();
            ui.anim.step(now, ready);
            if ui.anim.reveal.is_gone() {
                return apply(ui, Message::Quit);
            }
            Task::none()
        }
        Message::DaemonStatus(status) => {
            ui.daemon_status = status;
            Task::none()
        }
        Message::FcitxChanged(info) => {
            if let Some(im) = info.as_ref() {
                ui.preview.set_vietnamese(fcitx::is_vietnamese_im(&im.raw_name));
            }
            ui.im = info;
            Task::none()
        }
        Message::PreviewBridge(event) => {
            ui.preview.observe_bridge(event, Instant::now());
            Task::none()
        }
        Message::AtspiPreview(snapshot) => {
            ui.preview.observe_atspi(snapshot);
            Task::none()
        }
    }
}

fn subscription(ui: &GlassKeyUi) -> iced::Subscription<Message> {
    iced::Subscription::batch([
        io::subscription(),
        repeat::subscription(ui.repeat.active()),
        iced::window::close_requests().map(|_| Message::RemoteClose),
        iced::event::listen_with(global_release_event),
        iced::Subscription::run(crate::backdrop::backdrop_stream).map(Message::Backdrop),
    ])
}

fn global_release_event(
    event: iced::Event,
    _status: iced::event::Status,
    _window: iced::window::Id,
) -> Option<Message> {
    match event {
        iced::Event::Mouse(iced::mouse::Event::ButtonReleased(iced::mouse::Button::Left)) => {
            Some(Message::PointerReleased(PointerSource::Mouse))
        }
        iced::Event::Touch(iced::touch::Event::FingerLifted { id, .. })
        | iced::Event::Touch(iced::touch::Event::FingerLost { id, .. }) => {
            Some(Message::PointerReleased(PointerSource::Touch(id.0)))
        }
        iced::Event::Window(iced::window::Event::Unfocused) => Some(Message::CancelRepeat),
        _ => None,
    }
}

fn layer_style(_ui: &GlassKeyUi, _theme: &Theme) -> iced::theme::Style {
    iced::theme::Style {
        background_color: Color::TRANSPARENT,
        text_color: theme::ink(theme::TEXT_PRIMARY),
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
    let shader_active = is_gpu;
    surface::set_backdrop(ui.backdrop.clone());
    let scene = build_glass_scene(ui, shader_active);

    let preview_bar = preview_bar(ui, shader_active);
    let top_bar = utility_bar(ui, shader_active);
    let key_grid = key_grid(ui, shader_active);

    let inner_content = column![preview_bar, top_bar, key_grid]
        .spacing(theme::SECTION_GAP)
        .width(Length::Fill)
        .height(Length::Fill);

    let dock_inner = container(inner_content)
        .padding(theme::DOCK_PAD)
        .width(Length::Fill)
        .height(Length::Fill)
        .style(move |theme: &Theme| {
            if shader_active {
                theme::dock_inner_shader_style(theme)
            } else {
                theme::dock_inner_style(blur_active)(theme)
            }
        });

    let dock_layered: Element<'_, Message> = if shader_active {
        stack![
            glass::glass_layer::<Message>(scene),
            dock_inner,
        ]
        .width(Length::Fill)
        .height(Length::Fill)
        .into()
    } else {
        stack![
            dock_inner,
            PassiveOverlay::new(icons::glass_specular_rim(theme::RADIUS_DOCK)),
        ]
        .width(Length::Fill)
        .height(Length::Fill)
        .into()
    };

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

    let surface = container(dock)
        .width(Length::Fill)
        .height(Length::Fill)
        .padding(outer_pad)
        .style(|_theme| container::Style {
            background: None,
            text_color: Some(theme::ink(theme::TEXT_PRIMARY)),
            ..container::Style::default()
        });
    Slide::new(surface, Vector::new(0.0, slide_offset(ui))).into()
}

fn build_glass_scene(ui: &GlassKeyUi, shader_active: bool) -> GlassScene {
    let mut scene = GlassScene::new();
    if !shader_active {
        return scene;
    }
    scene.backdrop = ui.backdrop.clone();
    let tone = glass::tone();

    scene.push(GlassShape::new(dock_area(ui), theme::RADIUS_DOCK, Material::panel(tone)));

    let content = content_area(ui);
    scene.push(GlassShape::new(
        Area::new(content.x, content.y, content.w, theme::PREVIEW_BAR_HEIGHT),
        theme::RADIUS_PILL,
        Material::key_quiet(tone),
    ));

    let layer = ui.osk.layer();
    let caps_lock = ui.osk.caps_lock();
    let areas = key_areas(ui);

    for (r_idx, (key_row, row_areas)) in rows(layer).iter().zip(&areas).enumerate() {
        for (c_idx, (key_def, area)) in key_row.iter().zip(row_areas).enumerate() {
            let mut area = *area;
            let material = match key_style_for(ui, key_def, caps_lock).0 {
                KeyStyleKind::Alpha => Material::key(tone),
                KeyStyleKind::Special => Material::key_quiet(tone),
                KeyStyleKind::ActiveCrystal => Material::crystal(tone),
            };
            let pulse = ui.anim.pulse((layer, r_idx, c_idx));
            let light = pulse.map(|p| {
                let (cx, cy) = area.center();
                area = area.grow(p.grow(), p.grow());
                (cx, cy, p.light())
            });
            let mut shape = GlassShape::new(area, theme::RADIUS_KEY, material);
            if let Some((x, y, strength)) = light {
                shape = shape.light(x, y, strength);
            }
            scene.push(shape);
        }
    }

    // The gamepad cursor, over the keys and under their labels.
    if let Some((area, radius)) = ui.anim.cursor.frame() {
        let mut head = area.grow(1.5, 1.5);
        let (r, c) = ui.osk.focus();
        let pulse = ui.anim.pulse((layer, r, c));
        if let Some(p) = pulse {
            head = head.grow(p.grow(), p.grow());
        }
        let mut shape = GlassShape::new(head, radius + 1.0, Material::crystal(tone));
        if let Some(p) = pulse {
            let (cx, cy) = head.center();
            shape = shape.light(cx, cy, p.light());
        }
        scene.push(shape);
    }

    scene
}

/// The rest of the UI is English; the hint alone follows the system language.
fn placeholder() -> &'static str {
    static VIETNAMESE: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    let vietnamese = *VIETNAMESE.get_or_init(|| {
        ["LC_ALL", "LC_MESSAGES", "LANG"]
            .iter()
            .find_map(|name| std::env::var(name).ok().filter(|v| !v.is_empty()))
            .is_some_and(|v| v.starts_with("vi"))
    });
    if vietnamese { "Gõ để xem trước…" } else { "Type to preview…" }
}

fn preview_bar(ui: &GlassKeyUi, shader_active: bool) -> Element<'_, Message> {
    let line = ui.preview.line(Instant::now());
    let content: Element<'_, Message> = if line.is_placeholder() {
        text(placeholder())
            .size(15.0)
            .font(FONT_MEDIUM)
            .color(theme::ink(theme::TEXT_MUTED))
            .into()
    } else {
        preview_rich_line(line)
    };

    container(content)
        .width(Length::Fill)
        .height(Length::Fixed(theme::PREVIEW_BAR_HEIGHT))
        .padding([0.0, 14.0])
        .align_x(Alignment::Start)
        .align_y(Alignment::Center)
        .clip(true)
        .style(move |theme: &Theme| {
            if shader_active {
                theme::preview_bar_shader_style(theme)
            } else {
                theme::preview_bar_style(theme)
            }
        })
        .into()
}

fn preview_rich_line<'a>(line: PreviewLine) -> Element<'a, Message> {
    let mut spans: Vec<iced::widget::text::Span<'static, (), Font>> = Vec::with_capacity(5);
    if !line.before.is_empty() {
        spans.push(
            span(line.before)
                .size(15.0)
                .font(FONT_MEDIUM)
                .color(theme::ink(theme::TEXT_PRIMARY)),
        );
    }
    if !line.preedit.is_empty() {
        spans.push(
            span(line.preedit)
                .size(15.0)
                .font(FONT_SEMIBOLD)
                .color(theme::ink(theme::CRYSTAL_HOVER))
                .underline(true),
        );
    }
    spans.push(
        span("▏")
            .size(15.0)
            .font(FONT_MEDIUM)
            .color(theme::ink(theme::TEXT_PRIMARY)),
    );
    if !line.after.is_empty() {
        spans.push(
            span(line.after)
                .size(15.0)
                .font(FONT_MEDIUM)
                .color(theme::ink(theme::TEXT_SECONDARY)),
        );
    }
    let content = rich_text(spans)
        .size(15.0)
        .on_link_click(|_: ()| Message::CancelRepeat);
    container(content)
        .width(Length::Fill)
        .height(Length::Fill)
        .align_x(Alignment::Start)
        .align_y(Alignment::Center)
        .clip(true)
        .into()
}

/// Puts a pressable glass pill under a toolbar button.
fn glass_button<'a>(
    button: impl Into<Element<'a, Message>>,
    shader_active: bool,
) -> Element<'a, Message> {
    if !shader_active {
        return button.into();
    }
    Glass::new(button, theme::RADIUS_PILL)
        .material(Material::card(glass::tone()))
        .pressable(true)
        .into()
}

fn utility_bar(ui: &GlassKeyUi, shader_active: bool) -> Element<'_, Message> {
    // Left slot: subtle GlassKey brand + Fcitx5 IM switcher + compact offline/preview banner
    let brand = text("GlassKey")
        .size(12.0)
        .font(FONT_SEMIBOLD)
        .color(theme::ink(theme::TEXT_MUTED));

    let mut left = row![brand].spacing(6.0).align_y(Alignment::Center);

    if let Some(im) = ui.im.as_ref() {
        let im_btn = button(
            row![
                icons::globe_icon(13.5, theme::ink(theme::TEXT_SECONDARY)),
                text(&im.label).size(12.0).font(FONT_MEDIUM),
            ]
            .spacing(5.0)
            .align_y(Alignment::Center),
        )
        .padding([6.0, 11.0])
        .style(theme::utility_pill_style(false, shader_active))
        .on_press(Message::CycleInputMethod);
        left = left.push(glass_button(im_btn, shader_active));
    }

    match &ui.daemon_status {
        DaemonStatus::Offline(_) => {
            let banner = container(text("glasskeyd offline").size(11.0).font(FONT_MEDIUM))
                .padding([4.0, 8.0])
                .style(theme::status_banner_style(false));
            left = left.push(banner);
        }
        DaemonStatus::Preview => {
            let banner = container(text("preview").size(11.0).font(FONT_MEDIUM))
                .padding([4.0, 8.0])
                .style(theme::status_banner_style(true));
            left = left.push(banner);
        }
        DaemonStatus::Connecting | DaemonStatus::Online => {}
    }

    // Center slot: LB | [ ABC | SYM & Fn ] | RB
    let layer = ui.osk.layer();
    let tone = glass::tone();
    let segment = |label: &'static str, target: Layer| -> Element<'_, Message> {
        let selected = layer == target;
        let btn = button(text(label).size(12.0).font(FONT_SEMIBOLD))
            .padding([6.0, 14.0])
            .style(theme::segment_button_style(selected, shader_active))
            .on_press(Message::SwitchLayer(target));
        if shader_active {
            Glass::new(btn, theme::RADIUS_PILL)
                .mark(Mark::Selected, selected)
                .into()
        } else {
            btn.into()
        }
    };
    let segments = row![segment("ABC", Layer::Main), segment("SYM & Fn", Layer::SymFn)]
        .spacing(3.0)
        .align_y(Alignment::Center);
    let track: Element<'_, Message> = if shader_active {
        let highlight = Group::new(
            segments,
            Mark::Selected,
            layer as u64,
            Material::selected(tone),
        );
        Glass::new(container(highlight).padding(3.0), theme::RADIUS_TRACK)
            .material(Material::key_quiet(tone))
            .into()
    } else {
        container(segments)
            .padding(3.0)
            .style(theme::segmented_track_style)
            .into()
    };

    let switcher = row![pad_badge_pill("LB", false), track, pad_badge_pill("RB", false)]
        .spacing(6.0)
        .align_y(Alignment::Center);

    // Right slot: active sticky modifier pills + compact monochrome legend + close button
    let active_mods = ui.osk.active_modifiers();
    let mut right = row![].spacing(6.0).align_y(Alignment::Center);
    for &modifier in &active_mods {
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

    // Show gamepad legend only in gamepad focus mode, and hide it while modifier
    // pills are active so the top bar never overflows on narrow (e.g. 1024px) screens.
    if ui.gamepad_focus_visible && active_mods.is_empty() {
        let legend = row![
            legend_chip("A", "Type"),
            legend_chip("X", "Bksp"),
            legend_chip("Y", "Space"),
            legend_chip("RT", "↵"),
            legend_chip("B", "Close"),
        ]
        .spacing(6.0)
        .align_y(Alignment::Center);
        right = right.push(legend);
    }

    let close_btn = button(iced::widget::center(icons::close_icon(
        20.0,
        theme::ink(theme::TEXT_SECONDARY),
    )))
        .width(Length::Fixed(34.0))
        .height(Length::Fixed(32.0))
        .padding(0.0)
        .style(theme::utility_pill_style(true, shader_active))
        .on_press(Message::CloseRequested);
    right = right.push(glass_button(close_btn, shader_active));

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

fn pad_badge_pill<'a>(label: &'a str, on_crystal: bool) -> Element<'a, Message> {
    container(text(label).size(11.0).font(FONT_SEMIBOLD))
        .padding([1.5, 5.0])
        .style(theme::pad_badge_style(on_crystal))
        .into()
}

fn legend_chip<'a>(badge: &'a str, label: &'a str) -> Element<'a, Message> {
    row![
        pad_badge_pill(badge, false),
        text(label)
            .size(11.0)
            .font(FONT_MEDIUM)
            .color(theme::ink(theme::TEXT_SECONDARY)),
    ]
    .spacing(3.5)
    .align_y(Alignment::Center)
    .into()
}

fn shortcut_badge_for_key(id: &str) -> Option<&'static str> {
    match id {
        "backspace" | "sym_backspace" => Some("X"),
        "space" | "sym_space" => Some("Y"),
        "enter" => Some("RT"),
        "shift_l" => Some("LT"),
        _ => None,
    }
}

fn key_grid(ui: &GlassKeyUi, shader_active: bool) -> Element<'_, Message> {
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
            r = r.push(keycap_widget(ui, r_idx, c_idx, key_def, shift_active, caps_lock, shader_active));
        }
        col = col.push(r);
    }

    col.into()
}

fn key_style_for(
    ui: &GlassKeyUi,
    key: &KeyDef,
    caps_lock: bool,
) -> (KeyStyleKind, Option<bool>) {
    match key.kind {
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
    }
}

fn keycap_widget<'a>(
    ui: &'a GlassKeyUi,
    row_idx: usize,
    col_idx: usize,
    key: &'static KeyDef,
    shift_active: bool,
    caps_lock: bool,
    shader_active: bool,
) -> Element<'a, Message> {
    let (style_kind, indicator_solid) = key_style_for(ui, key, caps_lock);

    let is_focused = ui.gamepad_focus_visible && ui.osk.focus() == (row_idx, col_idx);
    let is_gpu = ui.layer_shell_mode && ui.render_caps.is_gpu;
    // The glass shader marks focus with the cursor alone; the CPU path dims the rest.
    let dimmed = !shader_active && ui.gamepad_focus_visible && !is_focused;
    let on_cursor = shader_active
        && key_areas(ui)
            .get(row_idx)
            .and_then(|row| row.get(col_idx))
            .is_some_and(|area| under_cursor(ui, *area));
    let visual = KeyVisual::new(style_kind, is_focused, dimmed, is_gpu)
        .with_shader_bg(shader_active);

    let active_crystal = style_kind == KeyStyleKind::ActiveCrystal;
    let solid_ink = active_crystal || on_cursor;
    let fade = ui.anim.label_fade.value.clamp(0.0, 1.0);
    let faded = |color: Color| Color { a: color.a * fade, ..color };
    let primary_color = faded(if solid_ink {
        theme::on_crystal()
    } else if is_focused && !shader_active {
        theme::ink(theme::TEXT_PRIMARY)
    } else if style_kind == KeyStyleKind::Special {
        if dimmed {
            theme::ink(theme::TEXT_DIM_SECONDARY)
        } else {
            theme::ink(theme::TEXT_SECONDARY)
        }
    } else if dimmed {
        theme::ink(theme::TEXT_DIM_PRIMARY)
    } else {
        theme::ink(theme::TEXT_PRIMARY)
    });

    let (primary_label, hint_label) = format_key_labels(key, shift_active, caps_lock);
    let font_size = key_font_size(key, &primary_label);

    let main_text: Element<'a, Message> = if let Some(glyph) = icons::key_glyph(key.id) {
        container(icons::key_icon(glyph, 20.0, primary_color))
            .width(Length::Fill)
            .height(Length::Fill)
            .align_x(Alignment::Center)
            .align_y(Alignment::Center)
            .into()
    } else {
        container(
            text(primary_label)
                .size(font_size)
                .font(if solid_ink || (is_focused && !shader_active) {
                    FONT_BOLD
                } else {
                    FONT_SEMIBOLD
                })
                .color(primary_color),
        )
        .width(Length::Fill)
        .height(Length::Fill)
        .padding(if hint_label.is_some() {
            Padding {
                top: 6.0,
                right: 0.0,
                bottom: 0.0,
                left: 0.0,
            }
        } else {
            Padding::ZERO
        })
        .align_x(Alignment::Center)
        .align_y(Alignment::Center)
        .into()
    };

    let base_content: Element<'a, Message> = if let Some(solid) = indicator_solid {
        let dot = container(icons::modifier_dot(solid, theme::on_crystal()))
            .width(Length::Fill)
            .height(Length::Fill)
            .padding(Padding {
                top: 5.0,
                right: 6.0,
                bottom: 0.0,
                left: 0.0,
            })
            .align_x(Alignment::End)
            .align_y(Alignment::Start);
        stack![main_text, dot].into()
    } else if let Some(hint) = hint_label {
        let secondary = container(
            text(hint)
                .size(11.5)
                .font(FONT_MEDIUM)
                .color(faded(if solid_ink {
                    theme::on_crystal()
                } else {
                    theme::ink(theme::TEXT_HINT)
                })),
        )
        .width(Length::Fill)
        .height(Length::Fill)
        .padding(Padding {
            top: 3.0,
            right: 5.5,
            bottom: 0.0,
            left: 0.0,
        })
        .align_x(Alignment::End)
        .align_y(Alignment::Start);
        stack![main_text, secondary].into()
    } else {
        main_text
    };

    let content: Element<'a, Message> = if let Some(badge) = shortcut_badge_for_key(key.id) {
        let pad_pill = container(pad_badge_pill(badge, solid_ink))
            .width(Length::Fill)
            .height(Length::Fill)
            .padding(Padding {
                top: 0.0,
                right: 4.5,
                bottom: 3.5,
                left: 0.0,
            })
            .align_x(Alignment::End)
            .align_y(Alignment::End);
        stack![base_content, pad_pill].into()
    } else {
        base_content
    };

    TouchKey::new(
        content,
        Length::FillPortion(key.width_units),
        Length::Fill,
        visual,
        move |source| Message::KeyDown(row_idx, col_idx, source),
        Message::PointerReleased,
    )
    .into()
}

fn is_special_key_id(id: &str) -> bool {
    matches!(
        id,
        "backspace"
            | "sym_backspace"
            | "tab"
            | "sym_tab"
            | "enter"
            | "sym_enter"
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
    if matches!(
        key.id,
        "backspace"
            | "sym_backspace"
            | "enter"
            | "sym_enter"
            | "up"
            | "down"
            | "left"
            | "right"
            | "sym_up"
            | "sym_down"
            | "sym_left"
            | "sym_right"
    ) {
        17.0
    } else if label.chars().count() == 1 {
        15.5
    } else if matches!(
        key.id,
        "tab"
            | "sym_tab"
            | "capslock"
            | "shift_l"
            | "shift_r"
            | "ctrl"
            | "alt_l"
            | "alt_r"
            | "super"
            | "esc"
            | "sym_esc"
            | "space"
            | "sym_space"
            | "sym"
            | "abc"
    ) {
        13.0
    } else {
        12.5
    }
}

#[derive(Debug, Default)]
struct TouchKeyState {
    is_pressed: bool,
    active_pointer: Option<PointerSource>,
    hovered: bool,
}

/// Keycap that types the moment it is touched.
///
/// Unlike `iced::widget::button` (which emits `on_press` on release), this widget
/// fires immediately on pointer/touch down and clears visual press state on matching
/// release, touch loss, or window unfocus while rendering the exact `key_button_style`.
struct TouchKey<'a, Msg> {
    content: Element<'a, Msg>,
    width: Length,
    height: Length,
    visual: KeyVisual,
    on_press: Box<dyn Fn(PointerSource) -> Msg + 'a>,
    on_release: Box<dyn Fn(PointerSource) -> Msg + 'a>,
}

impl<'a, Msg> TouchKey<'a, Msg> {
    fn new(
        content: impl Into<Element<'a, Msg>>,
        width: Length,
        height: Length,
        visual: KeyVisual,
        on_press: impl Fn(PointerSource) -> Msg + 'a,
        on_release: impl Fn(PointerSource) -> Msg + 'a,
    ) -> Self {
        Self {
            content: content.into(),
            width,
            height,
            visual,
            on_press: Box::new(on_press),
            on_release: Box::new(on_release),
        }
    }
}

impl<Msg> iced_core::Widget<Msg, Theme, iced_renderer::Renderer> for TouchKey<'_, Msg> {
    fn tag(&self) -> iced_core::widget::tree::Tag {
        iced_core::widget::tree::Tag::of::<TouchKeyState>()
    }

    fn state(&self) -> iced_core::widget::tree::State {
        iced_core::widget::tree::State::new(TouchKeyState::default())
    }

    fn children(&self) -> Vec<iced_core::widget::Tree> {
        vec![iced_core::widget::Tree::new(&self.content)]
    }

    fn diff(&self, tree: &mut iced_core::widget::Tree) {
        tree.diff_children(std::slice::from_ref(&self.content));
    }

    fn size(&self) -> iced::Size<Length> {
        iced::Size {
            width: self.width,
            height: self.height,
        }
    }

    fn layout(
        &mut self,
        tree: &mut iced_core::widget::Tree,
        renderer: &iced_renderer::Renderer,
        limits: &iced_core::layout::Limits,
    ) -> iced_core::layout::Node {
        iced_core::layout::padded(limits, self.width, self.height, Padding::ZERO, |limits| {
            self.content
                .as_widget_mut()
                .layout(&mut tree.children[0], renderer, limits)
        })
    }

    fn operate(
        &mut self,
        tree: &mut iced_core::widget::Tree,
        layout: iced_core::Layout<'_>,
        renderer: &iced_renderer::Renderer,
        operation: &mut dyn iced_core::widget::Operation,
    ) {
        operation.container(None, layout.bounds());
        operation.traverse(&mut |operation| {
            if let Some(child_layout) = layout.children().next() {
                self.content.as_widget_mut().operate(
                    &mut tree.children[0],
                    child_layout,
                    renderer,
                    operation,
                );
            }
        });
    }

    fn update(
        &mut self,
        tree: &mut iced_core::widget::Tree,
        event: &iced_core::Event,
        layout: iced_core::Layout<'_>,
        cursor: iced_core::mouse::Cursor,
        renderer: &iced_renderer::Renderer,
        clipboard: &mut dyn iced_core::Clipboard,
        shell: &mut iced_core::Shell<'_, Msg>,
        viewport: &iced::Rectangle,
    ) {
        if let Some(child_layout) = layout.children().next() {
            self.content.as_widget_mut().update(
                &mut tree.children[0],
                event,
                child_layout,
                cursor,
                renderer,
                clipboard,
                shell,
                viewport,
            );
        }

        if shell.is_event_captured() {
            return;
        }

        let bounds = layout.bounds();
        let state = tree.state.downcast_mut::<TouchKeyState>();

        match event {
            iced_core::Event::Mouse(iced_core::mouse::Event::ButtonPressed(
                iced_core::mouse::Button::Left,
            )) => {
                if cursor.is_over(bounds) {
                    state.is_pressed = true;
                    state.active_pointer = Some(PointerSource::Mouse);
                    shell.publish((self.on_press)(PointerSource::Mouse));
                    shell.capture_event();
                    shell.request_redraw();
                }
            }
            iced_core::Event::Touch(iced_core::touch::Event::FingerPressed { id, .. }) => {
                if cursor.is_over(bounds) {
                    let source = PointerSource::Touch(id.0);
                    state.is_pressed = true;
                    state.active_pointer = Some(source);
                    shell.publish((self.on_press)(source));
                    shell.capture_event();
                    shell.request_redraw();
                }
            }
            iced_core::Event::Mouse(iced_core::mouse::Event::CursorMoved { position }) => {
                if state.is_pressed
                    && state.active_pointer == Some(PointerSource::Mouse)
                    && !bounds.contains(*position)
                {
                    state.is_pressed = false;
                    state.active_pointer = None;
                    shell.publish((self.on_release)(PointerSource::Mouse));
                    shell.request_redraw();
                }
            }
            iced_core::Event::Touch(iced_core::touch::Event::FingerMoved { id, position }) => {
                let source = PointerSource::Touch(id.0);
                if state.is_pressed
                    && state.active_pointer == Some(source)
                    && !bounds.contains(*position)
                {
                    state.is_pressed = false;
                    state.active_pointer = None;
                    shell.publish((self.on_release)(source));
                    shell.request_redraw();
                }
            }
            iced_core::Event::Mouse(iced_core::mouse::Event::ButtonReleased(
                iced_core::mouse::Button::Left,
            )) => {
                if state.is_pressed && state.active_pointer == Some(PointerSource::Mouse) {
                    state.is_pressed = false;
                    state.active_pointer = None;
                    shell.capture_event();
                    shell.request_redraw();
                }
            }
            iced_core::Event::Touch(iced_core::touch::Event::FingerLifted { id, .. })
            | iced_core::Event::Touch(iced_core::touch::Event::FingerLost { id, .. }) => {
                let source = PointerSource::Touch(id.0);
                if state.is_pressed && state.active_pointer == Some(source) {
                    state.is_pressed = false;
                    state.active_pointer = None;
                    shell.capture_event();
                    shell.request_redraw();
                }
            }
            iced_core::Event::Window(iced_core::window::Event::Unfocused) if state.is_pressed => {
                state.is_pressed = false;
                state.active_pointer = None;
                shell.request_redraw();
            }
            _ => {}
        }

        // Only a mouse hovers: a finger leaves the cursor behind where it was.
        let is_hovered = match event {
            iced_core::Event::Mouse(_) => cursor.is_over(bounds),
            iced_core::Event::Touch(_) => false,
            _ => state.hovered,
        };
        if state.hovered != is_hovered {
            state.hovered = is_hovered;
            shell.request_redraw();
        }
    }

    fn mouse_interaction(
        &self,
        _tree: &iced_core::widget::Tree,
        layout: iced_core::Layout<'_>,
        cursor: iced_core::mouse::Cursor,
        _viewport: &iced::Rectangle,
        _renderer: &iced_renderer::Renderer,
    ) -> iced_core::mouse::Interaction {
        if cursor.is_over(layout.bounds()) {
            iced_core::mouse::Interaction::Pointer
        } else {
            iced_core::mouse::Interaction::None
        }
    }

    fn draw(
        &self,
        tree: &iced_core::widget::Tree,
        renderer: &mut iced_renderer::Renderer,
        theme: &Theme,
        _style: &iced_core::renderer::Style,
        layout: iced_core::Layout<'_>,
        cursor: iced_core::mouse::Cursor,
        viewport: &iced::Rectangle,
    ) {
        use iced_core::Renderer as _;

        let bounds = layout.bounds();
        let state = tree.state.downcast_ref::<TouchKeyState>();
        let status = if state.is_pressed {
            button::Status::Pressed
        } else if state.hovered {
            button::Status::Hovered
        } else {
            button::Status::Active
        };
        let style = (theme::key_button_style(self.visual))(theme, status);

        if style.background.is_some()
            || style.border.width > 0.0
            || style.shadow.color.a > 0.0
        {
            renderer.fill_quad(
                iced_core::renderer::Quad {
                    bounds,
                    border: style.border,
                    shadow: style.shadow,
                    snap: style.snap,
                },
                style
                    .background
                    .unwrap_or(iced::Background::Color(Color::TRANSPARENT)),
            );
        }

        if let Some(child_layout) = layout.children().next() {
            self.content.as_widget().draw(
                &tree.children[0],
                renderer,
                theme,
                &iced_core::renderer::Style {
                    text_color: style.text_color,
                },
                child_layout,
                cursor,
                viewport,
            );
        }
    }
}

impl<'a, Msg: 'a> From<TouchKey<'a, Msg>> for Element<'a, Msg> {
    fn from(key: TouchKey<'a, Msg>) -> Self {
        Element::new(key)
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
pub fn run_layer_shell(output: OutputTarget) -> Result<(), String> {
    layer_host::run(layer_host::HostConfig {
        namespace: "glasskey-ui",
        output,
        boot: GlassKeyUi::new_layer_shell,
        update,
        view,
        subscription,
        style: layer_style,
        hints: frame_hints,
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
    fn layer_switch_moves_neither_glass_nor_cursor() {
        let mut ui = GlassKeyUi::new_layer_shell();
        ui.render_caps.is_gpu = true;
        let _ = update(&mut ui, Message::GamepadConnected(true));
        for action in [PadAction::LayerNext, PadAction::LayerPrev] {
            let _ = update(&mut ui, Message::PadDown(action));
            assert!(!ui.anim.cursor.is_animating(), "the cursor must not fly");
            assert!(ui.anim.cursor.frame().is_some());
            assert!(!ui.anim.label_fade.is_settled(), "labels fade in");
            for _ in 0..30 {
                ui.anim.label_fade.step(1.0 / 60.0);
            }
            assert_eq!(ui.anim.label_fade.value, 1.0);
        }
    }

    fn gpu_ui() -> GlassKeyUi {
        let mut ui = GlassKeyUi::new_layer_shell();
        ui.render_caps.is_gpu = true;
        ui.anim.reveal = Reveal::shown();
        ui
    }

    /// Plays frames until nothing moves.
    fn settle(ui: &mut GlassKeyUi) {
        let mut now = Instant::now();
        for _ in 0..600 {
            if !ui.anim.is_animating() {
                return;
            }
            now += std::time::Duration::from_millis(8);
            let _ = update(ui, Message::AnimTick(now));
        }
        panic!("still animating after five seconds");
    }

    #[test]
    fn a_key_stays_lit_until_its_own_finger_lets_go() {
        let mut ui = gpu_ui();
        let (left, right) = (PointerSource::Touch(1), PointerSource::Touch(2));
        let _ = update(&mut ui, Message::KeyDown(1, 1, left));
        let _ = update(&mut ui, Message::KeyDown(1, 2, right));
        settle(&mut ui);
        let _ = update(&mut ui, Message::PointerReleased(right));
        settle(&mut ui);
        assert!(ui.anim.pulse((Layer::Main, 1, 1)).is_some_and(Pulse::is_held));
        assert!(ui.anim.pulse((Layer::Main, 1, 2)).is_none());
        let _ = update(&mut ui, Message::PointerReleased(left));
        settle(&mut ui);
        assert!(ui.anim.pulses.is_empty());
    }

    #[test]
    fn closing_slides_out_first_and_ignores_typing() {
        let mut ui = gpu_ui();
        let _ = update(&mut ui, Message::CloseRequested);
        assert!(ui.anim.reveal.is_leaving() && frame_hints(&ui).animating);
        let _ = update(&mut ui, Message::KeyDown(1, 1, PointerSource::Mouse));
        assert!(ui.anim.pulses.is_empty());
        settle(&mut ui);
        assert!(ui.anim.reveal.is_gone());
        assert_eq!(slide_offset(&ui), surface_size(&ui).1);
    }

    #[test]
    fn cpu_rendering_never_animates() {
        let mut ui = GlassKeyUi::new_floating();
        for message in [
            Message::GamepadConnected(true),
            Message::PadDown(PadAction::LayerNext),
            Message::PadDown(PadAction::Accept),
            Message::KeyDown(0, 0, PointerSource::Mouse),
        ] {
            let _ = update(&mut ui, message);
            assert!(!ui.anim.is_animating());
        }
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

    #[test]
    fn keycap_typography_sizes_match_touchscreen_spec() {
        let q = find_key(Layer::Main, "q");
        let one = find_key(Layer::Main, "1");
        let bs = find_key(Layer::Main, "backspace");
        let enter = find_key(Layer::Main, "enter");
        let left = find_key(Layer::Main, "left");
        let sym_right = find_key(Layer::SymFn, "sym_right");

        assert_eq!(key_font_size(q, "q"), 15.5);
        assert_eq!(key_font_size(one, "1"), 15.5);
        assert_eq!(key_font_size(bs, "⌫"), 17.0);
        assert_eq!(key_font_size(enter, "↵"), 17.0);
        assert_eq!(key_font_size(left, "←"), 17.0);
        assert_eq!(key_font_size(sym_right, "→"), 17.0);

        for (layer, id) in [
            (Layer::Main, "tab"),
            (Layer::Main, "capslock"),
            (Layer::Main, "shift_l"),
            (Layer::Main, "ctrl"),
            (Layer::Main, "alt_l"),
            (Layer::Main, "super"),
            (Layer::Main, "esc"),
            (Layer::Main, "space"),
            (Layer::Main, "sym"),
            (Layer::SymFn, "abc"),
        ] {
            let k = find_key(layer, id);
            assert_eq!(key_font_size(k, k.label), 13.0, "{id}");
        }

        let del = find_key(Layer::SymFn, "del");
        let paste = find_key(Layer::SymFn, "paste");
        assert_eq!(key_font_size(del, del.label), 12.5);
        assert_eq!(key_font_size(paste, paste.label), 12.5);
    }

    #[test]
    fn shortcut_badges_match_steamos_bindings() {
        assert_eq!(shortcut_badge_for_key("backspace"), Some("X"));
        assert_eq!(shortcut_badge_for_key("sym_backspace"), Some("X"));
        assert_eq!(shortcut_badge_for_key("space"), Some("Y"));
        assert_eq!(shortcut_badge_for_key("sym_space"), Some("Y"));
        assert_eq!(shortcut_badge_for_key("enter"), Some("RT"));
        assert_eq!(shortcut_badge_for_key("shift_l"), Some("LT"));
        assert_eq!(shortcut_badge_for_key("shift_r"), None);
        assert_eq!(shortcut_badge_for_key("a"), None);
    }
}
