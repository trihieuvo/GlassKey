//! Pure Achromatic Optical Liquid Glass UI view, state updates, and runner entry points.

use std::{sync::Arc, time::Instant};

use glasskey_core::{
    KeyDef, KeyKind, Layer, ModState, Modifier, OskState,
    keymap::{KEY_BACKSPACE, KEY_ENTER, KEY_SPACE},
    layout::rows,
};
use iced::{
    Alignment, Color, Element, Font, Length, Padding, Task, Theme, font,
    widget::{button, column, container, rich_text, row, span, stack, text},
};

use crate::{
    backdrop::BackdropImage,
    cli::OutputTarget,
    fcitx,
    gamepad::PadAction,
    glass::{self, GlassScene, GlassShape, Spring},
    icons,
    io::{self, IoHandle},
    layer_host,
    message::{DaemonStatus, ImInfo, Message, RenderCaps},
    preview::{PreviewLine, PreviewState},
    repeat::{self, PointerSource, RepeatSource, RepeatState, RepeatTarget},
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

#[derive(Debug, Clone, Copy)]
pub struct GlassAnim {
    pub layer_swell: Spring,
    pub focus_pulse: Spring,
    last_tick: Option<Instant>,
}

impl GlassAnim {
    fn new() -> Self {
        Self {
            layer_swell: Spring::new(1.0, 18.0, 0.42),
            focus_pulse: Spring::new(1.0, 17.0, 0.42),
            last_tick: None,
        }
    }

    fn trigger_layer_swell(&mut self) {
        self.layer_swell.snap_to(0.0);
        self.layer_swell.set_target(1.0);
        self.last_tick = Some(Instant::now());
    }

    fn trigger_focus(&mut self) {
        self.focus_pulse.snap_to(0.15);
        self.focus_pulse.set_target(1.0);
        self.last_tick = Some(Instant::now());
    }

    pub fn is_animating(&self) -> bool {
        !self.layer_swell.is_settled() || !self.focus_pulse.is_settled()
    }

    fn step(&mut self, now: Instant) {
        let dt = self
            .last_tick
            .map_or(1.0 / 60.0, |prev| now.saturating_duration_since(prev).as_secs_f32())
            .clamp(0.0, 0.05);
        self.last_tick = Some(now);
        let a = self.layer_swell.step(dt);
        let b = self.focus_pulse.step(dt);
        if !a && !b {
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
            anim: GlassAnim::new(),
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

fn emit_key(ui: &mut GlassKeyUi, row: usize, col: usize, now: Instant) {
    let events = ui.osk.press_key(row, col, now);
    ui.preview.observe_events(&events);
    if !events.is_empty()
        && let Some(io) = ui.io.as_ref()
    {
        io.send_keys(events);
    }
}

fn emit_direct_key(ui: &mut GlassKeyUi, code: u16) {
    let events = ui.osk.press_direct_key(code);
    ui.preview.observe_events(&events);
    if !events.is_empty()
        && let Some(io) = ui.io.as_ref()
    {
        io.send_keys(events);
    }
}

fn update(ui: &mut GlassKeyUi, message: Message) -> Task<Message> {
    match message {
        Message::KeyPressed(r, c) => {
            ui.gamepad_focus_visible = false;
            emit_key(ui, r, c, Instant::now());
            Task::none()
        }
        Message::RepeatKeyDown(r, c, source) => {
            ui.gamepad_focus_visible = false;
            let now = Instant::now();
            let repeat_source = RepeatSource::Pointer(source);
            // Never let a second finger steal an active hold from another source.
            if ui
                .repeat
                .active()
                .is_none_or(|active| active.source == repeat_source)
            {
                ui.repeat.start(ui.osk.layer(), r, c, source, now);
            }
            emit_key(ui, r, c, now);
            Task::none()
        }
        Message::RepeatTick(generation) => {
            let now = Instant::now();
            if let Some(target) = ui.repeat.poll(generation, now) {
                match target {
                    RepeatTarget::GridKey { layer, row, col } => {
                        if layer == ui.osk.layer() {
                            emit_key(ui, row, col, now);
                        } else {
                            ui.repeat.stop();
                        }
                    }
                    RepeatTarget::DirectKey(code) => {
                        emit_direct_key(ui, code);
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
            Task::none()
        }
        Message::CancelRepeat => {
            ui.repeat.stop();
            Task::none()
        }
        Message::SwitchLayer(layer) => {
            ui.repeat.stop();
            if ui.osk.layer() != layer {
                ui.osk.set_layer(layer);
                ui.anim.trigger_layer_swell();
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
                    ui.anim.trigger_focus();
                    ui.repeat.start_nav(dir, now);
                }
                PadAction::Accept => {
                    let (r, c) = ui.osk.focus();
                    let layer_before = ui.osk.layer();
                    let repeatable = repeat::is_repeatable(ui.osk.focused_key());
                    emit_key(ui, r, c, now);
                    if ui.osk.layer() != layer_before {
                        ui.repeat.stop();
                    } else if repeatable {
                        ui.repeat.start_pad_key(layer_before, r, c, now);
                    }
                }
                PadAction::Backspace => {
                    emit_direct_key(ui, KEY_BACKSPACE);
                    ui.repeat.start_direct_key(KEY_BACKSPACE, now);
                }
                PadAction::Space => {
                    emit_direct_key(ui, KEY_SPACE);
                    ui.repeat.start_direct_key(KEY_SPACE, now);
                }
                PadAction::Close => {
                    return update(ui, Message::CloseRequested);
                }
                PadAction::Enter => {
                    ui.repeat.stop();
                    emit_direct_key(ui, KEY_ENTER);
                }
                PadAction::Shift => {
                    ui.repeat.stop();
                    ui.osk.tap_modifier(Modifier::Shift, now);
                }
                PadAction::LayerPrev => {
                    ui.repeat.stop();
                    if ui.osk.layer() != Layer::Main {
                        ui.osk.set_layer(Layer::Main);
                        ui.anim.trigger_layer_swell();
                    }
                }
                PadAction::LayerNext => {
                    ui.repeat.stop();
                    if ui.osk.layer() != Layer::SymFn {
                        ui.osk.set_layer(Layer::SymFn);
                        ui.anim.trigger_layer_swell();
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
            ui.repeat.stop();
            ui.osk.reset_modifiers();
            if let Some(io) = ui.io.as_ref() {
                io.shutdown_sync();
            }
            iced::exit()
        }
        Message::RenderCaps(caps) => {
            ui.render_caps = caps;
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
            ui.backdrop = Some(image);
            Task::none()
        }
        Message::AnimTick(now) => {
            ui.anim.step(now);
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
    let mut subs = vec![
        io::subscription(),
        repeat::subscription(ui.repeat.active()),
        iced::window::close_requests().map(|_| Message::RemoteClose),
        iced::event::listen_with(global_release_event),
        iced::Subscription::run(crate::backdrop::backdrop_stream).map(Message::Backdrop),
    ];
    if ui.anim.is_animating() {
        subs.push(iced::Subscription::run(glass_tick_stream).map(Message::AnimTick));
    }
    iced::Subscription::batch(subs)
}

fn glass_tick_stream() -> impl futures_util::Stream<Item = Instant> + Send + 'static {
    use std::{
        pin::Pin,
        task::{Context, Poll},
    };
    use futures_util::Stream;
    use std::time::Duration;

    let (tx, rx) = futures_channel::mpsc::unbounded();
    std::thread::spawn(move || {
        while tx.unbounded_send(Instant::now()).is_ok() {
            std::thread::sleep(Duration::from_millis(16));
        }
    });

    struct TickStream(futures_channel::mpsc::UnboundedReceiver<Instant>);
    impl Stream for TickStream {
        type Item = Instant;
        fn poll_next(mut self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<Option<Self::Item>> {
            Pin::new(&mut self.0).poll_next(cx)
        }
    }
    TickStream(rx)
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
    let shader_active = is_gpu;
    let scene = build_glass_scene(ui, shader_active);

    let preview_bar = preview_bar(ui, shader_active);
    let top_bar = utility_bar(ui);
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

fn build_glass_scene(ui: &GlassKeyUi, shader_active: bool) -> Arc<GlassScene> {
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
    let has_backdrop = ui.backdrop.is_some();
    let mut scene = GlassScene::new(w, h);
    if !shader_active {
        return Arc::new(scene);
    }
    scene.backdrop = ui.backdrop.clone();
    let blur_active = ui.render_caps.blur_available;

    let dock_x = theme::SHADOW_PAD_LEFT;
    let dock_y = theme::SHADOW_PAD_TOP;
    let dock_w = (w - theme::SHADOW_PAD_LEFT - theme::SHADOW_PAD_RIGHT).max(1.0);
    let dock_h = (h - theme::SHADOW_PAD_TOP - theme::SHADOW_PAD_BOTTOM).max(1.0);

    // Floating obsidian dock: Clear Balanced Liquid Glass v2.1 synced with DeckPanel.
    let shell_cover = if has_backdrop {
        0.07
    } else if blur_active {
        0.55
    } else {
        0.87
    };
    let shell = GlassShape::new(dock_x, dock_y, dock_w, dock_h, theme::RADIUS_DOCK)
        .tint(14.0 / 255.0, 15.0 / 255.0, 17.0 / 255.0, shell_cover)
        .adaptive_dark(if has_backdrop { 0.48 } else { 0.0 })
        .refract_ratio(if has_backdrop { 0.10 } else { 0.0 })
        .dispersion(0.34)
        .magnify(0.015)
        .frost(if has_backdrop { 0.0 } else { 0.04 })
        .blur(if has_backdrop { 0.50 } else { 0.35 }, 1.65)
        .rim(if has_backdrop { 1.12 } else { 0.80 })
        .top_refl(0.36)
        .inner(if blur_active || has_backdrop { 0.12 } else { 0.16 })
        .caustic(0.085)
        .saturation(1.22)
        .edge_clear(0.46)
        .shadow(0.0, 22.0, 8.0)
        .light(1.0);
    scene.push(shell);

    let pad = theme::DOCK_PAD;
    let content_x = dock_x + pad.left;
    let content_y = dock_y + pad.top;
    let content_w = (dock_w - pad.left - pad.right).max(1.0);
    let content_h = (dock_h - pad.top - pad.bottom).max(1.0);

    // Live preview strip (clear neutral glass with subtle adaptive darkening on pure white).
    scene.push(
        GlassShape::new(
            content_x,
            content_y,
            content_w,
            theme::PREVIEW_BAR_HEIGHT,
            theme::RADIUS_PILL,
        )
        .tint(
            if has_backdrop { 0.035 } else { 1.0 },
            if has_backdrop { 0.038 } else { 1.0 },
            if has_backdrop { 0.042 } else { 1.0 },
            if has_backdrop { 0.12 } else { 0.075 },
        )
        .adaptive_dark(if has_backdrop { 0.50 } else { 0.0 })
        .refract_ratio(if has_backdrop { 0.18 } else { 0.0 })
        .dispersion(0.32)
        .blur(if has_backdrop { 0.55 } else { 0.30 }, 1.65)
        .frost(if has_backdrop { 0.0 } else { 0.02 })
        .rim(0.96)
        .top_refl(0.32)
        .inner(0.11)
        .caustic(0.06)
        .saturation(1.20)
        .edge_clear(0.42)
        .shadow(0.10, 8.0, 2.0),
    );

    // Responsive key grid: same geometry as the Iced layout (150-unit rows).
    let grid_x = content_x;
    let grid_y = content_y
        + theme::PREVIEW_BAR_HEIGHT
        + theme::SECTION_GAP
        + theme::TOP_BAR_HEIGHT
        + theme::SECTION_GAP;
    let grid_w = content_w;
    let grid_h = (content_y + content_h - grid_y).max(1.0);
    let layer_rows = rows(ui.osk.layer());
    let row_count = layer_rows.len() as f32;
    let row_h = ((grid_h - theme::ROW_GAP * (row_count - 1.0)) / row_count).max(1.0);

    let caps_lock = ui.osk.caps_lock();
    let focus_visible = ui.gamepad_focus_visible;
    let focus = ui.osk.focus();
    let focus_pulse = ui.anim.focus_pulse.value.clamp(0.0, 1.15);
    let swell = ui.anim.layer_swell.value.clamp(0.75, 1.08);
    let center_x = grid_x + grid_w * 0.5;
    let center_y = grid_y + grid_h * 0.5;

    let mut y = grid_y;
    for (r_idx, key_row) in layer_rows.iter().enumerate() {
        let total_units: f32 = key_row.iter().map(|k| k.width_units as f32).sum();
        let gaps = theme::KEY_GAP * key_row.len().saturating_sub(1) as f32;
        let usable = (grid_w - gaps).max(1.0);
        let mut x = grid_x;
        for (c_idx, key_def) in key_row.iter().enumerate() {
            let kw = usable * (key_def.width_units as f32 / total_units.max(1.0));
            let is_focused = focus_visible && focus == (r_idx, c_idx);
            let dimmed = focus_visible && !is_focused;
            let (style_kind, _) = key_style_for(ui, key_def, caps_lock);

            // Layer-switch swell scales the grid gently around its center.
            let sx = center_x + (x - center_x) * swell;
            let sw = kw * swell;
            let sy = center_y + (y - center_y) * swell;
            let sh = row_h * swell;

            // Focus pulse lifts and widens the focused key with a spring.
            let grow = if is_focused { focus_pulse * 1.8 } else { 0.0 };

            let shape = match style_kind {
                KeyStyleKind::Alpha => {
                    let mut s = GlassShape::new(
                        sx - grow,
                        sy - grow,
                        sw + grow * 2.0,
                        sh + grow * 2.0,
                        theme::RADIUS_KEY,
                    )
                    .tint(
                        if has_backdrop { 0.065 } else { 1.0 },
                        if has_backdrop { 0.070 } else { 1.0 },
                        if has_backdrop { 0.076 } else { 1.0 },
                        if has_backdrop { 0.08 } else { 0.10 },
                    )
                    .adaptive_dark(if has_backdrop { 0.54 } else { 0.0 })
                    .refract_ratio(if has_backdrop { 0.26 } else { 0.0 })
                    .dispersion(0.36)
                    .magnify(0.025)
                    .frost(if has_backdrop { 0.0 } else { 0.02 })
                    .blur(if has_backdrop { 0.38 } else { 0.30 }, 1.45)
                    .rim(1.18)
                    .top_refl(0.40)
                    .inner(0.10)
                    .caustic(0.07)
                    .saturation(1.24)
                    .edge_clear(0.48)
                    .shadow(0.11, 8.0, 2.5)
                    .light(1.0);
                    if is_focused {
                        s = s
                            .tint(
                                if has_backdrop { 0.18 } else { 1.0 },
                                if has_backdrop { 0.185 } else { 1.0 },
                                if has_backdrop { 0.195 } else { 1.0 },
                                if has_backdrop { 0.14 } else { 0.26 },
                            )
                            .adaptive_dark(if has_backdrop { 0.48 } else { 0.0 })
                            .dispersion(0.38)
                            .rim(1.65)
                            .inner(0.07)
                            .top_refl(0.50)
                            .caustic(0.09)
                            .frost(0.02)
                            .shadow(0.24, 12.0, 4.0)
                            .light(1.10);
                    } else if dimmed {
                        s = s
                            .tint(
                                if has_backdrop { 0.055 } else { 1.0 },
                                if has_backdrop { 0.058 } else { 1.0 },
                                if has_backdrop { 0.062 } else { 1.0 },
                                if has_backdrop { 0.07 } else { 0.055 },
                            )
                            .adaptive_dark(if has_backdrop { 0.54 } else { 0.0 })
                            .rim(0.55)
                            .inner(0.08)
                            .shadow(0.05, 6.0, 1.5)
                            .light(0.86);
                    }
                    s
                }
                KeyStyleKind::Special => {
                    let mut s = if is_focused {
                        GlassShape::new(
                            sx - grow,
                            sy - grow,
                            sw + grow * 2.0,
                            sh + grow * 2.0,
                            theme::RADIUS_KEY,
                        )
                        .tint(
                            if has_backdrop { 0.18 } else { 1.0 },
                            if has_backdrop { 0.185 } else { 1.0 },
                            if has_backdrop { 0.195 } else { 1.0 },
                            if has_backdrop { 0.14 } else { 0.26 },
                        )
                        .adaptive_dark(if has_backdrop { 0.48 } else { 0.0 })
                        .refract_ratio(if has_backdrop { 0.26 } else { 0.0 })
                        .dispersion(0.38)
                        .blur(if has_backdrop { 0.40 } else { 0.30 }, 1.45)
                        .frost(if has_backdrop { 0.02 } else { 0.26 })
                        .rim(1.65)
                        .top_refl(0.50)
                        .inner(0.07)
                        .caustic(0.09)
                        .saturation(1.22)
                        .edge_clear(0.46)
                        .shadow(0.24, 12.0, 4.0)
                        .light(1.10)
                    } else {
                        GlassShape::new(
                            sx - grow,
                            sy - grow,
                            sw + grow * 2.0,
                            sh + grow * 2.0,
                            theme::RADIUS_KEY,
                        )
                        .tint(0.028, 0.031, 0.036, if has_backdrop { 0.18 } else { 0.30 })
                        .adaptive_dark(if has_backdrop { 0.46 } else { 0.0 })
                        .refract_ratio(if has_backdrop { 0.22 } else { 0.0 })
                        .dispersion(0.32)
                        .blur(if has_backdrop { 0.50 } else { 0.30 }, 1.55)
                        .frost(if has_backdrop { 0.01 } else { 0.16 })
                        .rim(0.84)
                        .top_refl(0.30)
                        .inner(0.18)
                        .caustic(0.06)
                        .saturation(1.20)
                        .edge_clear(0.42)
                        .shadow(0.14, 8.0, 2.5)
                        .light(if dimmed { 0.86 } else { 1.0 })
                    };
                    if dimmed {
                        s = s.cover(if has_backdrop { 0.20 } else { 0.36 }).rim(0.42).inner(0.16);
                    }
                    s
                }
                KeyStyleKind::ActiveCrystal => GlassShape::new(
                    sx - grow,
                    sy - grow,
                    sw + grow * 2.0,
                    sh + grow * 2.0,
                    theme::RADIUS_KEY,
                )
                .tint(246.0 / 255.0, 249.0 / 255.0, 254.0 / 255.0, 0.93)
                .refract_ratio(if has_backdrop { 0.07 } else { 0.0 })
                .dispersion(0.14)
                .frost(0.93)
                .rim(0.68 + if is_focused { focus_pulse * 0.45 } else { 0.0 })
                .top_refl(0.36)
                .inner(0.09)
                .caustic(0.04)
                .saturation(1.02)
                .edge_clear(0.10)
                .shadow(0.22, 10.0, 4.0)
                .light(1.0),
            };
            scene.push(shape);
            x += kw + theme::KEY_GAP;
        }
        y += row_h + theme::ROW_GAP;
    }

    Arc::new(scene)
}

fn preview_bar(ui: &GlassKeyUi, shader_active: bool) -> Element<'_, Message> {
    let line = ui.preview.line(Instant::now());
    let content: Element<'_, Message> = if line.is_placeholder() {
        text("Gõ để xem trước…")
            .size(15.0)
            .font(FONT_MEDIUM)
            .color(theme::TEXT_MUTED)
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
                .color(theme::TEXT_PRIMARY),
        );
    }
    if !line.preedit.is_empty() {
        spans.push(
            span(line.preedit)
                .size(15.0)
                .font(FONT_SEMIBOLD)
                .color(theme::CRYSTAL_HOVER)
                .underline(true),
        );
    }
    spans.push(
        span("▏")
            .size(15.0)
            .font(FONT_MEDIUM)
            .color(theme::TEXT_PRIMARY),
    );
    if !line.after.is_empty() {
        spans.push(
            span(line.after)
                .size(15.0)
                .font(FONT_MEDIUM)
                .color(theme::TEXT_SECONDARY),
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

fn utility_bar(ui: &GlassKeyUi) -> Element<'_, Message> {
    // Left slot: subtle GlassKey brand + Fcitx5 IM switcher + compact offline/preview banner
    let brand = text("GlassKey")
        .size(12.0)
        .font(FONT_SEMIBOLD)
        .color(theme::TEXT_MUTED);

    let mut left = row![brand].spacing(6.0).align_y(Alignment::Center);

    if let Some(im) = ui.im.as_ref() {
        let im_btn = button(
            row![
                icons::globe_icon(13.5, theme::TEXT_SECONDARY),
                text(&im.label).size(12.0).font(FONT_MEDIUM),
            ]
            .spacing(5.0)
            .align_y(Alignment::Center),
        )
        .padding([6.0, 11.0])
        .style(theme::utility_pill_style(false))
        .on_press(Message::CycleInputMethod);
        left = left.push(im_btn);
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
    let abc_btn = button(text("ABC").size(12.0).font(FONT_SEMIBOLD))
        .padding([6.0, 14.0])
        .style(theme::segment_button_style(layer == Layer::Main))
        .on_press(Message::SwitchLayer(Layer::Main));

    let sym_btn = button(text("SYM & Fn").size(12.0).font(FONT_SEMIBOLD))
        .padding([6.0, 14.0])
        .style(theme::segment_button_style(layer == Layer::SymFn))
        .on_press(Message::SwitchLayer(Layer::SymFn));

    let track = container(row![abc_btn, sym_btn].spacing(3.0).align_y(Alignment::Center))
        .padding(3.0)
        .style(theme::segmented_track_style);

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

    let close_btn = button(icons::close_icon(14.5, theme::TEXT_SECONDARY))
        .width(Length::Fixed(34.0))
        .height(Length::Fixed(32.0))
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
            .color(theme::TEXT_SECONDARY),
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
    let dimmed = ui.gamepad_focus_visible && !is_focused;
    let is_gpu = ui.layer_shell_mode && ui.render_caps.is_gpu;
    let visual = KeyVisual::new(style_kind, is_focused, dimmed, is_gpu)
        .with_shader_bg(shader_active);

    let active_crystal = style_kind == KeyStyleKind::ActiveCrystal;
    let primary_color = if active_crystal {
        theme::ON_CRYSTAL
    } else if is_focused {
        theme::TEXT_PRIMARY
    } else if style_kind == KeyStyleKind::Special {
        if dimmed {
            theme::TEXT_DIM_SECONDARY
        } else {
            theme::TEXT_SECONDARY
        }
    } else if dimmed {
        theme::TEXT_DIM_PRIMARY
    } else {
        theme::TEXT_PRIMARY
    };

    let (primary_label, hint_label) = format_key_labels(key, shift_active, caps_lock);
    let font_size = key_font_size(key, &primary_label);

    let main_text: Element<'a, Message> = if matches!(key.id, "backspace" | "sym_backspace") {
        container(icons::backspace_icon(20.0, primary_color))
            .width(Length::Fill)
            .height(Length::Fill)
            .align_x(Alignment::Center)
            .align_y(Alignment::Center)
            .into()
    } else {
        container(
            text(primary_label)
                .size(font_size)
                .font(if active_crystal || is_focused {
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
        let dot = container(icons::modifier_dot(solid, theme::ON_CRYSTAL))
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
                .color(theme::TEXT_HINT),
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
        let pad_pill = container(pad_badge_pill(badge, active_crystal))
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

    if repeat::is_repeatable(key) {
        RepeatKey::new(
            content,
            Length::FillPortion(key.width_units),
            Length::Fill,
            visual,
            move |source| Message::RepeatKeyDown(row_idx, col_idx, source),
            Message::PointerReleased,
        )
        .into()
    } else {
        button(content)
            .width(Length::FillPortion(key.width_units))
            .height(Length::Fill)
            .padding(0.0)
            .style(theme::key_button_style(visual))
            .on_press(Message::KeyPressed(row_idx, col_idx))
            .into()
    }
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
struct RepeatKeyState {
    is_pressed: bool,
    active_pointer: Option<PointerSource>,
    hovered: bool,
}

/// Lightweight press-triggered keycap widget for auto-repeating keys.
///
/// Unlike `iced::widget::button` (which emits `on_press` on release), this widget
/// fires immediately on pointer/touch down and clears visual press state on matching
/// release, touch loss, or window unfocus while rendering the exact `key_button_style`.
struct RepeatKey<'a, Msg> {
    content: Element<'a, Msg>,
    width: Length,
    height: Length,
    visual: KeyVisual,
    on_press: Box<dyn Fn(PointerSource) -> Msg + 'a>,
    on_release: Box<dyn Fn(PointerSource) -> Msg + 'a>,
}

impl<'a, Msg> RepeatKey<'a, Msg> {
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

impl<Msg> iced_core::Widget<Msg, Theme, iced_renderer::Renderer> for RepeatKey<'_, Msg> {
    fn tag(&self) -> iced_core::widget::tree::Tag {
        iced_core::widget::tree::Tag::of::<RepeatKeyState>()
    }

    fn state(&self) -> iced_core::widget::tree::State {
        iced_core::widget::tree::State::new(RepeatKeyState::default())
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
        let state = tree.state.downcast_mut::<RepeatKeyState>();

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

        let is_hovered = cursor.is_over(bounds);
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
        let state = tree.state.downcast_ref::<RepeatKeyState>();
        let status = if state.is_pressed {
            button::Status::Pressed
        } else if cursor.is_over(bounds) {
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

impl<'a, Msg: 'a> From<RepeatKey<'a, Msg>> for Element<'a, Msg> {
    fn from(key: RepeatKey<'a, Msg>) -> Self {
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
